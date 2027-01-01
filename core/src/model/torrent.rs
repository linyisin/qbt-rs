/*
 * qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * 純資料結構：GUI 每次 Tick 從後端拿到的快照。
 * 欄位取自 qBittorrent 的抽象介面與其附屬結構：
 *   src/base/bittorrent/torrent.h              （Torrent 的 getter）
 *   src/base/bittorrent/trackerentrystatus.h   （TrackerEntryStatus、TrackerEndpointState）
 *   src/base/bittorrent/torrentannouncestatus.h（TorrentAnnounceStatusFlag）
 *   src/base/bittorrent/peerinfo.h             （PeerInfo）
 *   src/base/bittorrent/downloadpriority.h     （DownloadPriority）
 *
 * 原始檔版權聲明：
 *   Bittorrent Client using Qt and libtorrent.
 *   Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
 *   Copyright (C) 2018  Thomas Piccirello <thomas@piccirello.com>
 *   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
 *   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
 *
 * Rust 改寫：qbt-rs 作者，2026。
 */

use std::collections::BTreeSet;

use super::share_limits::ShareLimits;
use super::torrent_state::TorrentState;

/// torrent 的識別碼（info hash 的十六進位字串）。
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TorrentId(pub String);

impl TorrentId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for TorrentId {
    fn from(s: &str) -> Self {
        TorrentId(s.to_string())
    }
}

/// 分享率的上限：等於或超過就顯示成 ∞（同 `Torrent::MAX_RATIO`）。
pub const MAX_RATIO: f64 = 9999.0;

/// Tracker 端點狀態，對應 `TrackerEndpointState`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrackerState {
    #[default]
    NotContacted,
    Working,
    NotWorking,
    TrackerError,
    Unreachable,
}

impl TrackerState {
    /// 顯示文字。
    pub fn label(self) -> &'static str {
        match self {
            TrackerState::NotContacted => "尚未聯絡",
            TrackerState::Working => "運作中",
            TrackerState::NotWorking => "沒有運作",
            TrackerState::TrackerError => "Tracker 錯誤",
            TrackerState::Unreachable => "無法連線",
        }
    }
}

/// 單一宣告端點（一個 tracker 可能有多個本機端點／協定版本）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackerEndpoint {
    pub name: String,
    pub bt_version: u8,
    pub state: TrackerState,
    pub message: String,
}

/// HTTP 來源（web seed，BEP 19）目前在做什麼。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebSeedState {
    /// 沒有在下載（沒有缺的分塊，或其他來源正在下載）。
    Idle,
    Downloading,
    /// 上次失敗，等一下會自動重試。
    Error,
}

impl WebSeedState {
    pub fn label(self) -> &'static str {
        match self {
            WebSeedState::Idle => "閒置",
            WebSeedState::Downloading => "下載中",
            WebSeedState::Error => "錯誤",
        }
    }
}

/// 「HTTP 來源」分頁的一列（qBittorrent 的 URL seeds）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSeedEntry {
    pub url: String,
    pub state: WebSeedState,
    /// 這次執行從這個來源收到的 bytes。
    pub downloaded: u64,
    /// 錯誤時的說明（「發生什麼事＋怎麼處理」）。
    pub message: String,
}

/// 一個 tracker 的狀態，對應 `TrackerEntryStatus`。
/// 數量欄位在 qBittorrent 以 -1 表示未知，這裡用 `None`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackerEntry {
    pub url: String,
    pub tier: u32,
    pub updating: bool,
    pub state: TrackerState,
    pub message: String,
    pub num_peers: Option<u32>,
    pub num_seeds: Option<u32>,
    pub num_leeches: Option<u32>,
    pub num_downloaded: Option<u32>,
    /// 距離下次宣告的秒數。
    pub next_announce_secs: Option<u64>,
    /// 距離最短宣告間隔結束的秒數。
    pub min_announce_secs: Option<u64>,
    pub endpoints: Vec<TrackerEndpoint>,
}

impl TrackerEntry {
    /// 是否有「運作中但帶警告訊息」的端點。
    pub fn has_warning_message(&self) -> bool {
        self.endpoints
            .iter()
            .any(|e| !e.message.is_empty() && e.state == TrackerState::Working)
    }
}

