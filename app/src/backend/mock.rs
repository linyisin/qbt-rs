// qbt-rs — MockBackend：不連網的假資料後端，用來開發與測試介面
// SPDX-License-Identifier: GPL-3.0-or-later
//
// - 固定亂數種子：同樣的種子與筆數一定產生同樣的資料，測試結果可重現。
// - 前 18 筆各對應一種 TorrentState（Unknown 以外全部），之後的隨機分配。
// - 每「模擬一秒」更新速度、進度與時間；狀態一律由 `model::derive_state` 推算，
//   和真實後端走同一套規則。
// - 所有名稱都是自由授權或公有領域的內容（Linux 發行版、開放電影、公版書）。

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Instant;

use librqbit::{Tracker, TrackerList};

use crate::format::MAX_ETA_SECS;
use crate::model::{
    derive_state, ConnectionStatus, DownloadPriority, FileEntry, PeerInfo, SessionStats, StateInputs, TorrentDetails,
    TorrentId, TorrentSnapshot, TorrentState, TrackerEndpoint, TrackerEntry, TrackerState, WebSeedEntry, WebSeedState,
    MAX_RATIO,
};

use super::category_paths::{self, CategoryPaths, Effect, PathRules};
use super::{
    trackers, AddRequest, AddSource, AutoTrackers, BackendError, Capabilities, Command, ConnectionLimits,
    ConnectionSettings, Delta, DownloadSettings, EncryptionMode, IpFilterSettings, PeerProtocol, PreviewFile,
    PreviewFuture, QueueSettings, Revision, SpeedSettings, TorrentBackend, TorrentPreview, UploadSlots,
};
use crate::model::share_limits::{self, Limit, ShareLimitAction, ShareLimits, ShareStatus};

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;

/// 預設的假資料筆數。
pub const DEFAULT_COUNT: usize = 60;
/// 模擬的「現在」（Unix 秒）：2026-11-17 00:00:00 UTC。用固定值讓資料可重現。
const BASE_NOW: i64 = 1_794_873_600;