/// 整個 torrent 的宣告狀態旗標，對應 `TorrentAnnounceStatus`（Q_FLAGS）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct AnnounceStatus(u8);

impl AnnounceStatus {
    /// 沒有任何問題（`HasNoProblem = 0`）。
    pub const NO_PROBLEM: AnnounceStatus = AnnounceStatus(0);
    pub const HAS_WARNING: AnnounceStatus = AnnounceStatus(1);
    pub const HAS_TRACKER_ERROR: AnnounceStatus = AnnounceStatus(2);
    pub const HAS_OTHER_ERROR: AnnounceStatus = AnnounceStatus(4);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// 對應 `QFlags::testFlag`。
    pub fn contains(self, flag: AnnounceStatus) -> bool {
        flag.0 != 0 && (self.0 & flag.0) == flag.0
    }

    /// 對應 `QFlags::testAnyFlags`。
    pub fn intersects(self, other: AnnounceStatus) -> bool {
        (self.0 & other.0) != 0
    }

    pub fn insert(&mut self, flag: AnnounceStatus) {
        self.0 |= flag.0;
    }

    /// 對應 `TorrentImpl::announceStatus()`：由各 tracker 的狀態彙總。
    pub fn from_trackers(trackers: &[TrackerEntry]) -> AnnounceStatus {
        let mut status = AnnounceStatus::NO_PROBLEM;
        for tracker in trackers {
            match tracker.state {
                TrackerState::Working => {
                    if tracker.has_warning_message() {
                        status.insert(AnnounceStatus::HAS_WARNING);
                    }
                }
                TrackerState::NotWorking | TrackerState::Unreachable => {
                    status.insert(AnnounceStatus::HAS_OTHER_ERROR);
                }
                TrackerState::TrackerError => {
                    status.insert(AnnounceStatus::HAS_TRACKER_ERROR);
                }
                TrackerState::NotContacted => {}
            }
        }
        status
    }
}

impl std::ops::BitOr for AnnounceStatus {
    type Output = AnnounceStatus;
    fn bitor(self, rhs: AnnounceStatus) -> AnnounceStatus {
        AnnounceStatus(self.0 | rhs.0)
    }
}

/// 列表上一列 torrent 的全部資料。時間戳記是 Unix 秒（UTC），`None` 代表沒有資料。
#[derive(Clone, Debug, PartialEq)]
pub struct TorrentSnapshot {
    pub id: TorrentId,
    pub name: String,
    pub state: TorrentState,
    /// 使用者已停止（獨立於 `state`，錯誤狀態的 torrent 也可能是已停止）。
    pub stopped: bool,
    pub error_message: String,
    pub has_metadata: bool,
    pub is_private: bool,
    /// 佇列位置（從 0 起算）；沒有排入佇列為 `None`（顯示 `*`）。
    pub queue_position: Option<u32>,

    /// 要下載的大小（不含「不下載」的檔案）。
    pub wanted_size: u64,
    /// 總大小（含不下載的檔案）。
    pub total_size: u64,
    /// 已完成的大小。
    pub completed_size: u64,
    /// 尚未下載的大小。
    pub remaining_size: u64,
    /// 進度 0.0–1.0。
    pub progress: f64,

    pub seeds_connected: u32,
    pub seeds_total: Option<u32>,
    pub leechers_connected: u32,
    pub leechers_total: Option<u32>,

    /// 下載 payload 速率（bytes/s）；已停止時為 0。
    pub download_rate: u64,
    /// 上傳 payload 速率（bytes/s）；已停止時為 0。
    pub upload_rate: u64,
    /// 預估剩餘秒數；大於等於 [`crate::format::MAX_ETA_SECS`] 代表無限。
    pub eta_secs: u64,
    /// 分享率；大於等於 [`MAX_RATIO`] 顯示成 ∞。
    pub ratio: f64,
    /// 分享率上限；`None` 代表不限制。
    pub ratio_limit: Option<f64>,
    /// 人氣＝分享率 ÷ 活動月數。
    pub popularity: f64,
    /// 可得性（分散副本數）；`None` 代表無資料。
    pub availability: Option<f64>,

    pub category: String,
    pub tags: BTreeSet<String>,

    pub added_on: Option<i64>,
    pub completed_on: Option<i64>,
    pub created_on: Option<i64>,
    pub last_seen_complete: Option<i64>,

    pub current_tracker: String,
    pub trackers: Vec<TrackerEntry>,

    /// 下載限速（bytes/s）；0 代表不限。
    pub download_limit: u64,
    /// 上傳限速（bytes/s）；0 代表不限。
    pub upload_limit: u64,
    /// 依順序下載（qBittorrent「依順序下載」）。
    pub sequential: bool,
    /// 先下載首尾 piece（qBittorrent「先下載第一和最後一塊」）。
    pub first_last_piece: bool,
    /// 超級做種（qBittorrent「超級做種模式」）。
    pub super_seeding: bool,
    /// 這個 torrent 自己的分享限制（「預設」的項目用全域設定；生效的分享率上限在 `ratio_limit`）。
    pub share_limits: ShareLimits,

    pub total_downloaded: u64,
    pub total_uploaded: u64,
    pub session_downloaded: u64,
    pub session_uploaded: u64,

    /// 已啟用（未停止）的累計秒數。
    pub active_time_secs: u64,
    /// 完成後做種的累計秒數。
    pub seeding_time_secs: u64,
    /// 距離上次有資料傳輸的秒數；`None` 代表從未有過。
    pub time_since_activity_secs: Option<u64>,
    /// 距離下次宣告的秒數。
    pub next_announce_secs: u64,

    pub save_path: String,
    pub download_path: String,
    /// 自動 torrent 管理：儲存路徑由分類決定。
    pub auto_managed: bool,
    /// 這個 torrent 關閉了 DHT／PeX／LSD（qBittorrent `isDHTDisabled` 等）。
    pub dht_disabled: bool,
    pub pex_disabled: bool,
    pub lsd_disabled: bool,

    pub info_hash_v1: Option<String>,
    pub info_hash_v2: Option<String>,
}

impl TorrentSnapshot {
    /// 建立一筆全部欄位都是「空／零／無資料」的快照，再由呼叫端填入實際值。
    pub fn new(id: TorrentId, name: impl Into<String>, state: TorrentState) -> Self {
        TorrentSnapshot {
            id,
            name: name.into(),
            state,
            stopped: false,
            error_message: String::new(),
            has_metadata: true,
            is_private: false,
            queue_position: None,
            wanted_size: 0,
            total_size: 0,
            completed_size: 0,
            remaining_size: 0,
            progress: 0.0,
            seeds_connected: 0,
            seeds_total: None,
            leechers_connected: 0,
            leechers_total: None,
            download_rate: 0,
            upload_rate: 0,
            eta_secs: crate::format::MAX_ETA_SECS,
            ratio: 0.0,
            ratio_limit: None,
            popularity: 0.0,
            availability: None,
            category: String::new(),
            tags: BTreeSet::new(),
            added_on: None,
            completed_on: None,
            created_on: None,
            last_seen_complete: None,
            current_tracker: String::new(),
            trackers: Vec::new(),
            download_limit: 0,
            upload_limit: 0,
            sequential: false,
            first_last_piece: false,
            super_seeding: false,
            share_limits: ShareLimits::default(),
            total_downloaded: 0,
            total_uploaded: 0,
            session_downloaded: 0,
            session_uploaded: 0,
            active_time_secs: 0,
            seeding_time_secs: 0,
            time_since_activity_secs: None,
            next_announce_secs: 0,
            save_path: String::new(),
            download_path: String::new(),
            auto_managed: false,
            dht_disabled: false,
            pex_disabled: false,
            lsd_disabled: false,
            info_hash_v1: None,
            info_hash_v2: None,
        }
    }

    /// 對應 `Torrent::isActive()`：有任何上傳或下載流量。
    pub fn is_active(&self) -> bool {
        self.upload_rate > 0 || self.download_rate > 0
    }

    /// 對應 `Torrent::isRunning()`。
    pub fn is_running(&self) -> bool {
        !self.stopped
    }