/// 小型的決定性亂數產生器（SplitMix64），不需要外部 crate。
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0 以上、`bound` 以下（不含）的整數。
    fn below(&mut self, bound: u64) -> u64 {
        if bound == 0 {
            0
        } else {
            self.next() % bound
        }
    }

    fn range(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high.saturating_sub(low).max(1))
    }

    /// 0.0 以上、1.0 以下的小數。
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn chance(&mut self, probability: f64) -> bool {
        self.unit() < probability
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

/// 一筆假 torrent 的模擬狀態。
#[derive(Clone, Debug)]
struct MockTorrent {
    snap: TorrentSnapshot,
    /// 最後一次有變動時的版本號。
    changed_at: Revision,

    forced: bool,
    queued: bool,
    has_error: bool,
    missing_files: bool,
    /// 檢查續傳資料的剩餘秒數。
    resume_check_secs: u32,
    /// 檢查檔案的進度（0.0–1.0）；`None` 表示沒有在檢查。
    checking: Option<f64>,
    was_finished: bool,
    /// 搬移的剩餘秒數與目的地。
    moving: Option<(u32, String)>,
    /// 取得 metadata 前的剩餘秒數；`None` 表示永遠拿不到（示範用）。
    metadata_secs: Option<u32>,

    /// 有來源時的基準下載速率。
    base_download: u64,
    /// 有下載者時的基準上傳速率。
    base_upload: u64,

    files: Vec<FileEntry>,
    details: TorrentDetails,
    peer_seed: u64,
    /// 使用者改過的 HTTP 來源清單；`None` 表示沒改過（用產生的假資料）。
    web_seed_edits: Option<Vec<String>>,
}

impl MockTorrent {
    fn apply(&mut self, effect: Effect, rules: &PathRules) {
        match effect {
            Effect::Nothing => {}
            Effect::BecomesManual => self.snap.auto_managed = false,
            Effect::Relocates => self.relocate(rules),
        }
    }

    /// 搬到分類決定的位置（示範：過幾秒才搬完）。
    fn relocate(&mut self, rules: &PathRules) {
        let location = rules.location(&self.snap.category, self.snap.progress >= 1.0);
        let waits = location.when_finished.is_some();
        self.snap.download_path = if waits { location.now.display().to_string() } else { String::new() };
        let target = location.when_finished.unwrap_or(location.now).display().to_string();
        if self.snap.save_path != target {
            self.moving = Some((5, target));
        }
    }

    fn finished(&self) -> bool {
        self.snap.has_metadata && self.snap.wanted_size > 0 && self.snap.completed_size >= self.snap.wanted_size
    }

    fn inputs(&self) -> StateInputs {
        StateInputs {
            checking_resume_data: self.resume_check_secs > 0,
            moving: self.moving.is_some(),
            missing_files: self.missing_files,
            has_error: self.has_error,
            has_metadata: self.snap.has_metadata,
            stopped: self.snap.stopped,
            queued: self.queued,
            forced: self.forced,
            checking_files: self.checking.is_some(),
            finished: self.finished(),
            was_finished: self.was_finished,
            download_rate: self.snap.download_rate,
            upload_rate: self.snap.upload_rate,
        }
    }

    /// 是否正在傳輸資料（未停止、未排隊、沒有錯誤、不在檢查或搬移中）。
    fn transferring(&self) -> bool {
        !self.snap.stopped
            && !self.queued
            && !self.has_error
            && !self.missing_files
            && self.checking.is_none()
            && self.moving.is_none()
            && self.resume_check_secs == 0
            && self.snap.has_metadata
    }

    /// 由目前的模擬狀態重新計算衍生欄位。
    fn refresh(&mut self) {
        let s = &mut self.snap;
        s.completed_size = s.completed_size.min(s.wanted_size);
        s.remaining_size = s.wanted_size - s.completed_size;
        s.progress = match self.checking {
            Some(p) => p,
            None if s.wanted_size == 0 => 0.0,
            None => s.completed_size as f64 / s.wanted_size as f64,
        };
        // 對應 TorrentImpl::realRatio()。
        s.ratio = if s.total_downloaded == 0 {
            if s.total_uploaded == 0 {
                0.0
            } else {
                MAX_RATIO
            }
        } else {
            s.total_uploaded as f64 / s.total_downloaded as f64
        };
        // 對應 TorrentImpl::popularity()：分享率 ÷ 活動月數。
        let months = s.active_time_secs as f64 / (30.44 * 86_400.0);
        s.popularity = if months > 0.0 { s.ratio / months } else { 0.0 };
        s.eta_secs = if s.stopped || s.remaining_size == 0 || s.download_rate == 0 {
            MAX_ETA_SECS
        } else {
            (s.remaining_size / s.download_rate).min(MAX_ETA_SECS)
        };
        if !self.has_error {
            s.error_message.clear();
        } else if s.error_message.is_empty() {
            s.error_message = "磁碟空間不足，請清出空間後按「開始」".to_string();
        }
        let state = derive_state(&self.inputs());
        self.snap.state = state;
    }
}

struct Inner {
    rng: Rng,
    revision: Revision,
    torrents: Vec<MockTorrent>,
    removed: Vec<(Revision, TorrentId)>,
    categories: BTreeSet<String>,
    tags: BTreeSet<String>,
    labels_changed_at: Revision,
    session: SessionStats,
    now: i64,
    next_id: u64,
    last_step: Option<Instant>,
    /// 佇列設定：只保存、顯示在設定頁，不影響假資料的模擬（假資料本身就有「佇列中」的 torrent）。
    queue: QueueSettings,
    peer_protocol: PeerProtocol,
    encryption: EncryptionMode,
    /// 全域分享限制；和真實後端一樣，每秒檢查並執行達到後的動作。
    share_limits: ShareLimits,
    /// 上傳名額：只保存、顯示在設定頁。
    upload_slots: UploadSlots,
    /// 每個分類自己的分享限制。
    category_limits: std::collections::HashMap<String, ShareLimits>,
    category_paths: std::collections::HashMap<String, CategoryPaths>,
    /// 連線設定：只保存、顯示在設定頁。
    connection: ConnectionSettings,
    connection_limits: ConnectionLimits,
    auto_trackers: AutoTrackers,
    ip_filter: IpFilterSettings,
    speed: SpeedSettings,
    downloads: DownloadSettings,
}

/// 檢查分享限制並執行達到後的動作（規則同 qBittorrent，見 `model::share_limits`）。回傳 `true`
/// 表示要移除這個 torrent。
fn apply_share_limits(torrent: &mut MockTorrent, global: &ShareLimits) -> bool {
    let limits = torrent.snap.share_limits.resolve(global);
    torrent.snap.ratio_limit = limits.ratio.value();
    let status = ShareStatus {
        finished: torrent.finished(),
        forced: torrent.forced,
        ratio: torrent.snap.ratio,
        seeding_secs: torrent.snap.seeding_time_secs,
        inactive_secs: torrent.snap.time_since_activity_secs,
    };
    if share_limits::check(&limits, &status).is_none() {
        return false;
    }
    match limits.action {
        ShareLimitAction::Remove | ShareLimitAction::RemoveWithContent => return true,
        ShareLimitAction::Stop if !torrent.snap.stopped => {
            torrent.snap.stopped = true;
            torrent.forced = false;
        }
        ShareLimitAction::EnableSuperSeeding if !torrent.snap.stopped && !torrent.snap.super_seeding => {
            torrent.snap.super_seeding = true;
        }
        _ => {}
    }
    false
}

/// 假資料後端。
pub struct MockBackend {
    inner: Mutex<Inner>,
    /// `true`：`poll` 依實際經過的秒數自動推進模擬；`false`：只在呼叫 [`MockBackend::advance`] 時推進（測試用）。
    auto_advance: bool,
}

const NAMES: &[&str] = &[
    "ubuntu-26.10-desktop-amd64.iso",
    "debian-13.2.0-amd64-netinst.iso",
    "archlinux-2026.11.01-x86_64.iso",
    "Fedora-Workstation-Live-x86_64-43-1.6.iso",
    "linuxmint-22.3-cinnamon-64bit.iso",
    "Big.Buck.Bunny.2008.2160p.Blender.Foundation",
    "Sintel.2010.4K.Blender.Open.Movie",
    "Tears.of.Steel.2012.1080p.Blender.Open.Movie",
    "Cosmos.Laundromat.2015.2K.Blender.Open.Movie",
    "Spring.2019.4K.Blender.Open.Movie",
    "維基百科中文版離線資料庫 2026-10（Kiwix ZIM）",
    "公版書合集：紅樓夢、三國演義、西遊記、水滸傳",
    "古騰堡計畫 公有領域電子書 DVD 映像檔",
    "NASA 阿波羅任務公有領域影像集",
    "OpenStreetMap 臺灣圖資 planet-261110.osm.pbf",
    "LibreOffice_25.8.3_Win_x86-64.msi",
    "blender-5.0.1-windows-x64.zip",
    "Internet Archive 公有領域古典音樂錄音（FLAC）",
    "openSUSE-Tumbleweed-DVD-x86_64-Current.iso",
    "FreeBSD-15.0-RELEASE-amd64-dvd1.iso",
    "raspios-trixie-arm64-full.img.xz",
    "Krita-5.3.0-x86_64.appimage",
    "台灣開放資料：歷年氣象觀測資料 1990–2025",
    "Elephants.Dream.2006.1080p.Blender.Open.Movie",
    "manjaro-kde-25.1-linux612.iso",
    "tails-amd64-7.3.img",
    "故宮 Open Data 文物影像精選（公眾領域）",
    "Wikimedia Commons 年度圖片 2025 精選集",
    "NixOS-26.11-graphical-x86_64-linux.iso",
    "KDE-neon-user-20261112-amd64.iso",
];

const CATEGORIES: &[&str] =
    &["Linux", "Linux/桌面版", "Linux/伺服器", "影片", "影片/開放電影", "書籍", "軟體", "資料集"];
const TAGS: &[&str] = &["ISO", "4K", "公有領域", "長期做種", "待整理", "CC-BY", "備份"];
const TRACKERS: &[&str] = &[
    "udp://tracker.opentrackr.example:1337/announce",
    "https://torrent.ubuntu.example/announce",
    "udp://tracker.archlinux.example:6969/announce",
    "http://bttracker.debian.example:6969/announce",
    "udp://open.stealth.example:80/announce",
    "https://tracker.blender.example/announce",
];
const CLIENTS: &[&str] = &[
    "qBittorrent/5.3.0",
    "Transmission 4.1.0",
    "libtorrent/2.1.0",
    "rqbit 9.1.0",
    "Deluge 2.2.1",
    "μTorrent 3.6.0",
    "BiglyBT 3.9.0",
];
const COUNTRIES: &[&str] = &["TW", "JP", "US", "DE", "FR", "NL", "KR", "SG", "CA", "GB"];
/// 假資料的下載資料夾：依作業系統用該平台常見的寫法。
#[cfg(windows)]
const SAVE_ROOT: &str = "D:\\下載";
#[cfg(not(windows))]
const SAVE_ROOT: &str = "/home/使用者/下載";
/// 路徑分隔字元。
const SEP: &str = std::path::MAIN_SEPARATOR_STR;

/// 前 18 筆固定對應的狀態（`Unknown` 以外的全部）。
const SCRIPTED: [TorrentState; 18] = [
    TorrentState::Downloading,
    TorrentState::Uploading,
    TorrentState::StalledDownloading,
    TorrentState::StoppedDownloading,
    TorrentState::QueuedDownloading,
    TorrentState::CheckingDownloading,
    TorrentState::Error,
    TorrentState::StoppedUploading,
    TorrentState::ForcedDownloading,
    TorrentState::DownloadingMetadata,
    TorrentState::ForcedDownloadingMetadata,
    TorrentState::ForcedUploading,
    TorrentState::StalledUploading,
    TorrentState::QueuedUploading,
    TorrentState::CheckingUploading,
    TorrentState::CheckingResumeData,
    TorrentState::Moving,
    TorrentState::MissingFiles,
];

/// 示範用的執行紀錄（介面開發與截圖用；位址取自保留給文件使用的網段）。
fn sample_log() {
    use crate::log::{add_peer, log_msg, MsgType::*};
    log_msg("HTTP User-Agent：「qbt-rs/0.1.0」", Info);
    log_msg("分散式雜湊表（DHT）：開啟", Info);
    log_msg("區域網路使用者探索（LSD）：開啟", Info);
    log_msg("使用者交換（PeX）：開啟", Info);
    log_msg("協定加密：允許加密", Info);
    log_msg("正在監聽連接埠 51413（只用 TCP）", Normal);
    log_msg("IP 過濾：已封鎖 231,846 個範圍", Info);
    log_msg("已新增 torrent「ubuntu-26.10-desktop-amd64.iso」", Normal);
    log_msg("已更新 RSS feed「https://example.org/rss」，新增 3 篇文章", Normal);
    log_msg(
        "無法下載 RSS feed「https://feeds.example.net/anime」：連不上這個網站，請確認網址正確、網路連線正常（connection refused）",
        Warning,
    );
    log_msg("torrent 下載完成「archlinux-2026.11.01-x86_64.iso」", Normal);
    log_msg("執行外部程式。torrent：「archlinux-2026.11.01-x86_64.iso」，命令：/usr/bin/notify-send 下載完成 archlinux-2026.11.01-x86_64.iso", Normal);
    log_msg("無法把下載完成的檔案搬到儲存路徑，檔案還在未完成的資料夾（Permission denied）", Critical);
    log_msg("已手動封鎖使用者「198.51.100.23」", Normal);
    add_peer("198.51.100.23", false, "");
    add_peer("203.0.113.77", true, "IP 過濾（連入）");
    add_peer("192.0.2.140", true, "IP 過濾（連出）");
}

impl MockBackend {
    /// 預設的假資料：依實際時間自動推進。
    pub fn new(seed: u64, count: usize) -> Self {
        sample_log();
        MockBackend { inner: Mutex::new(Inner::generate(seed, count)), auto_advance: true }
    }

    /// 測試用：只有呼叫 [`advance`](Self::advance) 才會推進模擬。
    #[cfg(test)]
    pub fn manual(seed: u64, count: usize) -> Self {
        MockBackend { inner: Mutex::new(Inner::generate(seed, count)), auto_advance: false }
    }

    /// 推進模擬 `secs` 秒。
    #[cfg(test)]
    pub fn advance(&self, secs: u32) {
        let mut inner = self.lock();
        for _ in 0..secs {
            inner.step();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // 模擬資料沒有不變量會因為 panic 而損壞，鎖中毒時直接取用。
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// 假資料的 tracker 清單（和引擎同一個型別，編輯的規則才會一樣）。
fn tracker_list(t: &TorrentSnapshot) -> TrackerList {
    t.trackers.iter().filter_map(|e| Some(Tracker { url: e.url.parse().ok()?, tier: e.tier })).collect()
}

/// 換成新的清單；原本就有的保留狀態。
fn set_trackers(t: &mut TorrentSnapshot, list: TrackerList) {
    let old = std::mem::take(&mut t.trackers);
    t.trackers = list
        .into_iter()
        .map(|new| {
            let known = old.iter().find(|e| e.url == new.url.as_str()).cloned().unwrap_or_default();
            TrackerEntry { url: new.url.into(), tier: new.tier, ..known }
        })
        .collect();
}

impl Inner {
    fn generate(seed: u64, count: usize) -> Inner {
        let mut inner = Inner {
            queue: QueueSettings { enabled: true, ..QueueSettings::default() },
            share_limits: ShareLimits::GLOBAL_DEFAULT,
            upload_slots: UploadSlots::default(),
            category_limits: Default::default(),
            category_paths: Default::default(),
            connection: ConnectionSettings { port: Some(51413), ..ConnectionSettings::default() },
            connection_limits: ConnectionLimits::default(),
            auto_trackers: AutoTrackers::default(),
            ip_filter: IpFilterSettings::default(),
            // 替代速度限制：示範值為下載 1 MiB/s、上傳 256 KiB/s。
            speed: SpeedSettings { alt_download: MIB, alt_upload: 256 * KIB, ..SpeedSettings::default() },
            downloads: DownloadSettings::with_save_path(SAVE_ROOT),
            peer_protocol: PeerProtocol::default(),
            encryption: EncryptionMode::default(),
            rng: Rng::new(seed),
            revision: 1,
            torrents: Vec::with_capacity(count),
            removed: Vec::new(),
            categories: CATEGORIES.iter().map(std::string::ToString::to_string).collect(),
            tags: TAGS.iter().map(std::string::ToString::to_string).collect(),
            labels_changed_at: 1,
            session: SessionStats {
                dht_nodes: Some(372),
                connection_status: ConnectionStatus::Connected,
                free_space: Some(412 * GIB),
                external_ip: Some("203.0.113.42".to_string()),
                ..Default::default()
            },
            now: BASE_NOW,
            next_id: 0,
            last_step: None,
        };
        for index in 0..count {
            let state = match SCRIPTED.get(index) {
                Some(state) => *state,
                None => inner.random_state(),
            };
            let torrent = inner.make_torrent(index, state);
            inner.torrents.push(torrent);
        }
        inner.renumber_queue();
        inner.update_session();
        inner
    }

    /// 隨機挑一個常見狀態（比例大致像真實的使用情況）。
    fn random_state(&mut self) -> TorrentState {
        let roll = self.rng.below(100);
        match roll {
            0..=17 => TorrentState::Downloading,
            18..=37 => TorrentState::Uploading,
            38..=57 => TorrentState::StalledUploading,
            58..=65 => TorrentState::StalledDownloading,
            66..=77 => TorrentState::StoppedUploading,
            78..=85 => TorrentState::StoppedDownloading,
            86..=90 => TorrentState::QueuedDownloading,
            91..=93 => TorrentState::QueuedUploading,
            94..=95 => TorrentState::CheckingDownloading,
            96 => TorrentState::DownloadingMetadata,
            97 => TorrentState::Error,
            98 => TorrentState::MissingFiles,
            _ => TorrentState::ForcedUploading,
        }
    }

    fn new_id(&mut self) -> (TorrentId, String) {
        self.next_id += 1;
        let a = self.rng.next();
        let b = self.rng.next();
        let hash = format!("{a:016x}{b:016x}{:08x}", self.next_id as u32);
        (TorrentId(hash.clone()), hash)
    }

    /// 建立一筆會落在指定狀態的 torrent。
    fn make_torrent(&mut self, index: usize, target: TorrentState) -> MockTorrent {
        use TorrentState::*;

        let (id, hash) = self.new_id();
        let base_name = NAMES[index % NAMES.len()];
        let name = if index < NAMES.len() {
            base_name.to_string()
        } else {
            format!("{base_name} ({})", index / NAMES.len() + 1)
        };

        let mut snap = TorrentSnapshot::new(id, name, target);
        let total = self.rng.range(200 * MIB, 48 * GIB);
        snap.total_size = total;
        snap.wanted_size = if self.rng.chance(0.2) { total / 4 * 3 } else { total };
        snap.info_hash_v1 = Some(hash.clone());
        snap.info_hash_v2 = self.rng.chance(0.3).then(|| format!("{hash}{:024x}", self.rng.next()));
        snap.is_private = self.rng.chance(0.12);
        snap.category = if self.rng.chance(0.75) { self.rng.pick(CATEGORIES).to_string() } else { String::new() };
        for _ in 0..self.rng.below(3) {
            snap.tags.insert(self.rng.pick(TAGS).to_string());
        }
        snap.save_path = if snap.category.is_empty() {
            SAVE_ROOT.to_string()
        } else {
            format!("{SAVE_ROOT}{SEP}{}", snap.category.replace('/', SEP))
        };
        snap.added_on = Some(self.now - self.rng.range(600, 400 * 86_400) as i64);
        snap.created_on = snap.added_on.map(|t| t - self.rng.range(3_600, 900 * 86_400) as i64);
        snap.seeds_total = Some(self.rng.range(0, 900) as u32);
        snap.leechers_total = Some(self.rng.range(0, 240) as u32);
        snap.next_announce_secs = self.rng.range(30, 1_800);

        // Tracker：0–3 個；私有 torrent 至少一個。
        let tracker_count = if snap.is_private { self.rng.range(1, 3) } else { self.rng.below(4) };
        for tier in 0..tracker_count {
            let url = TRACKERS[(index + tier as usize) % TRACKERS.len()].to_string();
            let state = match self.rng.below(10) {
                0 => TrackerState::NotWorking,
                1 => TrackerState::TrackerError,
                2 => TrackerState::NotContacted,
                3 => TrackerState::Unreachable,
                _ => TrackerState::Working,
            };
            let warn = state == TrackerState::Working && self.rng.chance(0.1);
            let message = match state {
                TrackerState::NotWorking => "連線逾時".to_string(),
                TrackerState::TrackerError => "torrent 尚未在此 tracker 註冊".to_string(),
                TrackerState::Unreachable => "無法解析主機名稱".to_string(),
                _ => String::new(),
            };
            let working = state == TrackerState::Working;
            snap.trackers.push(TrackerEntry {
                url,
                // 有三個的，後兩個同一層。
                tier: tier.min(1) as u32,
                updating: false,
                state,
                message,
                num_peers: working.then(|| self.rng.range(0, 300) as u32),
                num_seeds: working.then(|| self.rng.range(0, 800) as u32),
                num_leeches: working.then(|| self.rng.range(0, 200) as u32),
                num_downloaded: working.then(|| self.rng.range(0, 90_000) as u32),
                next_announce_secs: Some(self.rng.range(30, 1_800)),
                min_announce_secs: Some(self.rng.range(0, 60)),
                endpoints: vec![TrackerEndpoint {
                    name: "0.0.0.0:6881".to_string(),
                    bt_version: 1,
                    state,
                    message: if warn { "tracker 回報：請升級用戶端".to_string() } else { String::new() },
                }],
            });
        }
        snap.current_tracker = snap
            .trackers
            .iter()
            .find(|t| t.state == TrackerState::Working)
            .or(snap.trackers.first())
            .map(|t| t.url.clone())
            .unwrap_or_default();

        let completed = matches!(
            target,
            Uploading | ForcedUploading | StalledUploading | QueuedUploading | CheckingUploading | StoppedUploading
        ) || (matches!(target, Moving | MissingFiles | CheckingResumeData) && self.rng.chance(0.6));
        let has_metadata = !matches!(target, DownloadingMetadata | ForcedDownloadingMetadata);

        snap.has_metadata = has_metadata;
        if !has_metadata {
            snap.total_size = 0;
            snap.wanted_size = 0;
            snap.info_hash_v2 = None;
        } else if completed {
            snap.completed_size = snap.wanted_size;
            snap.total_downloaded = snap.wanted_size + self.rng.below(8 * MIB);
            snap.total_uploaded = (snap.wanted_size as f64 * self.rng.unit() * 4.0) as u64;
            snap.completed_on = snap.added_on.map(|t| t + self.rng.range(300, 86_400) as i64);
            snap.seeding_time_secs = self.rng.range(600, 90 * 86_400);
        } else {
            snap.completed_size = (snap.wanted_size as f64 * self.rng.unit() * 0.95) as u64;
            snap.total_downloaded = snap.completed_size;
            snap.total_uploaded = (snap.completed_size as f64 * self.rng.unit() * 0.6) as u64;
        }
        snap.active_time_secs = snap.seeding_time_secs + self.rng.range(120, 6 * 86_400);
        snap.availability =
            has_metadata.then(|| if completed { 1.0 + self.rng.unit() * 40.0 } else { self.rng.unit() * 6.0 });
        snap.last_seen_complete = has_metadata.then(|| self.now - self.rng.range(0, 30 * 86_400) as i64);
        snap.time_since_activity_secs = Some(self.rng.range(0, 14 * 86_400));
        // 只給還沒達到的（達到了會在第一秒就被停止）。
        if self.rng.chance(0.25) && (snap.total_uploaded as f64) < 2.0 * snap.total_downloaded.max(1) as f64 {
            snap.share_limits.ratio = Limit::Set(2.0);
            snap.ratio_limit = Some(2.0);
        }
        if self.rng.chance(0.15) {
            snap.upload_limit = self.rng.range(1, 20) * 100 * KIB;
        }
        if self.rng.chance(0.1) {
            snap.download_limit = self.rng.range(1, 40) * 500 * KIB;
        }
        snap.stopped = matches!(target, StoppedDownloading | StoppedUploading);

        let mut torrent = MockTorrent {
            snap,
            changed_at: 1,
            forced: matches!(target, ForcedDownloading | ForcedDownloadingMetadata | ForcedUploading),
            queued: matches!(target, QueuedDownloading | QueuedUploading),
            has_error: target == Error,
            missing_files: target == MissingFiles,
            resume_check_secs: if target == CheckingResumeData { self.rng.range(8, 20) as u32 } else { 0 },
            checking: matches!(target, CheckingDownloading | CheckingUploading).then(|| self.rng.unit() * 0.6),
            was_finished: target == CheckingUploading,
            moving: (target == Moving).then(|| (self.rng.range(20, 60) as u32, format!("E:\\封存\\{index}"))),
            metadata_secs: match target {
                DownloadingMetadata => Some(self.rng.range(25, 90) as u32),
                ForcedDownloadingMetadata => None,
                _ => Some(0),
            },
            base_download: match target {
                StalledDownloading => 0,
                _ => self.rng.range(200 * KIB, 24 * MIB),
            },
            base_upload: match target {
                StalledUploading => 0,
                _ => self.rng.range(20 * KIB, 6 * MIB),
            },
            files: Vec::new(),
            details: TorrentDetails::default(),
            peer_seed: self.rng.next(),
            web_seed_edits: None,
        };

        torrent.files = self.make_files(&torrent.snap);
        torrent.details = self.make_details(&torrent.snap);
        self.apply_rates(&mut torrent);
        torrent.refresh();
        torrent
    }

    fn make_files(&mut self, snap: &TorrentSnapshot) -> Vec<FileEntry> {
        if !snap.has_metadata {
            return Vec::new();
        }
        let single = snap.name.contains('.') && !snap.name.contains("Blender") && snap.name.is_ascii();
        if single {
            return vec![FileEntry {
                index: 0,
                path: snap.name.clone(),
                size: snap.total_size,
                progress: if snap.wanted_size == 0 {
                    0.0
                } else {
                    snap.completed_size as f64 / snap.wanted_size as f64
                },
                priority: DownloadPriority::Normal,
                remaining: snap.remaining_size,
                availability: snap.availability,
            }];
        }
        let count = self.rng.range(3, 9) as usize;
        let skipped = snap.wanted_size < snap.total_size;
        let mut left = snap.total_size;
        let overall = if snap.wanted_size == 0 { 0.0 } else { snap.completed_size as f64 / snap.wanted_size as f64 };
        (0..count)
            .map(|i| {
                let size = if i + 1 == count { left } else { left / (count - i) as u64 / 2 * (1 + self.rng.below(3)) };
                let size = size.min(left);
                left -= size;
                let ignored = skipped && i + 1 == count;
                let folder = if i < count / 2 { "正片" } else { "附加內容" };
                let ext = ["mkv", "srt", "nfo", "flac", "pdf", "jpg"][i % 6];
                FileEntry {
                    index: i,
                    path: format!("{}/{folder}/檔案 {:02}.{ext}", snap.name, i + 1),
                    size,
                    progress: if ignored { 0.0 } else { overall },
                    priority: if ignored {
                        DownloadPriority::Ignored
                    } else if i == 0 {
                        DownloadPriority::High
                    } else {
                        DownloadPriority::Normal
                    },
                    remaining: if ignored { 0 } else { (size as f64 * (1.0 - overall)) as u64 },
                    availability: snap.availability,
                }
            })
            .collect()
    }

    fn make_details(&mut self, snap: &TorrentSnapshot) -> TorrentDetails {
        if !snap.has_metadata {
            return TorrentDetails::default();
        }
        let piece_length = *self.rng.pick(&[MIB, 2 * MIB, 4 * MIB, 8 * MIB]);
        let piece_count = snap.total_size.div_ceil(piece_length).max(1) as u32;
        let ratio = if snap.wanted_size == 0 { 0.0 } else { snap.completed_size as f64 / snap.wanted_size as f64 };
        let cells = 200usize;
        let pieces = (0..cells)
            .map(|i| {
                let position = i as f64 / cells as f64;
                // 已完成的部分大致連續，尾端有零星缺塊。
                position < ratio * 0.92 || (position < ratio * 1.6 && self.rng.chance(ratio * 0.5)) || ratio >= 1.0
            })
            .collect();
        TorrentDetails {
            comment: if self.rng.chance(0.5) { "由官方發行頁提供".to_string() } else { String::new() },
            created_by: self
                .rng
                .pick(&["mktorrent 1.1", "qBittorrent v5.3.0", "Transmission/4.1.0", "rqbit"])
                .to_string(),
            piece_count,
            piece_length,
            pieces_have: (piece_count as f64 * ratio) as u32,
            wasted: self.rng.below(3 * MIB),
            connections: snap.seeds_connected + snap.leechers_connected,
            connections_limit: Some(100),
            reannounce_in_secs: snap.next_announce_secs,
            pieces,
        }
    }

    /// 依模擬狀態決定目前的速率與連線數。
    fn apply_rates(&mut self, torrent: &mut MockTorrent) {
        let transferring = torrent.transferring();
        let finished = torrent.finished();
        let s = &mut torrent.snap;

        if !transferring {
            s.download_rate = 0;
            s.upload_rate = 0;
            // 已停止的 torrent 沒有連線；排隊或錯誤中的也沒有。
            s.seeds_connected = 0;
            s.leechers_connected = 0;
            return;
        }

        let jitter = 0.6 + self.rng.unit() * 0.8;
        let mut download = if finished { 0 } else { (torrent.base_download as f64 * jitter) as u64 };
        let mut upload = (torrent.base_upload as f64 * (0.3 + self.rng.unit())) as u64;
        // 上傳偶爾會完全停下來（沒有下載者要資料）。
        if self.rng.chance(0.15) {
            upload = 0;
        }
        if s.download_limit > 0 {
            download = download.min(s.download_limit);
        }
        if s.upload_limit > 0 {
            upload = upload.min(s.upload_limit);
        }
        if self.session.download_limit > 0 {
            download = download.min(self.session.download_limit);
        }
        if self.session.upload_limit > 0 {
            upload = upload.min(self.session.upload_limit);
        }
        s.download_rate = download;
        s.upload_rate = upload;

        let seeds_total = s.seeds_total.unwrap_or(0);
        let leechers_total = s.leechers_total.unwrap_or(0);
        s.seeds_connected =
            if finished || torrent.base_download == 0 { 0 } else { seeds_total.min(4 + self.rng.below(40) as u32) };
        s.leechers_connected = if torrent.base_upload == 0 { 0 } else { leechers_total.min(self.rng.below(24) as u32) };
    }

    /// 重新編排佇列位置：未完成的 torrent 依目前順序編號，已完成的沒有位置。
    fn renumber_queue(&mut self) {
        let mut order: Vec<(u32, usize)> = self
            .torrents
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.finished())
            .map(|(i, t)| (t.snap.queue_position.unwrap_or(u32::MAX), i))
            .collect();
        order.sort();
        let revision = self.revision;
        for t in self.torrents.iter_mut() {
            if t.finished() && t.snap.queue_position.is_some() {
                t.snap.queue_position = None;
                t.changed_at = revision;
            }
        }
        for (position, (_, index)) in order.into_iter().enumerate() {
            let t = &mut self.torrents[index];
            if t.snap.queue_position != Some(position as u32) {
                t.snap.queue_position = Some(position as u32);
                t.changed_at = revision;
            }
        }
    }

    fn update_session(&mut self) {
        self.session.download_rate = self.torrents.iter().map(|t| t.snap.download_rate).sum();
        self.session.upload_rate = self.torrents.iter().map(|t| t.snap.upload_rate).sum();
    }

    /// 模擬一秒。
    fn step(&mut self) {
        self.revision += 1;
        self.now += 1;
        let revision = self.revision;
        let now = self.now;
        let mut queue_dirty = false;
        let global_limits = self.share_limits;
        let category_limits = self.category_limits.clone();
        let mut limit_removed = Vec::new();

        let mut torrents = std::mem::take(&mut self.torrents);
        for torrent in torrents.iter_mut() {
            let before = torrent.snap.clone();

            if torrent.resume_check_secs > 0 {
                torrent.resume_check_secs -= 1;
            }
            if let Some(progress) = torrent.checking {
                let next = progress + 0.012 + self.rng.unit() * 0.02;
                torrent.checking = (next < 1.0).then_some(next);
            }
            if let Some((secs, destination)) = torrent.moving.take() {
                if secs > 1 {
                    torrent.moving = Some((secs - 1, destination));
                } else {
                    torrent.snap.save_path = destination;
                }
            }
            if !torrent.snap.has_metadata && !torrent.snap.stopped && !torrent.queued {
                if let Some(secs) = torrent.metadata_secs {
                    if secs <= 1 {
                        torrent.snap.has_metadata = true;
                        torrent.snap.total_size = self.rng.range(300 * MIB, 12 * GIB);
                        torrent.snap.wanted_size = torrent.snap.total_size;
                        torrent.metadata_secs = Some(0);
                        torrent.files = self.make_files(&torrent.snap);
                        torrent.details = self.make_details(&torrent.snap);
                        queue_dirty = true;
                    } else {
                        torrent.metadata_secs = Some(secs - 1);
                    }
                }
            }

            let was_finished = torrent.finished();
            self.apply_rates(torrent);

            if torrent.transferring() {
                let s = &mut torrent.snap;
                let downloaded = s.download_rate.min(s.wanted_size - s.completed_size.min(s.wanted_size));
                s.completed_size += downloaded;
                s.total_downloaded += downloaded;
                s.session_downloaded += downloaded;
                s.total_uploaded += s.upload_rate;
                s.session_uploaded += s.upload_rate;
                s.active_time_secs += 1;
                if was_finished {
                    s.seeding_time_secs += 1;
                }
                s.next_announce_secs = if s.next_announce_secs == 0 { 1_800 } else { s.next_announce_secs - 1 };
                s.time_since_activity_secs = if s.download_rate > 0 || s.upload_rate > 0 {
                    Some(0)
                } else {
                    s.time_since_activity_secs.map(|t| t + 1)
                };
            } else if !torrent.snap.stopped {
                torrent.snap.time_since_activity_secs = torrent.snap.time_since_activity_secs.map(|t| t + 1);
            }

            if !was_finished && torrent.finished() {
                torrent.snap.completed_on = Some(now);
                torrent.snap.download_rate = 0;
                queue_dirty = true;
            }
            let parent_limits = share_limits::category_limits(&torrent.snap.category, &category_limits, &global_limits);
            if apply_share_limits(torrent, &parent_limits) {
                limit_removed.push(torrent.snap.id.clone());
            }

            torrent.refresh();
            if torrent.snap != before {
                torrent.changed_at = revision;
            }
        }
        self.torrents = torrents;
        if !limit_removed.is_empty() {
            self.torrents.retain(|t| !limit_removed.contains(&t.snap.id));
            self.removed.extend(limit_removed.into_iter().map(|id| (revision, id)));
            queue_dirty = true;
        }

        if queue_dirty {
            self.renumber_queue();
        }
        self.update_session();
        self.session.session_downloaded += self.session.download_rate;
        self.session.session_uploaded += self.session.upload_rate;
        self.session.dht_nodes = Some((360 + self.rng.below(40)) as u32);
        self.session.free_space = self.session.free_space.map(|f| f.saturating_sub(self.session.download_rate));
    }

    fn find(&mut self, id: &TorrentId) -> Option<&mut MockTorrent> {
        self.torrents.iter_mut().find(|t| &t.snap.id == id)
    }

    /// 分享限制改變後，「分享率上限」欄馬上顯示新的生效值。
    fn refresh_ratio_limits(&mut self) {
        self.revision += 1;
        let revision = self.revision;
        let (global, categories) = (self.share_limits, self.category_limits.clone());
        for t in self.torrents.iter_mut() {
            let parent = share_limits::category_limits(&t.snap.category, &categories, &global);
            let limit = t.snap.share_limits.resolve(&parent).ratio.value();
            if t.snap.ratio_limit != limit {
                t.snap.ratio_limit = limit;
                t.changed_at = revision;
            }
        }
    }

    fn path_rules(&self) -> PathRules {
        PathRules::new(&self.downloads, &self.category_paths)
    }

    /// 換分類；自動管理的照設定改成手動或搬過去（同真實後端）。
    fn change_category(&mut self, ids: &[TorrentId], category: &str) {
        let rules = self.path_rules();
        let manual_instead = self.downloads.auto.manual_on_category_change;
        self.modify(ids, |t| {
            let effect = category_paths::effect(t.snap.auto_managed, t.snap.category != category, manual_instead);
            t.snap.category = category.to_string();
            t.apply(effect, &rules);
        });
    }

    /// 路徑的設定改變了：受影響的改成手動或搬過去。
    fn paths_changed(&mut self, before: &PathRules, manual_instead: bool) {
        let after = self.path_rules();
        let effect = |t: &MockTorrent| {
            category_paths::effect(t.snap.auto_managed, before.moves(&after, &t.snap.category), manual_instead)
        };
        let ids: Vec<TorrentId> =
            self.torrents.iter().filter(|t| effect(t) != Effect::Nothing).map(|t| t.snap.id.clone()).collect();
        self.modify(&ids, |t| t.apply(effect(t), &after));
    }

    /// 對一批 torrent 做修改，並把它們標記為已變動。
    fn edit_trackers(
        &mut self,
        id: TorrentId,
        edit: impl FnOnce(TrackerList) -> Result<TrackerList, BackendError>,
    ) -> Result<(), BackendError> {
        let t = self.find(&id).ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了"))?;
        let mut list = Some(edit(tracker_list(&t.snap))?);
        self.modify(&[id], |t| {
            if let Some(list) = list.take() {
                set_trackers(&mut t.snap, list);
            }
        });
        Ok(())
    }

    fn modify(&mut self, ids: &[TorrentId], mut change: impl FnMut(&mut MockTorrent)) {
        self.revision += 1;
        let revision = self.revision;
        for torrent in self.torrents.iter_mut().filter(|t| ids.contains(&t.snap.id)) {
            change(torrent);
            torrent.changed_at = revision;
        }
        // 速率、狀態等衍生欄位要馬上反映（例如按下「停止」後速度立刻歸零）。
        let mut torrents = std::mem::take(&mut self.torrents);
        for torrent in torrents.iter_mut().filter(|t| ids.contains(&t.snap.id)) {
            self.apply_rates(torrent);
            torrent.refresh();
        }
        self.torrents = torrents;
        self.renumber_queue();
        self.update_session();
    }

    /// 佇列移動：`key` 回傳每一筆的新排序鍵（越小越前面）。
    fn requeue(&mut self, ids: &[TorrentId], key: impl Fn(bool, i64) -> i64) {
        self.revision += 1;
        let mut order: Vec<(i64, usize)> = self
            .torrents
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let position = i64::from(t.snap.queue_position?);
                Some((key(ids.contains(&t.snap.id), position), i))
            })
            .collect();
        order.sort();
        let revision = self.revision;
        for (position, (_, index)) in order.into_iter().enumerate() {
            let t = &mut self.torrents[index];
            if t.snap.queue_position != Some(position as u32) {
                t.snap.queue_position = Some(position as u32);
                t.changed_at = revision;
            }
        }
    }

    fn add(&mut self, request: AddRequest) -> Result<(), BackendError> {
        let (name, is_magnet) = source_name(&request.source)?;
        if request.only_files.as_ref().is_some_and(Vec::is_empty) {
            return Err(BackendError::new("沒有勾選任何檔案", "請至少勾選一個要下載的檔案"));
        }

        self.revision += 1;
        let index = self.torrents.len();
        let target = if is_magnet { TorrentState::DownloadingMetadata } else { TorrentState::Downloading };
        let mut torrent = self.make_torrent(index, target);
        torrent.snap.name = name;
        torrent.snap.category = request.category;
        torrent.snap.tags = request.tags.into_iter().collect();
        torrent.snap.auto_managed =
            request.auto_managed.unwrap_or(request.save_path.trim().is_empty() && self.downloads.auto.by_default);
        if torrent.snap.auto_managed {
            let location = self.path_rules().location(&torrent.snap.category, false);
            torrent.snap.save_path = location.when_finished.unwrap_or(location.now).display().to_string();
        } else if !request.save_path.trim().is_empty() {
            torrent.snap.save_path = request.save_path.trim().to_string();
        }
        torrent.snap.added_on = Some(self.now);
        torrent.snap.completed_on = None;
        torrent.snap.completed_size = 0;
        torrent.snap.total_downloaded = 0;
        torrent.snap.total_uploaded = 0;
        torrent.snap.active_time_secs = 0;
        torrent.snap.seeding_time_secs = 0;
        torrent.snap.stopped = request.stopped;
        torrent.snap.share_limits = request.share_limits;
        // 同真實後端：自動加到新下載的 tracker。
        let auto = self.auto_trackers.trackers(&TrackerList::default());
        let list = trackers::add(tracker_list(&torrent.snap), auto);
        set_trackers(&mut torrent.snap, list);
        torrent.snap.ratio_limit = request.share_limits.resolve(&self.share_limits).ratio.value();
        // 新增前選了檔案：檔案清單換成預覽時看到的那一份，沒勾的設成「不下載」。
        if let Some(selected) = &request.only_files {
            let preview = preview_files(&torrent.snap.name);
            torrent.snap.total_size = preview.iter().map(|f| f.size).sum();
            torrent.snap.wanted_size = preview.iter().filter(|f| selected.contains(&f.index)).map(|f| f.size).sum();
            torrent.files = preview
                .into_iter()
                .map(|f| {
                    let wanted = selected.contains(&f.index);
                    FileEntry {
                        index: f.index,
                        path: f.path,
                        size: f.size,
                        progress: 0.0,
                        priority: if wanted { DownloadPriority::Normal } else { DownloadPriority::Ignored },
                        remaining: if wanted { f.size } else { 0 },
                        availability: None,
                    }
                })
                .collect();
        }
        torrent.metadata_secs = Some(if is_magnet { 6 } else { 0 });
        torrent.changed_at = self.revision;
        if !torrent.snap.category.is_empty() && self.categories.insert(torrent.snap.category.clone()) {
            self.labels_changed_at = self.revision;
        }
        for tag in &torrent.snap.tags {
            if self.tags.insert(tag.clone()) {
                self.labels_changed_at = self.revision;
            }
        }
        self.apply_rates(&mut torrent);
        torrent.refresh();
        self.torrents.push(torrent);
        self.renumber_queue();
        self.update_session();
        Ok(())
    }
}

/// 新增來源 → (顯示名稱, 是不是磁力連結)。格式不對時回報「發生什麼事＋怎麼處理」。
fn source_name(source: &AddSource) -> Result<(String, bool), BackendError> {
    match source {
        AddSource::Url(url) => {
            let url = url.trim();
            if url.is_empty() {
                return Err(BackendError::new("沒有輸入連結", "請貼上磁力連結或 .torrent 檔的網址"));
            }
            let is_magnet = url.starts_with("magnet:");
            if !is_magnet && !url.starts_with("http://") && !url.starts_with("https://") {
                return Err(BackendError::new("這不是有效的連結", "請確認是以 magnet:、http:// 或 https:// 開頭"));
            }
            let name = url
                .split(['?', '&'])
                .find_map(|part| part.strip_prefix("dn="))
                .map(|dn| dn.replace('+', " "))
                .filter(|dn| !dn.is_empty())
                .unwrap_or_else(|| url.chars().take(60).collect());
            Ok((name, is_magnet))
        }
        AddSource::File(path) => {
            let path = path.trim();
            if !path.to_ascii_lowercase().ends_with(".torrent") {
                return Err(BackendError::new("這不是 .torrent 檔", "請選擇副檔名為 .torrent 的檔案"));
            }
            let stem = path.rsplit(['\\', '/']).next().unwrap_or(path);
            Ok((stem.trim_end_matches(".torrent").to_string(), false))
        }
        AddSource::Bytes { name, .. } => Ok((name.clone(), false)),
    }
}

/// 假資料的預覽檔案清單：由名稱決定（同一個名稱每次都一樣），新增時沿用同一份。
pub fn preview_files(name: &str) -> Vec<PreviewFile> {
    let seed = name.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211));
    let entries = [
        ("正片/第 01 集.mkv", 900),
        ("正片/第 02 集.mkv", 870),
        ("正片/第 03 集.mkv", 910),
        ("字幕/繁體中文.srt", 1),
        ("附加內容/幕後花絮.mp4", 320),
        ("附加內容/海報.jpg", 2),
        ("說明.txt", 0),
    ];
    entries
        .iter()
        .enumerate()
        .map(|(index, (path, mib))| PreviewFile {
            index,
            path: format!("{name}/{path}"),
            size: (*mib as u64 * MIB + (seed >> (index * 7)) % (MIB / 2)).max(1024),
        })
        .collect()
}

/// 使用者改過清單時：產生的假資料裡還在的保留原狀態，新加的是「閒置」。
fn mock_web_seeds(t: &MockTorrent) -> Vec<WebSeedEntry> {
    let generated = make_web_seeds(t.peer_seed, &t.snap);
    match &t.web_seed_edits {
        None => generated,
        Some(urls) => urls
            .iter()
            .map(|url| {
                generated.iter().find(|g| &g.url == url).cloned().unwrap_or_else(|| WebSeedEntry {
                    url: url.clone(),
                    state: WebSeedState::Idle,
                    downloaded: 0,
                    message: String::new(),
                })
            })
            .collect(),
    }
}

/// 由種子產生固定的假 peer 清單。
/// 大約四分之一的 torrent 有 HTTP 來源（網址用保留給文件的 example.org，RFC 2606）。
fn make_web_seeds(seed: u64, snap: &TorrentSnapshot) -> Vec<WebSeedEntry> {
    let mut rng = Rng::new(seed ^ 0x5eed);
    if rng.below(4) != 0 {
        return Vec::new();
    }
    let downloading = snap.download_rate > 0;
    let count = 1 + rng.below(3) as usize;
    (0..count)
        .map(|i| {
            let state = match (i, downloading) {
                (0, true) => WebSeedState::Downloading,
                (2, _) => WebSeedState::Error,
                _ => WebSeedState::Idle,
            };
            WebSeedEntry {
                url: format!("https://mirror{}.example.org/pub/", i + 1),
                state,
                downloaded: if state == WebSeedState::Error { 0 } else { snap.total_downloaded / (count as u64 + 1) },
                message: if state == WebSeedState::Error {
                    "伺服器上找不到這個檔案（HTTP 404），稍後會重試；如果一直這樣，這個來源可能已經失效".into()
                } else {
                    String::new()
                },
            }
        })
        .collect()
}