    /// 對應 `TorrentImpl::belongsToCategory()`：完全相同，或是它的子分類（`父/子`）。
    pub fn belongs_to_category(&self, category: &str) -> bool {
        if category.len() < self.category.len() {
            return self.category.as_bytes()[category.len()] == b'/'
                && self.category.starts_with(category);
        }
        self.category == category
    }

    /// 對應 `TorrentImpl::announceStatus()`。
    pub fn announce_status(&self) -> AnnounceStatus {
        AnnounceStatus::from_trackers(&self.trackers)
    }

    /// 還沒聯絡過，因為同一層（私人 torrent 是任何一層）已經有運作中的。
    pub fn is_spare_tracker(&self, tracker: &TrackerEntry) -> bool {
        tracker.state == TrackerState::NotContacted
            && !tracker.updating
            && self.trackers.iter().any(|t| {
                t.state == TrackerState::Working && (self.is_private || t.tier == tracker.tier)
            })
    }
}

/// 檔案下載優先度，對應 `DownloadPriority`（數值同 libtorrent）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DownloadPriority {
    Ignored,
    Normal,
    High,
    Maximum,
    /// 資料夾底下的檔案優先度不一致。
    Mixed,
}

impl DownloadPriority {
    pub fn label(self) -> &'static str {
        match self {
            DownloadPriority::Ignored => "不下載",
            DownloadPriority::Normal => "一般",
            DownloadPriority::High => "高",
            DownloadPriority::Maximum => "最高",
            DownloadPriority::Mixed => "混合",
        }
    }

    /// 使用者可以手動選的優先度（「混合」只是資料夾的顯示結果，不能選）。
    pub const SELECTABLE: [DownloadPriority; 4] = [
        DownloadPriority::Ignored,
        DownloadPriority::Normal,
        DownloadPriority::High,
        DownloadPriority::Maximum,
    ];
}

/// 下拉選單顯示用。
impl std::fmt::Display for DownloadPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 「內容」分頁的一個檔案，欄位對應 `TorrentContentModelItem::TreeItemColumns`。
#[derive(Clone, Debug, PartialEq)]
pub struct FileEntry {
    pub index: usize,
    /// torrent 內的相對路徑，以 `/` 分隔。
    pub path: String,
    pub size: u64,
    pub progress: f64,
    pub priority: DownloadPriority,
    pub remaining: u64,
    pub availability: Option<f64>,
}

/// 「使用者」分頁的一個 peer，欄位對應 `PeerListWidget::PeerListColumns`。
#[derive(Clone, Debug, PartialEq)]
pub struct PeerInfo {
    /// 兩碼國家代碼；未知為空字串。
    pub country: String,
    pub ip: String,
    pub port: u16,
    /// 連線類型（BT、μTP、Web 等）。
    pub connection: String,
    pub flags: String,
    pub flags_description: String,
    pub client: String,
    pub peer_id_client: String,
    /// 對方的進度；後端無此資料為 `None`（librqbit 目前沒有）。
    pub progress: Option<f64>,
    pub download_rate: u64,
    pub upload_rate: u64,
    pub total_downloaded: u64,
    pub total_uploaded: u64,
    /// 相關性：對方有而我沒有的分塊比例。
    pub relevance: Option<f64>,
}

impl PeerInfo {
    /// 「IP:連接埠」，IPv6 加中括號（qBittorrent「複製 IP:連接埠」的格式）；也當作選取的鍵。
    pub fn address(&self) -> String {
        if self.ip.contains(':') {
            format!("[{}]:{}", self.ip, self.port)
        } else {
            format!("{}:{}", self.ip, self.port)
        }
    }
}

/// 「一般」分頁用到、但列表快照沒有的資料。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TorrentDetails {
    pub comment: String,
    pub created_by: String,
    pub piece_count: u32,
    pub piece_length: u64,
    pub pieces_have: u32,
    pub wasted: u64,
    pub connections: u32,
    pub connections_limit: Option<u32>,
    pub reannounce_in_secs: u64,
    /// 各分塊是否已完成（進度條用）；資料量大時後端可以降採樣。
    pub pieces: Vec<bool>,
}