fn make_peers(seed: u64, snap: &TorrentSnapshot) -> Vec<PeerInfo> {
    let mut rng = Rng::new(seed);
    let count = (snap.seeds_connected + snap.leechers_connected) as usize;
    (0..count)
        .map(|i| {
            let is_seed = i < snap.seeds_connected as usize;
            // 位址取自保留給文件使用的網段（RFC 5737、RFC 3849）。
            let ip = match rng.below(4) {
                0 => format!("192.0.2.{}", rng.range(1, 255)),
                1 => format!("198.51.100.{}", rng.range(1, 255)),
                2 => format!("203.0.113.{}", rng.range(1, 255)),
                _ => format!("2001:db8::{:x}:{:x}", rng.below(0xffff), rng.below(0xffff)),
            };
            let client = rng.pick(CLIENTS).to_string();
            let utp = rng.chance(0.3);
            PeerInfo {
                country: rng.pick(COUNTRIES).to_string(),
                ip,
                port: rng.range(1_025, 65_535) as u16,
                connection: if utp { "μTP".to_string() } else { "BT".to_string() },
                flags: if is_seed { "D E".to_string() } else { "U I E".to_string() },
                flags_description: if is_seed {
                    "D＝正在從對方下載；E＝加密連線".to_string()
                } else {
                    "U＝正在上傳給對方；I＝外來連線；E＝加密連線".to_string()
                },
                peer_id_client: client.clone(),
                client,
                progress: Some(if is_seed { 1.0 } else { rng.unit() }),
                download_rate: if is_seed && snap.download_rate > 0 { rng.range(0, 2 * MIB) } else { 0 },
                upload_rate: if !is_seed && snap.upload_rate > 0 { rng.range(0, MIB) } else { 0 },
                total_downloaded: rng.range(0, 800 * MIB),
                total_uploaded: rng.range(0, 300 * MIB),
                relevance: Some(if is_seed { 1.0 - snap.progress } else { rng.unit() * (1.0 - snap.progress) }),
            }
        })
        .collect()
}

impl TorrentBackend for MockBackend {
    fn name(&self) -> &'static str {
        "MockBackend（假資料）"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::ALL
    }

    fn poll(&self, since: Revision) -> Delta {
        let mut inner = self.lock();

        if self.auto_advance {
            let now = Instant::now();
            match inner.last_step {
                None => inner.last_step = Some(now),
                Some(last) => {
                    // 最多一次補 5 秒，避免視窗長時間沒有重繪後一次算太久。
                    let elapsed = now.duration_since(last).as_secs().min(5);
                    for _ in 0..elapsed {
                        inner.step();
                    }
                    if elapsed > 0 {
                        inner.last_step = Some(now);
                    }
                }
            }
        }

        Delta {
            revision: inner.revision,
            changed: inner.torrents.iter().filter(|t| t.changed_at > since).map(|t| t.snap.clone()).collect(),
            removed: inner.removed.iter().filter(|(rev, _)| *rev > since).map(|(_, id)| id.clone()).collect(),
            session: inner.session.clone(),
            labels_changed: inner.labels_changed_at > since,
            errors: Vec::new(),
            duplicates: Vec::new(),
        }
    }

    fn details(&self, id: &TorrentId) -> Option<TorrentDetails> {
        let inner = self.lock();
        inner.torrents.iter().find(|t| &t.snap.id == id).map(|t| {
            let mut details = t.details.clone();
            details.connections = t.snap.seeds_connected + t.snap.leechers_connected;
            details.reannounce_in_secs = t.snap.next_announce_secs;
            details.pieces_have = (f64::from(details.piece_count) * t.snap.progress) as u32;
            details
        })
    }

    fn peers(&self, id: &TorrentId) -> Vec<PeerInfo> {
        let inner = self.lock();
        inner
            .torrents
            .iter()
            .find(|t| &t.snap.id == id)
            .map(|t| make_peers(t.peer_seed, &t.snap))
            .unwrap_or_default()
            .into_iter()
            // 永久封鎖的不會再連上。
            .filter(|p| !inner.ip_filter.banned.contains(&p.ip))
            .collect()
    }

    fn web_seeds(&self, id: &TorrentId) -> Vec<WebSeedEntry> {
        let inner = self.lock();
        inner.torrents.iter().find(|t| &t.snap.id == id).map(mock_web_seeds).unwrap_or_default()
    }

    fn files(&self, id: &TorrentId) -> Vec<FileEntry> {
        let inner = self.lock();
        inner
            .torrents
            .iter()
            .find(|t| &t.snap.id == id)
            .map(|t| {
                let overall = if t.snap.wanted_size == 0 {
                    0.0
                } else {
                    t.snap.completed_size as f64 / t.snap.wanted_size as f64
                };
                t.files
                    .iter()
                    .cloned()
                    .map(|mut file| {
                        if file.priority != DownloadPriority::Ignored {
                            file.progress = overall;
                            file.remaining = (file.size as f64 * (1.0 - overall)) as u64;
                        }
                        file
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn categories(&self) -> Vec<String> {
        self.lock().categories.iter().cloned().collect()
    }

    fn tags(&self) -> Vec<String> {
        self.lock().tags.iter().cloned().collect()
    }

    fn default_save_path(&self) -> String {
        self.lock().downloads.save_path.clone()
    }

    fn statistics(&self) -> Option<crate::backend::Statistics> {
        let inner = self.lock();
        let snaps = || inner.torrents.iter().map(|t| &t.snap);
        // 示範值：歷來的量是這次的加上一段「以前」的量。
        Some(crate::backend::Statistics {
            all_time_upload: 1_234 * GIB + snaps().map(|t| t.total_uploaded).sum::<u64>(),
            all_time_download: 987 * GIB + snaps().map(|t| t.total_downloaded).sum::<u64>(),
            session_waste: 37 * MIB + 412 * KIB,
            connected_peers: snaps().map(|t| t.seeds_connected + t.leechers_connected).sum(),
            queued_tracker_announces: snaps().flat_map(|t| &t.trackers).filter(|e| e.updating).count() as u32,
            disk: crate::backend::DiskStatistics {
                buffered_bytes: 18 * MIB,
                queued_bytes: MIB + 512 * KIB,
                peers_waiting_to_read: 3,
                peers_waiting_to_write: 1,
                queued_jobs: 2,
                average_job_micros: 842,
                request_latency_micros: 12_400,
            },
        })
    }

    fn download_settings(&self) -> Option<DownloadSettings> {
        Some(self.lock().downloads.clone())
    }

    fn preview(&self, source: AddSource) -> PreviewFuture {
        // 假資料：馬上回傳（真正的引擎遇到磁力連結要先從網路取得 metadata）。
        let result = source_name(&source).map(|(name, _)| TorrentPreview { files: preview_files(&name), name });
        Box::pin(async move { result })
    }

    fn queue_settings(&self) -> Option<QueueSettings> {
        Some(self.lock().queue)
    }

    fn global_share_limits(&self) -> Option<ShareLimits> {
        Some(self.lock().share_limits)
    }

    fn upload_slots(&self) -> Option<UploadSlots> {
        Some(self.lock().upload_slots)
    }

    fn listen_port(&self) -> Option<u16> {
        self.lock().connection.port
    }

    fn connection_settings(&self) -> Option<ConnectionSettings> {
        Some(self.lock().connection.clone())
    }

    fn connection_limits(&self) -> Option<ConnectionLimits> {
        Some(self.lock().connection_limits)
    }

    fn auto_trackers(&self) -> Option<AutoTrackers> {
        Some(self.lock().auto_trackers.clone())
    }

    fn ip_filter(&self) -> Option<IpFilterSettings> {
        Some(self.lock().ip_filter.clone())
    }

    fn speed_settings(&self) -> Option<SpeedSettings> {
        Some(self.lock().speed)
    }

    fn category_share_limits(&self) -> Option<std::collections::HashMap<String, ShareLimits>> {
        Some(self.lock().category_limits.clone())
    }

    fn category_paths(&self) -> std::collections::HashMap<String, CategoryPaths> {
        self.lock().category_paths.clone()
    }

    fn peer_protocol(&self) -> Option<PeerProtocol> {
        Some(self.lock().peer_protocol)
    }

    fn encryption(&self) -> Option<EncryptionMode> {
        Some(self.lock().encryption)
    }

    fn execute(&self, command: Command) -> Result<(), BackendError> {
        let mut inner = self.lock();
        match command {
            Command::Start(ids) => inner.modify(&ids, |t| {
                t.snap.stopped = false;
                t.forced = false;
            }),
            Command::Stop(ids) => inner.modify(&ids, |t| {
                t.snap.stopped = true;
                t.forced = false;
            }),
            Command::ForceStart(ids) => inner.modify(&ids, |t| {
                t.snap.stopped = false;
                t.queued = false;
                t.forced = true;
            }),
            Command::Remove { ids, delete_files: _ } => {
                inner.revision += 1;
                let revision = inner.revision;
                let (gone, kept): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut inner.torrents).into_iter().partition(|t| ids.contains(&t.snap.id));
                inner.torrents = kept;
                inner.removed.extend(gone.into_iter().map(|t| (revision, t.snap.id)));
                inner.renumber_queue();
                inner.update_session();
            }
            Command::Recheck(ids) => inner.modify(&ids, |t| {
                if t.snap.has_metadata {
                    t.was_finished = t.finished();
                    t.checking = Some(0.0);
                    t.missing_files = false;
                    t.has_error = false;
                }
            }),
            Command::AddWebSeeds { id, urls } => inner.modify(std::slice::from_ref(&id), |t| {
                let mut list = mock_web_seeds(t).into_iter().map(|s| s.url).collect::<Vec<_>>();
                for url in &urls {
                    if !list.contains(url) {
                        list.push(url.clone());
                    }
                }
                t.web_seed_edits = Some(list);
            }),
            Command::RemoveWebSeeds { id, urls } => inner.modify(std::slice::from_ref(&id), |t| {
                let list = mock_web_seeds(t).into_iter().map(|s| s.url).filter(|u| !urls.contains(u)).collect();
                t.web_seed_edits = Some(list);
            }),
            Command::Reannounce(ids) => inner.modify(&ids, |t| {
                t.snap.next_announce_secs = 1_800;
                for tracker in &mut t.snap.trackers {
                    tracker.next_announce_secs = Some(1_800);
                }
            }),
            Command::Rename { id, name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(BackendError::new("名稱不能是空白", "請輸入新的名稱"));
                }
                inner.modify(&[id], |t| t.snap.name = name.clone());
            }
            Command::SetCategory { ids, category } => {
                if !category.is_empty() && inner.categories.insert(category.clone()) {
                    inner.labels_changed_at = inner.revision + 1;
                }
                inner.change_category(&ids, &category);
            }
            Command::SetCategoryPaths { category, paths } => {
                let paths = category_paths::checked(paths)?;
                let before = inner.path_rules();
                inner.revision += 1;
                for name in crate::backend::store::with_parents(&category) {
                    if inner.categories.insert(name) {
                        inner.labels_changed_at = inner.revision;
                    }
                }
                inner.category_paths.insert(category, paths);
                let manual_instead = inner.downloads.auto.manual_on_category_path_change;
                inner.paths_changed(&before, manual_instead);
            }
            Command::SetAutoManaged { ids, enabled } => {
                let rules = inner.path_rules();
                inner.modify(&ids, |t| {
                    if t.snap.auto_managed != enabled {
                        t.snap.auto_managed = enabled;
                        if enabled {
                            t.relocate(&rules);
                        }
                    }
                });
            }
            Command::AddTags { ids, tags } => {
                for tag in &tags {
                    if inner.tags.insert(tag.clone()) {
                        inner.labels_changed_at = inner.revision + 1;
                    }
                }
                inner.modify(&ids, |t| t.snap.tags.extend(tags.iter().cloned()));
            }
            Command::RemoveTags { ids, tags } => inner.modify(&ids, |t| {
                for tag in &tags {
                    t.snap.tags.remove(tag);
                }
            }),
            Command::ExportTorrents { folder, .. } => {
                if folder.trim().is_empty() {
                    return Err(BackendError::new("沒有指定匯出的資料夾", "請輸入要存放 .torrent 檔的資料夾路徑"));
                }
            }
            Command::Move { ids, save_path } => {
                let save_path = save_path.trim().to_string();
                if save_path.is_empty() {
                    return Err(BackendError::new("沒有指定新的儲存位置", "請輸入要搬移到的資料夾路徑"));
                }
                inner.modify(&ids, |t| {
                    t.snap.auto_managed = false;
                    t.moving = Some((5, save_path.clone()));
                });
            }
            Command::SetDownloadLimit { ids, limit } => inner.modify(&ids, |t| t.snap.download_limit = limit),
            Command::SetUploadLimit { ids, limit } => inner.modify(&ids, |t| t.snap.upload_limit = limit),
            Command::SetSequential { ids, enabled } => inner.modify(&ids, |t| t.snap.sequential = enabled),
            Command::SetFirstLastPiece { ids, enabled } => inner.modify(&ids, |t| t.snap.first_last_piece = enabled),
            Command::SetSuperSeeding { ids, enabled } => inner.modify(&ids, |t| t.snap.super_seeding = enabled),
            Command::SetShareLimits { ids, limits } => {
                inner.modify(&ids, |t| t.snap.share_limits = limits);
                inner.refresh_ratio_limits();
            }
            Command::SetCategoryShareLimits { category, limits } => {
                let category = category.trim().trim_matches('/').to_string();
                if category.is_empty() {
                    return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
                }
                inner.revision += 1;
                for name in crate::backend::store::with_parents(&category) {
                    if inner.categories.insert(name) {
                        inner.labels_changed_at = inner.revision;
                    }
                }
                if limits == ShareLimits::default() {
                    inner.category_limits.remove(&category);
                } else {
                    inner.category_limits.insert(category, limits);
                }
                inner.refresh_ratio_limits();
            }
            Command::SetUploadSlots(slots) => inner.upload_slots = slots,
            Command::SetConnectionLimits(limits) => inner.connection_limits = limits,
            Command::SetAutoTrackers(auto) => inner.auto_trackers = auto,
            Command::SetIpFilter(filter) => {
                if let Some(bad) = filter.banned.iter().find(|ip| crate::ip_filter::parse_ip(ip).is_none()) {
                    return Err(BackendError::new(
                        format!("「{bad}」不是正確的 IP 位址"),
                        "請一行輸入一個 IPv4 或 IPv6 位址",
                    ));
                }
                inner.ip_filter = filter;
            }
            Command::SetConnectionSettings(settings) => {
                if settings.port == Some(0) {
                    return Err(BackendError::new("監聽埠不正確", "請輸入 1 到 65535 之間的數字"));
                }
                crate::net::set(settings.proxy.clone());
                inner.connection = ConnectionSettings { max_checking: settings.max_checking.max(1), ..settings };
            }
            Command::SetGlobalShareLimits(limits) => {
                inner.share_limits = limits;
                inner.refresh_ratio_limits();
            }
            Command::SetFilePriority { id, files, priority } => inner.modify(&[id], |t| {
                for file in t.files.iter_mut().filter(|f| files.contains(&f.index)) {
                    file.priority = priority;
                }
                // 「不下載」的檔案不計入要下載的大小。
                let wanted: u64 =
                    t.files.iter().filter(|f| f.priority != DownloadPriority::Ignored).map(|f| f.size).sum();
                if !t.files.is_empty() {
                    let ratio = if t.snap.wanted_size == 0 {
                        0.0
                    } else {
                        t.snap.completed_size as f64 / t.snap.wanted_size as f64
                    };
                    t.snap.wanted_size = wanted;
                    t.snap.completed_size = (wanted as f64 * ratio.min(1.0)) as u64;
                }
            }),
            Command::QueueTop(ids) => inner.requeue(&ids, |hit, pos| if hit { pos - 1_000_000 } else { pos }),
            Command::QueueBottom(ids) => inner.requeue(&ids, |hit, pos| if hit { pos + 1_000_000 } else { pos }),
            // 上移一格：排序鍵用「位置×2」，被選取的減 3，就會剛好插到前一筆之前。
            Command::QueueUp(ids) => inner.requeue(&ids, |hit, pos| if hit { pos * 2 - 3 } else { pos * 2 }),
            Command::QueueDown(ids) => inner.requeue(&ids, |hit, pos| if hit { pos * 2 + 3 } else { pos * 2 }),
            Command::Add(request) => inner.add(request)?,
            Command::AddWith(request, extras) => {
                inner.add(request)?;
                let revision = inner.revision;
                if let Some(t) = inner.torrents.last_mut() {
                    t.changed_at = revision;
                    if let Some(name) = extras.name {
                        t.snap.name = name;
                    }
                    t.snap.sequential = extras.sequential;
                    t.snap.first_last_piece = extras.first_last_piece;
                    t.snap.download_limit = extras.download_limit;
                    t.snap.upload_limit = extras.upload_limit;
                }
            }
            Command::RemoveCategory(name) => {
                // 同 qBittorrent `removeCategory`：連子分類一起刪，torrent 改到父分類。
                inner.revision += 1;
                let prefix = format!("{name}/");
                let inside = |c: &str| c == name || c.starts_with(&prefix);
                let before = inner.categories.len();
                inner.categories.retain(|c| !inside(c));
                if inner.categories.len() != before {
                    inner.labels_changed_at = inner.revision;
                }
                inner.category_limits.retain(|c, _| !inside(c));
                let parent = share_limits::parent_category(&name).to_string();
                let ids: Vec<TorrentId> =
                    inner.torrents.iter().filter(|t| inside(&t.snap.category)).map(|t| t.snap.id.clone()).collect();
                inner.change_category(&ids, &parent);
                inner.category_paths.retain(|c, _| !inside(c));
                inner.refresh_ratio_limits();
            }
            Command::CreateTag(name) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(BackendError::new("標籤名稱不能是空白", "請輸入標籤名稱"));
                }
                inner.revision += 1;
                if inner.tags.insert(name) {
                    inner.labels_changed_at = inner.revision;
                }
            }
            Command::RemoveTag(name) => {
                inner.revision += 1;
                if inner.tags.remove(&name) {
                    inner.labels_changed_at = inner.revision;
                }
                let ids: Vec<TorrentId> =
                    inner.torrents.iter().filter(|t| t.snap.tags.contains(&name)).map(|t| t.snap.id.clone()).collect();
                inner.modify(&ids, |t| {
                    t.snap.tags.remove(&name);
                });
            }
            Command::SetGlobalDownloadLimit(limit) => {
                inner.revision += 1;
                inner.session.download_limit = limit;
            }
            Command::SetGlobalUploadLimit(limit) => {
                inner.revision += 1;
                inner.session.upload_limit = limit;
            }
            Command::SetQueueSettings(settings) => inner.queue = settings,
            Command::SetPeerProtocol(protocol) => inner.peer_protocol = protocol,
            Command::SetEncryption(mode) => inner.encryption = mode,
            Command::SetAltSpeed(enabled) => {
                inner.revision += 1;
                inner.session.alt_speed_enabled = enabled;
                let s = inner.speed;
                (inner.session.download_limit, inner.session.upload_limit) =
                    if enabled { (s.alt_download, s.alt_upload) } else { (s.download, s.upload) };
            }
            Command::SetLocation { ids, save_path, download_path } => {
                let absolute = |p: &str| !p.trim().is_empty() && std::path::Path::new(p.trim()).is_absolute();
                if !absolute(&save_path) || download_path.as_deref().is_some_and(|p| !absolute(p)) {
                    return Err(BackendError::new(
                        "儲存位置要是完整的資料夾路徑",
                        format!("請輸入像「{}」這樣完整的路徑", crate::platform::example_path("下載")),
                    ));
                }
                inner.modify(&ids, |t| {
                    t.snap.auto_managed = false;
                    t.snap.save_path = save_path.trim().to_string();
                    t.snap.download_path = match &download_path {
                        Some(dp) if t.snap.progress < 1.0 => dp.trim().to_string(),
                        _ => String::new(),
                    };
                });
            }
            Command::SetPeerDiscovery { ids, dht_disabled, pex_disabled, lsd_disabled } => inner.modify(&ids, |t| {
                t.snap.dht_disabled = dht_disabled.unwrap_or(t.snap.dht_disabled);
                t.snap.pex_disabled = pex_disabled.unwrap_or(t.snap.pex_disabled);
                t.snap.lsd_disabled = lsd_disabled.unwrap_or(t.snap.lsd_disabled);
            }),
            Command::AddTrackers { id, trackers } => {
                inner.edit_trackers(id, |list| Ok(trackers::add(list, trackers)))?;
            }
            Command::EditTracker { id, old, new } => {
                inner.edit_trackers(id, |list| trackers::edit(list, &old, &new))?;
            }
            Command::RemoveTrackers { id, urls } => {
                inner.edit_trackers(id, |list| Ok(trackers::remove(list, &urls)))?;
            }
            Command::MoveTrackers { id, urls, up } => {
                inner.edit_trackers(id, |list| Ok(trackers::move_tier(list, &urls, up)))?;
            }
            Command::ReannounceTrackers { id, urls } => inner.modify(&[id], |t| {
                for e in t.snap.trackers.iter_mut().filter(|e| urls.contains(&e.url)) {
                    e.updating = true;
                }
            }),
            Command::BanPeers(ips) => {
                inner.revision += 1;
                for ip in ips {
                    if !inner.ip_filter.banned.contains(&ip) {
                        inner.ip_filter.banned.push(ip);
                    }
                }
            }
            Command::AddPeers { id, .. } => {
                let t = inner.find(&id).ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了"))?;
                if t.snap.is_private {
                    return Err(BackendError::new(
                        "私人 torrent 不能自己新增使用者",
                        "私人 torrent 只能從它的 tracker 取得使用者",
                    ));
                }
            }
            Command::SetDownloadSettings(settings) => {
                inner.revision += 1;
                let before = inner.path_rules();
                inner.downloads = settings;
                let manual_instead = inner.downloads.auto.manual_on_default_path_change;
                inner.paths_changed(&before, manual_instead);
            }
            Command::SetSpeedSettings(speed) => {
                inner.revision += 1;
                inner.speed = speed;
                (inner.session.download_limit, inner.session.upload_limit) = if inner.session.alt_speed_enabled {
                    (speed.alt_download, speed.alt_upload)
                } else {
                    (speed.download, speed.upload)
                };
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::tracker_host_of;
    use std::collections::HashSet;

    fn all(backend: &MockBackend) -> Vec<TorrentSnapshot> {
        backend.poll(0).changed
    }

    fn by_state(backend: &MockBackend, state: TorrentState) -> TorrentSnapshot {
        all(backend).into_iter().find(|t| t.state == state).unwrap_or_else(|| panic!("找不到 {state:?} 的 torrent"))
    }

    #[test]
    fn same_seed_gives_same_data() {
        let a = all(&MockBackend::manual(7, 80));
        let b = all(&MockBackend::manual(7, 80));
        assert_eq!(a, b);
        let c = all(&MockBackend::manual(8, 80));
        assert_ne!(a, c);
    }

    #[test]
    fn covers_every_state_except_unknown() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let torrents = all(&backend);
        assert_eq!(torrents.len(), DEFAULT_COUNT);
        let states: HashSet<TorrentState> = torrents.iter().map(|t| t.state).collect();
        for state in TorrentState::ALL {
            if state != TorrentState::Unknown {
                assert!(states.contains(&state), "假資料缺少 {state:?}");
            }
        }
        assert!(!states.contains(&TorrentState::Unknown));
    }

    #[test]
    fn snapshots_are_internally_consistent() {
        let backend = MockBackend::manual(3, 300);
        backend.advance(5);
        let mut ids = HashSet::new();
        for t in all(&backend) {
            assert!(ids.insert(t.id.clone()), "id 不可重複");
            assert!(t.completed_size <= t.wanted_size, "{}", t.name);
            assert!(t.wanted_size <= t.total_size, "{}", t.name);
            assert_eq!(t.remaining_size, t.wanted_size - t.completed_size);
            assert!((0.0..=1.0).contains(&t.progress));
            if t.stopped {
                assert_eq!((t.download_rate, t.upload_rate), (0, 0), "已停止的 torrent 速率要是 0");
            }
            if t.state.is_completed() {
                assert_eq!(t.remaining_size, 0, "{} {:?}", t.name, t.state);
                assert!(t.queue_position.is_none(), "已完成的 torrent 沒有佇列位置");
            }
            if t.state == TorrentState::Downloading {
                assert!(t.download_rate > 0);
            }
            if t.state == TorrentState::Uploading {
                assert!(t.upload_rate > 0);
            }
            if t.state.is_stalled() {
                assert_eq!(
                    if t.state == TorrentState::StalledDownloading { t.download_rate } else { t.upload_rate },
                    0
                );
            }
            assert_eq!(t.state.is_errored() && t.state == TorrentState::Error, !t.error_message.is_empty());
        }
    }

    #[test]
    fn queue_positions_are_contiguous() {
        let backend = MockBackend::manual(5, 120);
        let mut positions: Vec<u32> = all(&backend).iter().filter_map(|t| t.queue_position).collect();
        positions.sort();
        assert_eq!(positions, (0..positions.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn poll_returns_only_what_changed() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let first = backend.poll(0);
        assert_eq!(first.changed.len(), DEFAULT_COUNT);

        // 沒有推進時間：沒有任何變動。
        let idle = backend.poll(first.revision);
        assert!(idle.changed.is_empty());
        assert!(idle.removed.is_empty());
        assert_eq!(idle.revision, first.revision);

        backend.advance(1);
        let delta = backend.poll(first.revision);
        assert!(delta.revision > first.revision);
        assert!(!delta.changed.is_empty());
        assert!(delta.changed.len() < DEFAULT_COUNT, "已停止的 torrent 不應該出現在變動清單");
        assert!(delta.changed.iter().all(|t| !t.stopped || t.state == TorrentState::Moving));
    }

    #[test]
    fn downloading_makes_progress() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let before = by_state(&backend, TorrentState::Downloading);
        backend.advance(3);
        let after = all(&backend).into_iter().find(|t| t.id == before.id).unwrap();
        assert!(after.completed_size > before.completed_size);
        assert!(after.session_downloaded > 0);
        assert_eq!(after.active_time_secs, before.active_time_secs + 3);
    }

    #[test]
    fn stop_and_start() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let t = by_state(&backend, TorrentState::Downloading);
        let rev = backend.poll(0).revision;

        backend.execute(Command::Stop(vec![t.id.clone()])).unwrap();
        let delta = backend.poll(rev);
        assert_eq!(delta.changed.len(), 1, "只有被停止的那一筆有變動");
        let stopped = &delta.changed[0];
        assert_eq!(stopped.state, TorrentState::StoppedDownloading);
        assert!(stopped.stopped);
        assert_eq!(stopped.download_rate, 0);
        assert_eq!(stopped.eta_secs, MAX_ETA_SECS);

        backend.execute(Command::Start(vec![t.id.clone()])).unwrap();
        let started = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        assert!(!started.stopped);
        assert!(started.state.is_downloading());

        backend.execute(Command::ForceStart(vec![t.id.clone()])).unwrap();
        let forced = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(forced.state, TorrentState::ForcedDownloading);
    }

    #[test]
    fn stopping_a_seed_shows_completed() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let t = by_state(&backend, TorrentState::Uploading);
        backend.execute(Command::Stop(vec![t.id.clone()])).unwrap();
        let stopped = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(stopped.state, TorrentState::StoppedUploading);
    }

    #[test]
    fn remove_reports_removed_ids() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let victim = all(&backend)[3].id.clone();
        let rev = backend.poll(0).revision;
        backend.execute(Command::Remove { ids: vec![victim.clone()], delete_files: false }).unwrap();
        let delta = backend.poll(rev);
        assert_eq!(delta.removed, vec![victim.clone()]);
        assert_eq!(all(&backend).len(), DEFAULT_COUNT - 1);
        assert!(all(&backend).iter().all(|t| t.id != victim));
    }

    #[test]
    fn recheck_goes_through_checking() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let t = by_state(&backend, TorrentState::StalledUploading);
        backend.execute(Command::Recheck(vec![t.id.clone()])).unwrap();
        let checking = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(checking.state, TorrentState::CheckingUploading);
        assert_eq!(checking.progress, 0.0);
        backend.advance(120);
        let done = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        assert!(!done.state.is_checking(), "檢查應該會結束");
        assert!(done.state.is_completed());
    }

    #[test]
    fn category_and_tags() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let id = all(&backend)[0].id.clone();
        let rev = backend.poll(0).revision;

        backend.execute(Command::SetCategory { ids: vec![id.clone()], category: "新分類".into() }).unwrap();
        backend.execute(Command::AddTags { ids: vec![id.clone()], tags: vec!["新標籤".into()] }).unwrap();
        let delta = backend.poll(rev);
        assert!(delta.labels_changed);
        assert!(backend.categories().contains(&"新分類".to_string()));
        assert!(backend.tags().contains(&"新標籤".to_string()));
        let t = all(&backend).into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(t.category, "新分類");
        assert!(t.tags.contains("新標籤"));

        backend.execute(Command::RemoveTags { ids: vec![id.clone()], tags: vec!["新標籤".into()] }).unwrap();
        backend.execute(Command::RemoveCategory("新分類".into())).unwrap();
        let t = all(&backend).into_iter().find(|x| x.id == id).unwrap();
        assert!(t.category.is_empty());
        assert!(!t.tags.contains("新標籤"));
        assert!(!backend.categories().contains(&"新分類".to_string()));
    }

    #[test]
    fn queue_moves() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let position_of = |id: &TorrentId| all(&backend).into_iter().find(|t| &t.id == id).unwrap().queue_position;
        let third = all(&backend).into_iter().find(|t| t.queue_position == Some(2)).unwrap().id;

        backend.execute(Command::QueueUp(vec![third.clone()])).unwrap();
        assert_eq!(position_of(&third), Some(1));
        backend.execute(Command::QueueDown(vec![third.clone()])).unwrap();
        assert_eq!(position_of(&third), Some(2));
        backend.execute(Command::QueueTop(vec![third.clone()])).unwrap();
        assert_eq!(position_of(&third), Some(0));
        backend.execute(Command::QueueBottom(vec![third.clone()])).unwrap();
        let last = all(&backend).iter().filter_map(|t| t.queue_position).max().unwrap();
        assert_eq!(position_of(&third), Some(last));

        // 位置仍然連續、不重複。
        let mut positions: Vec<u32> = all(&backend).iter().filter_map(|t| t.queue_position).collect();
        positions.sort();
        assert_eq!(positions, (0..positions.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn add_magnet_then_metadata_arrives() {
        let backend = MockBackend::manual(1, 20);
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::Url("magnet:?xt=urn:btih:abc&dn=測試+檔案".into()),
                save_path: String::new(),
                auto_managed: None,
                category: "書籍".into(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let added = all(&backend).into_iter().find(|t| t.name == "測試 檔案").expect("應該新增了一筆");
        assert_eq!(added.state, TorrentState::DownloadingMetadata);
        assert!(!added.has_metadata);
        assert_eq!(added.category, "書籍");

        backend.advance(10);
        let later = all(&backend).into_iter().find(|t| t.id == added.id).unwrap();
        assert!(later.has_metadata);
        assert!(later.total_size > 0);
        assert!(!backend.files(&added.id).is_empty());
    }

    #[test]
    fn add_rejects_bad_input_with_helpful_message() {
        let backend = MockBackend::manual(1, 5);
        let request = |source| AddRequest {
            source,
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        };

        let e = backend.execute(Command::Add(request(AddSource::Url("  ".into())))).unwrap_err();
        assert!(e.message().contains("請"), "{}", e.message());
        let e = backend.execute(Command::Add(request(AddSource::Url("ftp://x".into())))).unwrap_err();
        assert!(e.message().contains("magnet:"));
        let e = backend.execute(Command::Add(request(AddSource::File("C:\\a.txt".into())))).unwrap_err();
        assert!(e.message().contains(".torrent"));
        assert_eq!(all(&backend).len(), 5, "失敗時不應該新增任何東西");
    }

    #[test]
    fn details_peers_and_files() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let t = by_state(&backend, TorrentState::Downloading);

        let details = backend.details(&t.id).unwrap();
        assert!(details.piece_count > 0);
        assert!(!details.pieces.is_empty());

        let peers = backend.peers(&t.id);
        assert_eq!(peers.len() as u32, t.seeds_connected + t.leechers_connected);
        assert_eq!(peers, backend.peers(&t.id), "同一筆 torrent 的 peer 清單要穩定");

        let files = backend.files(&t.id);
        assert!(!files.is_empty());
        assert_eq!(files.iter().map(|f| f.size).sum::<u64>(), t.total_size);

        assert!(backend.details(&TorrentId::from("不存在")).is_none());
        assert!(backend.peers(&TorrentId::from("不存在")).is_empty());
    }

    #[test]
    fn file_priority_changes_wanted_size() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        let t = all(&backend).into_iter().find(|t| backend.files(&t.id).len() > 2).expect("要有多檔案的 torrent");
        let files = backend.files(&t.id);
        let first = &files[0];
        backend
            .execute(Command::SetFilePriority {
                id: t.id.clone(),
                files: vec![first.index],
                priority: DownloadPriority::Ignored,
            })
            .unwrap();
        let after = all(&backend).into_iter().find(|x| x.id == t.id).unwrap();
        let wanted: u64 =
            backend.files(&t.id).iter().filter(|f| f.priority != DownloadPriority::Ignored).map(|f| f.size).sum();
        assert_eq!(after.wanted_size, wanted);
        assert!(after.wanted_size < t.total_size);
    }

    #[test]
    fn global_limit_caps_rates() {
        let backend = MockBackend::manual(1, DEFAULT_COUNT);
        backend.execute(Command::SetGlobalDownloadLimit(10 * KIB)).unwrap();
        backend.advance(2);
        for t in all(&backend) {
            assert!(t.download_rate <= 10 * KIB, "{} 超過全域限速", t.name);
        }
        let session = backend.poll(0).session;
        assert_eq!(session.download_limit, 10 * KIB);
    }

    #[test]
    fn session_rates_are_the_sum_of_torrents() {
        let backend = MockBackend::manual(2, 200);
        backend.advance(3);
        let delta = backend.poll(0);
        assert_eq!(delta.session.download_rate, delta.changed.iter().map(|t| t.download_rate).sum::<u64>());
        assert_eq!(delta.session.upload_rate, delta.changed.iter().map(|t| t.upload_rate).sum::<u64>());
    }

    #[test]
    fn handles_thousands_of_torrents() {
        let backend = MockBackend::manual(9, 5_000);
        assert_eq!(all(&backend).len(), 5_000);
        backend.advance(2);
        let hosts: HashSet<String> =
            all(&backend).iter().flat_map(|t| t.trackers.iter().map(|tr| tracker_host_of(&tr.url))).collect();
        assert!(hosts.len() <= TRACKERS.len());
    }
}