/// 連線狀態（狀態列圖示）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionStatus {
    /// 可接受外來連線。
    Connected,
    /// 沒有直接的外來連線，可能被防火牆擋住。
    #[default]
    Firewalled,
    /// 監聽失敗。
    Disconnected,
}

impl ConnectionStatus {
    pub fn label(self) -> &'static str {
        match self {
            ConnectionStatus::Connected => "線上",
            ConnectionStatus::Firewalled => "沒有直接的連線，可能是網路設定有問題",
            ConnectionStatus::Disconnected => "離線，監聽外來連線的埠失敗",
        }
    }
}

/// 整個 session 的統計（狀態列與速度圖用）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionStats {
    pub download_rate: u64,
    pub upload_rate: u64,
    pub session_downloaded: u64,
    pub session_uploaded: u64,
    /// 全域下載限速（bytes/s）；0 代表不限。
    pub download_limit: u64,
    /// 全域上傳限速（bytes/s）；0 代表不限。
    pub upload_limit: u64,
    pub alt_speed_enabled: bool,
    pub dht_nodes: Option<u32>,
    pub connection_status: ConnectionStatus,
    pub free_space: Option<u64>,
    pub external_ip: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracker(state: TrackerState) -> TrackerEntry {
        TrackerEntry {
            url: "udp://t.example.org:6969/announce".into(),
            state,
            ..Default::default()
        }
    }

    #[test]
    fn announce_status_flags() {
        assert!(AnnounceStatus::from_trackers(&[]).is_empty());
        assert!(AnnounceStatus::from_trackers(&[tracker(TrackerState::Working)]).is_empty());
        assert!(AnnounceStatus::from_trackers(&[tracker(TrackerState::NotContacted)]).is_empty());

        let s = AnnounceStatus::from_trackers(&[
            tracker(TrackerState::NotWorking),
            tracker(TrackerState::TrackerError),
        ]);
        assert!(s.contains(AnnounceStatus::HAS_OTHER_ERROR));
        assert!(s.contains(AnnounceStatus::HAS_TRACKER_ERROR));
        assert!(!s.contains(AnnounceStatus::HAS_WARNING));
        assert!(s.intersects(AnnounceStatus::HAS_WARNING | AnnounceStatus::HAS_OTHER_ERROR));

        let unreachable = AnnounceStatus::from_trackers(&[tracker(TrackerState::Unreachable)]);
        assert!(unreachable.contains(AnnounceStatus::HAS_OTHER_ERROR));
    }

    #[test]
    fn spare_trackers() {
        use TrackerState::*;
        let mut t = TorrentSnapshot::new(TorrentId("a".into()), "a", TorrentState::Uploading);
        let entry = |tier, state| TrackerEntry {
            tier,
            ..tracker(state)
        };
        t.trackers = vec![
            entry(0, Working),
            entry(0, NotContacted),
            entry(0, NotWorking),
            entry(1, NotContacted),
        ];
        let spare = |t: &TorrentSnapshot| {
            t.trackers
                .iter()
                .map(|e| t.is_spare_tracker(e))
                .collect::<Vec<_>>()
        };
        assert_eq!(spare(&t), [false, true, false, false]);
        t.is_private = true;
        assert_eq!(
            spare(&t),
            [false, true, false, true],
            "私人 torrent 一次只用一個"
        );
        t.trackers[1].updating = true;
        assert!(!spare(&t)[1]);
    }

    #[test]
    fn working_tracker_with_message_is_a_warning() {
        let mut t = tracker(TrackerState::Working);
        t.endpoints.push(TrackerEndpoint {
            name: "0.0.0.0:6881".into(),
            bt_version: 1,
            state: TrackerState::Working,
            message: "torrent 尚未註冊".into(),
        });
        assert!(t.has_warning_message());
        assert!(AnnounceStatus::from_trackers(&[t]).contains(AnnounceStatus::HAS_WARNING));
    }

    #[test]
    fn no_problem_flag_is_never_contained() {
        // HasNoProblem 是 0，testFlag(0) 只有在本身也是 0 時才成立；這裡統一回傳 false，
        // 要判斷「沒有問題」請用 is_empty()。
        assert!(!AnnounceStatus::HAS_WARNING.contains(AnnounceStatus::NO_PROBLEM));
    }
}
