// qbt-rs — 真正的 BT 引擎：librqbit（rqbit fork）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 這個檔案把 librqbit 9.1 的 API 接到 `TorrentBackend`。librqbit 是 tokio async，GUI 是同步的
// Elm 架構，所以：
//   - 讀取類（poll／details／peers／files）直接讀 librqbit 的狀態（都是很短的鎖），不等待。
//   - 指令類丟到 tokio 執行，馬上返回；錯誤收集起來，下一次 poll 透過 `Delta::errors` 回報。
//   - 和 iced 共用同一個 tokio runtime（iced 在 runtime 裡呼叫 `boot`，取得目前的 Handle）。
//
// librqbit 沒有、App 層補上的資料（分類、標籤、時間戳、重新命名、累計時間、替代速率）存在
// `store::MetadataStore`（SQLite）。librqbit 自己的續傳狀態存在資料夾裡的 session/（JSON）。
//
// 佇列（含強制開始）在 App 層實作（`queue.rs`）：librqbit 只負責暫停與執行，誰該執行由這裡決定。
// 分享限制也是（`model::share_limits`）：每次輪詢檢查，達到後停止、移除或開啟超級做種。
//
// 目前做不到、在 `Capabilities` 標成不支援的功能（里程碑 5 會在 fork 裡補）：
//   個別 torrent 限速、強制重新宣告。
//
// 檔案優先度：「不下載」用 librqbit 的 only_files；一般／高／最高用 fork 新增的
// `update_file_priorities`（決定先下載哪些檔案）。librqbit 不保存優先度，所以存在資料庫，
// 每次啟動後設定一次。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use librqbit::api::{Api, TorrentIdOrHash};
use librqbit::dht::{DhtPersistenceConfig, Id20};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode, ListenerOptions, Session,
    SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};

use super::queue::{self, QueueEntry, QueueMove, QueueSettings};
use super::rate::Rates;
use super::store::{MetadataStore, TimesRow, TorrentMeta};
use super::{
    AddRequest, AddSource, AutoTrackers, BackendError, Capabilities, Command, ConnectionLimits, ConnectionSettings,
    Delta, DoneFuture, DownloadSettings, EncryptionMode, IpFilterSettings, MergeTrackers, PeerProtocol, PreviewFile,
    PreviewFuture, ProxyKind, ProxySettings, Revision, ScheduleDays, SpeedSchedule, SpeedSettings, Statistics,
    TorrentBackend, TorrentFileDelete, TorrentPreview, UploadSlots,
};
use crate::format::MAX_ETA_SECS;
use crate::model::share_limits::{self, Limit, ShareLimitAction, ShareLimits, ShareLimitsMode, ShareStatus};
use crate::model::{
    derive_state, ConnectionStatus, DownloadPriority, FileEntry, PeerInfo, SessionStats, StateInputs, TorrentDetails,
    TorrentId, TorrentSnapshot, TrackerEntry, TrackerState, WebSeedEntry, WebSeedState, MAX_RATIO,
};

/// librqbit 的 `ManagedTorrentHandle`（沒有對外匯出，型別本身就是這個）。
type Handle = Arc<librqbit::ManagedTorrent>;

/// 「一般」分頁的分塊圖最多送幾格給 GUI（再多畫面也分不出來）。
const MAX_PIECE_CELLS: usize = 4096;
/// 累計時間多久寫回資料庫一次。
const TIMES_FLUSH_EVERY: Duration = Duration::from_secs(30);
/// 兩次輪詢間隔超過這麼久就不算進啟用時間（例如電腦休眠）。
const MAX_TICK: Duration = Duration::from_secs(5);
/// qBittorrent 的替代速率預設值：上下傳各 10 KiB/s。
const DEFAULT_ALT_LIMIT: u64 = 10 * 1024;

/// 啟動設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// 預設下載資料夾。
    pub download_dir: PathBuf,
    /// qbt-rs 自己的資料（SQLite、librqbit 的續傳狀態、DHT 狀態）。
    pub data_dir: PathBuf,
    /// 監聽埠；`None` 時用上次的設定，第一次執行時隨機挑一個並記住。
    pub listen_port: Option<u16>,
    /// UPnP 自動轉送連接埠（qBittorrent 預設開啟）。
    pub upnp: bool,
    pub dht: bool,
    /// 區域網路的 peer 探索（LSD，BEP 14）。
    pub lsd: bool,
}

impl EngineConfig {
    /// 依作業系統的慣例決定預設資料夾。
    pub fn platform_default() -> EngineConfig {
        EngineConfig {
            download_dir: default_download_dir(),
            data_dir: default_data_dir(),
            listen_port: None,
            upnp: true,
            dht: true,
            lsd: true,
        }
    }
}

/// 使用者的「下載」資料夾：Linux 先看 XDG user-dirs（中文系統會是「下載」），其他平台用 ~/Downloads。
fn default_download_dir() -> PathBuf {
    let home = home_dir();
    if cfg!(all(unix, not(target_os = "macos"))) {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs")) {
            if let Some(dir) = parse_xdg_download_dir(&text, &home) {
                return dir;
            }
        }
    }
    home.join("Downloads")
}

/// 解析 `user-dirs.dirs` 的 `XDG_DOWNLOAD_DIR="$HOME/下載"`。
pub fn parse_xdg_download_dir(text: &str, home: &std::path::Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("XDG_DOWNLOAD_DIR="))?;
    let value = line.trim_start_matches("XDG_DOWNLOAD_DIR=").trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    (path.is_absolute() && path != home).then_some(path)
}

/// qbt-rs 的資料資料夾：Linux `$XDG_DATA_HOME/qbt-rs`、Windows `%APPDATA%\qbt-rs`、macOS `~/Library/Application Support/qbt-rs`。
fn default_data_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("qbt-rs");
        }
    }
    if cfg!(target_os = "macos") {
        return home_dir().join("Library").join("Application Support").join("qbt-rs");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
        .join("qbt-rs")
}

fn home_dir() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// 不另外引入亂數套件：用標準庫雜湊的隨機種子挑一個監聽埠（qBittorrent 也是第一次執行時隨機挑）。
fn random_port() -> u16 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    10_000 + (hasher.finish() % 50_000) as u16
}

/// 介面上的優先度 → libtorrent／qBittorrent 的數值（0 不下載、1 一般、6 高、7 最高）。
pub fn priority_level(priority: DownloadPriority) -> Option<u8> {
    match priority {
        DownloadPriority::Ignored => Some(0),
        DownloadPriority::Normal => Some(1),
        DownloadPriority::High => Some(6),
        DownloadPriority::Maximum => Some(7),
        DownloadPriority::Mixed => None,
    }
}

/// 數值 → 介面上的優先度（2–5 在 libtorrent 也存在，qBittorrent 顯示成「一般」）。
pub fn priority_from_level(level: u8) -> DownloadPriority {
    match level {
        0 => DownloadPriority::Ignored,
        6 => DownloadPriority::High,
        7.. => DownloadPriority::Maximum,
        _ => DownloadPriority::Normal,
    }
}

/// 新增來源 → librqbit 的 `AddTorrent`（連結格式不對或讀不到檔案時回報）。`limit` 是 .torrent 檔
/// 大小上限（位元組，qBittorrent「進階 → .torrent 檔大小上限」）：本機檔案與讀進來的內容在這裡檢查，
/// 網址下載的由 fork 在下載時檢查（`AddTorrentOptions::torrent_file_size_limit`）。
fn add_torrent_source(source: &AddSource, limit: u64) -> Result<AddTorrent<'static>, BackendError> {
    match source {
        AddSource::Url(url) => {
            let url = url.trim();
            let lower = url.to_lowercase();
            let valid = lower.starts_with("magnet:") || lower.starts_with("http://") || lower.starts_with("https://");
            if !valid {
                return Err(BackendError::new("這不是有效的磁力連結或網址", "請確認連結以 magnet: 或 http(s):// 開頭"));
            }
            Ok(AddTorrent::from_url(url.to_string()))
        }
        AddSource::File(path) => {
            let path = path.trim();
            if let Some(len) = std::fs::metadata(path).ok().map(|m| m.len()).filter(|&len| len > limit) {
                return Err(torrent_too_large(Some(len), limit));
            }
            AddTorrent::from_local_filename(path).map_err(|e| {
                BackendError::new(format!("讀不到檔案「{path}」"), "請確認路徑正確，而且是 .torrent 檔")
                    .with_detail(format!("{e:#}"))
            })
        }
        AddSource::Bytes { data, .. } if data.len() as u64 > limit => {
            Err(torrent_too_large(Some(data.len() as u64), limit))
        }
        AddSource::Bytes { data, .. } => Ok(AddTorrent::from_bytes(data.clone())),
    }
}

/// .torrent 檔超過大小上限（qBittorrent `DownloadHandlerImpl`：「檔案大小超過下載上限」）。
fn torrent_too_large(len: Option<u64>, limit: u64) -> BackendError {
    let mib = |b: u64| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0));
    let what = match len {
        Some(len) => format!(".torrent 檔太大（{}），超過上限 {}", mib(len), mib(limit)),
        None => format!(".torrent 檔超過大小上限 {}", mib(limit)),
    };
    BackendError::new(what, "確定檔案沒問題的話，請到「設定 → 進階」調高「.torrent 檔大小上限」")
}

/// 引擎的錯誤是 fork 在下載 .torrent 時發現超過大小上限。
fn is_torrent_too_large(detail: &str) -> bool {
    detail.contains("over the size limit")
}

/// 能當檔名的名稱（qBittorrent `Utils::Fs::toValidFileName`，pad 是「_」）：連續的保留字元換成一個
/// 「_」；空字串、「.」、「..」換成「_」。Windows 另外去掉結尾的點與空白。
fn valid_file_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return "_".into();
    }
    let reserved = |c: char| {
        (c as u32) < 32
            || c as u32 == 127
            || c == '/'
            || (cfg!(windows) && matches!(c, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            || (cfg!(target_os = "macos") && c == ':')
    };
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if reserved(c) {
            if !out.ends_with('_') {
                out.push('_');
            }
        } else {
            out.push(c);
        }
    }
    if cfg!(windows) {
        out = out.trim_end_matches(['.', ' ']).to_string();
    }
    if out.is_empty() {
        "_".into()
    } else {
        out
    }
}

/// 「名稱.torrent」；已經有了就是「名稱 (1).torrent」「名稱 (2).torrent」…（同 qBittorrent）。
fn unique_torrent_path(folder: &std::path::Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.torrent"));
    let mut counter = 0;
    while path.exists() {
        counter += 1;
        path = folder.join(format!("{name} ({counter}).torrent"));
    }
    path
}

/// 新增 torrent 失敗時，BitTorrent v2（BEP 52）特有的原因。
/// - 只有 btmh（v2）雜湊值的磁力連結：librqbit 需要 v1 雜湊值才能找 peer；
/// - 純 v2 torrent 缺少 piece layers（或不正確）：沒辦法驗證下載的資料。fork 不會向 peer 要
///   這些雜湊值（BEP 52 的 hash request），所以純 v2 的磁力連結也會走到這裡。
fn v2_add_error(detail: &str) -> Option<BackendError> {
    if detail.contains("didn't contain a BTv1 infohash") {
        Some(BackendError::new(
            "這個磁力連結只有 BitTorrent v2 的雜湊值，目前還不支援",
            "請改用 .torrent 檔，或含有 v1 雜湊值（btih）的磁力連結",
        ))
    } else if detail.contains(librqbit::V2_PIECE_LAYERS_MISSING) {
        Some(BackendError::new(
            "這個 BitTorrent v2 torrent 缺少分塊雜湊值（piece layers），沒辦法驗證下載的資料",
            "請改用完整的 .torrent 檔；純 v2 的磁力連結目前還不支援",
        ))
    } else {
        None
    }
    .map(|e| e.with_detail(detail.to_string()))
}

/// 預覽最多等多久（磁力連結要先從 DHT／tracker 找到 peer 才拿得到 metadata）。
const PREVIEW_TIMEOUT: Duration = Duration::from_secs(90);

/// librqbit 刪除 torrent 時會先把狀態取出（`take()`），這一瞬間讀狀態會得到「broken None state」。
/// torrent 下一次輪詢就不見了，不是真的錯誤：不記錄、也不在列表上顯示成錯誤。
pub fn is_transient_engine_error(raw: &str) -> bool {
    raw.contains("broken \"None\" state")
}

/// 引擎的錯誤字串轉成「發生什麼事＋怎麼處理」（CLAUDE.md §8）；原始字串只寫進記錄。
pub fn friendly_engine_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("no space") || lower.contains("disk full") {
        "磁碟空間不足，請清出空間後按「開始」".into()
    } else if lower.contains("permission denied") || lower.contains("access is denied") {
        "沒有寫入下載資料夾的權限，請檢查資料夾權限後按「開始」".into()
    } else if lower.contains("no such file") || lower.contains("not found") || lower.contains("cannot find") {
        "找不到下載的檔案，可能被移動或刪除了，請確認儲存路徑".into()
    } else {
        "下載時發生錯誤，請按「開始」重試；如果一再發生，請查看終端機的記錄".into()
    }
}

/// fork 回報的 web seed 錯誤（英文）轉成「發生什麼事＋怎麼處理」（CLAUDE.md §8）。
/// fork 在失敗後 30 秒（或伺服器 Retry-After 指定的時間）自動重試。
pub fn friendly_web_seed_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let status = lower.strip_prefix("http ").and_then(|rest| rest.get(..3)).and_then(|code| code.parse::<u16>().ok());
    match status {
        Some(404) | Some(410) => {
            return "伺服器上找不到這個檔案（HTTP 404），稍後會重試；如果一直這樣，這個來源可能已經失效".into()
        }
        Some(401) | Some(403) => {
            return format!(
                "伺服器拒絕下載（HTTP {}），稍後會重試；這個來源可能需要登入或已經不開放",
                status.unwrap_or(403)
            )
        }
        Some(code) if code >= 500 => return format!("伺服器暫時無法使用（HTTP {code}），稍後會自動重試"),
        Some(code) => return format!("伺服器回應錯誤（HTTP {code}），稍後會自動重試"),
        None => {}
    }
    if lower.contains("range requests") {
        "這個伺服器不支援分段下載，沒辦法當成 HTTP 來源；請改用其他來源".into()
    } else if lower.contains("bogus") || lower.contains("checksum") || lower.contains("hash") {
        "從這個來源下載的資料和 torrent 不符，稍後會重試；伺服器上的檔案可能不是同一個版本".into()
    } else if lower.contains("in time") || lower.contains("stopped sending") {
        "伺服器沒有回應，稍後會自動重試".into()
    } else if lower.contains("request failed") || lower.contains("download failed") {
        "連不上這個伺服器，稍後會自動重試；請確認網路連線".into()
    } else if lower.contains("url") {
        "有檔案的名稱沒辦法轉成網址，這個來源無法使用".into()
    } else {
        "從這個來源下載時發生錯誤，稍後會自動重試".into()
    }
}

/// qBittorrent 的分享率（`TorrentImpl::realRatio`）：下載量不到已完成量的 1% 時改用已完成量當分母
/// （例如直接做種現成的檔案），兩者都是 0 時為 0，只有上傳時是「無限」。
pub fn real_ratio(uploaded: u64, downloaded: u64, completed: u64) -> f64 {
    let download = if (downloaded as f64) < completed as f64 * 0.01 { completed } else { downloaded };
    if download == 0 {
        return if uploaded == 0 { 0.0 } else { MAX_RATIO };
    }
    (uploaded as f64 / download as f64).min(MAX_RATIO)
}

/// 把分塊壓縮成最多 `max` 格：每格只有「全部都有」才算有。
pub fn downsample_pieces(have: &[bool], max: usize) -> Vec<bool> {
    if have.len() <= max || max == 0 {
        return have.to_vec();
    }
    (0..max)
        .map(|i| {
            let start = i * have.len() / max;
            let end = ((i + 1) * have.len() / max).max(start + 1);
            have[start..end].iter().all(|b| *b)
        })
        .collect()
}

fn hash_of(id: &TorrentId) -> Result<Id20, BackendError> {
    id.as_str().parse::<Id20>().map_err(|_| {
        BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單")
            .with_detail(format!("bad id {}", id.as_str()))
    })
}

fn not_ready() -> BackendError {
    BackendError::new("BT 引擎還在啟動中", "請稍等幾秒再試一次")
}

fn limit_to_nonzero(bytes_per_sec: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(bytes_per_sec.min(u32::MAX as u64) as u32)
}

// ───────────────────────────── 狀態 ─────────────────────────────

/// torrent 不會改變的資訊（取得 metadata 後算一次就快取起來）。
#[derive(Clone, Debug, Default)]
struct StaticInfo {
    total_size: u64,
    piece_count: u32,
    piece_length: u64,
    is_private: bool,
    comment: String,
    created_by: String,
    created_on: Option<i64>,
    /// BEP 52：純 v2 torrent 沒有 v1 雜湊值（網路上用截短的 v2 雜湊值），hybrid 兩種都有。
    v2_only: bool,
    info_hash_v2: Option<String>,
}

/// 一個 torrent 這次執行期間的資料（不存檔）；torrent 移除時整筆丟掉。
#[derive(Default)]
struct Runtime {
    /// librqbit 的編號。變了表示同一個 torrent 移除後又加回來，其他欄位要重來。
    engine_id: Option<usize>,
    info: Option<StaticInfo>,
    /// 已經把資料庫裡的 HTTP 來源、tracker 清單、停用的 DHT／PeX／LSD 設定給引擎（librqbit 不保存）。
    lists_applied: bool,
    /// 已經把資料庫裡的檔案優先度設定給引擎（同上；要等有 metadata）。
    priorities_applied: bool,
    /// 停止條件是「檔案檢查完成時」，還在等第一次檢查完。
    stop_after_check: bool,
    /// 上次檢查之後下載過（qBittorrent `TorrentImpl::m_unchecked`：檢查中時清掉、下載中時設定）；
    /// 「完成時重新檢查」只檢查這些。
    unchecked: bool,
    /// 已經寫進記錄的引擎錯誤（同一個錯誤只寫一次）。
    logged_error: Option<String>,
    /// 平滑速率（見 `rate.rs`：librqbit 自己的只平均 0.5 秒）。
    rates: Rates,
    /// librqbit 每次開始（暫停後恢復也算）計數都從 0 開始；記下上次看到的 (下載, 上傳)，差額累加到
    /// `TorrentMeta::total_*`（跨重新啟動）與 `session_transfer`（這次執行）。
    transfer_seen: (u64, u64),
    session_transfer: (u64, u64),
}

/// 速率限制：一般與替代兩組，0 表示不限制。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Limits {
    download: u64,
    upload: u64,
    alt_download: u64,
    alt_upload: u64,
    alt_enabled: bool,
}

impl Limits {
    fn active(&self) -> (u64, u64) {
        if self.alt_enabled {
            (self.alt_download, self.alt_upload)
        } else {
            (self.download, self.upload)
        }
    }
}

struct State {
    store: Option<MetadataStore>,
    meta: HashMap<String, TorrentMeta>,
    categories: Vec<String>,
    tags: Vec<String>,
    runtime: HashMap<String, Runtime>,
    snapshots: HashMap<String, (TorrentSnapshot, Revision)>,
    removed: Vec<(Revision, TorrentId)>,
    revision: Revision,
    labels_revision: Revision,
    errors: Vec<BackendError>,
    /// 手動加入的重複 torrent，等使用者決定要不要合併 tracker。
    duplicates: Vec<crate::backend::DuplicateTorrent>,
    last_tick: Option<Instant>,
    last_flush: Instant,
    /// 每個 peer 上次的累計量，用來算速率：(torrent, 位址) → (下載, 上傳, 時間)。
    peer_counters: HashMap<(String, String), (u64, u64, Instant)>,
    limits: Limits,
    /// 引擎啟動完成前收到的新增要求。
    pending_adds: Vec<AddRequest>,
    queue: QueueSettings,
    /// 全域分享限制。
    share_limits: ShareLimits,
    /// 上傳名額（交給 fork 的 choker）。
    upload_slots: UploadSlots,
    /// 儲存的連線設定（下次啟動才生效；這次執行用的是啟動時讀到的值）。
    connection: ConnectionSettings,
    /// 連線數上限（馬上生效）。
    connection_limits: ConnectionLimits,
    /// 自動加到新下載的 tracker，以及上次從網址下載到的清單。
    auto_trackers: AutoTrackers,
    trackers_from_url: Vec<String>,
    /// 替代速率的排程、上次看到的時段狀態（`None`：剛開啟，下一次輪詢照目前的時段設定）、
    /// 全域速率限制的套用範圍。
    scheduler: bool,
    schedule: SpeedSchedule,
    scheduled_alt: Option<bool>,
    limit_utp: bool,
    limit_lan: bool,
    /// IP 過濾的設定與上次套用的結果。
    ip_filter: IpFilterSettings,
    ip_filter_status: Option<String>,
    /// 每個分類自己的分享限制。
    category_limits: HashMap<String, ShareLimits>,
    /// 排程送出、還沒完成的開始／停止（避免重複送出）。
    pending_ops: HashSet<String>,
    /// 整個 session 的平滑速率。
    session_rates: Rates,
    /// 儲存的連線協定（下次啟動才生效；這次執行用的是啟動時讀到的值）。
    peer_protocol: PeerProtocol,
    /// 儲存的加密模式（同上，下次啟動才生效）。
    encryption: EncryptionMode,
    /// 下載設定（路徑、加入時的行為、排除的檔名、外部程式）。
    downloads: DownloadSettings,
    /// 之前幾次執行的上傳、下載量（歷來的總量＝這個加上這次 session 的計數）。
    previously_uploaded: u64,
    previously_downloaded: u64,
    /// 剛加入、還要執行「加入時」外部程式的 torrent（等下一次輪詢有完整的資料再執行）。
    run_on_added: Vec<String>,
}

impl State {
    fn bump(&mut self) -> Revision {
        self.revision += 1;
        self.revision
    }

    fn info(&self, hash: &str) -> Option<&StaticInfo> {
        self.runtime.get(hash)?.info.as_ref()
    }

    fn bump_labels(&mut self) {
        self.labels_revision = self.bump();
    }

    fn push_error(&mut self, error: BackendError) {
        if let Some(detail) = &error.detail {
            eprintln!("引擎錯誤：{}（{detail}）", error.message());
        }
        // 執行紀錄：給使用者看的說明，加上原始的錯誤（qBittorrent 的警告訊息也附上原因）。
        let text = match &error.detail {
            Some(detail) => format!("{}（{detail}）", error.message()),
            None => error.message(),
        };
        crate::log::log_msg(text, crate::log::MsgType::Warning);
        self.errors.push(error);
    }

    /// 寫入資料庫；失敗時記下錯誤（資料仍保留在記憶體裡，本次執行期間不會遺失）。
    fn persist(&mut self, write: impl FnOnce(&mut MetadataStore) -> Result<(), BackendError>) {
        let result = match self.store.as_mut() {
            Some(store) => write(store),
            None => Ok(()),
        };
        if let Err(error) = result {
            self.push_error(error);
        }
    }

    fn save_meta(&mut self, hash: &str) {
        if let Some(meta) = self.meta.get(hash).cloned() {
            self.persist(|store| store.save(hash, &meta));
        }
    }

    fn reload_labels(&mut self) {
        let loaded = self.store.as_ref().map(|s| (s.categories(), s.tags()));
        if let Some((categories, tags)) = loaded {
            match (categories, tags) {
                (Ok(categories), Ok(tags)) => {
                    self.categories = categories;
                    self.tags = tags;
                }
                (Err(e), _) | (_, Err(e)) => self.push_error(e),
            }
        }
        self.bump_labels();
    }
}

struct Engine {
    session: Arc<Session>,
    api: Api,
}

struct Shared {
    runtime: tokio::runtime::Handle,
    /// 沒有外部 runtime 時（例如單元測試）自己建一個並保留。
    _own_runtime: Option<tokio::runtime::Runtime>,
    config: EngineConfig,
    engine: OnceLock<Engine>,
    state: Mutex<State>,
    /// 「自動從網址新增 tracker」的設定改變了（叫醒下載清單的工作）。
    tracker_list_changed: tokio::sync::Notify,
    /// 程式正在結束（`shutdown`）：引擎已經或正在停止，不再排程。
    shutting_down: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // 鎖只在很短的同步區段持有；萬一某段 panic，仍然沿用裡面的資料。
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn engine(&self) -> Result<&Engine, BackendError> {
        self.engine.get().ok_or_else(not_ready)
    }

    /// 把結果在背景回報的工作丟到 tokio。
    fn spawn<F>(self: &Arc<Self>, future: F)
    where
        F: std::future::Future<Output = Result<(), BackendError>> + Send + 'static,
    {
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(error) = future.await {
                shared.lock().push_error(error);
            }
        });
    }

    /// 新增 torrent。引擎還在啟動時先排隊，啟動完成後再加入（例如命令列帶進來的 torrent）。
    fn add(self: &Arc<Self>, request: AddRequest) -> Result<(), BackendError> {
        let Some(engine) = self.engine.get() else {
            self.lock().pending_adds.push(request);
            return Ok(());
        };
        let size_limit = self.lock().downloads.torrent_file_size_limit();
        let add = add_torrent_source(&request.source, size_limit)?;
        if request.only_files.as_ref().is_some_and(Vec::is_empty) {
            return Err(BackendError::new("沒有勾選任何檔案", "請至少勾選一個要下載的檔案"));
        }
        // 使用者選的「儲存到」是 qBittorrent 的 save path：多檔案的 torrent 仍要放在以 torrent 命名的
        // 子資料夾裡，所以用 fork 的 `save_path` 而不是 `output_folder`（後者會把檔案直接散在資料夾裡）。
        // 沒有填就用設定裡的預設儲存路徑。
        let (extra_trackers, downloads) = {
            let state = self.lock();
            // 同 qBittorrent：自動加到新下載的 tracker（fork 不會加到私人 torrent）。
            (state.auto_trackers.trackers(&state.trackers_from_url), state.downloads.clone())
        };
        let final_path = match request.save_path.trim() {
            "" => downloads.save_path.trim().to_string(),
            path => path.to_string(),
        };
        // 未完成的放在另一個路徑（qBittorrent `TempPathEnabled`）：完成後再搬到儲存路徑。
        let download_path = downloads.download_path.trim().to_string();
        let move_on_finish = (downloads.use_download_path && !download_path.is_empty() && download_path != final_path)
            .then(|| final_path.clone());
        let engine_path = if move_on_finish.is_some() { download_path } else { final_path };
        // 和 session 的資料夾相同時不傳，交給 librqbit 的預設行為。
        let save_path = (!engine_path.is_empty() && std::path::Path::new(&engine_path) != self.config.download_dir)
            .then_some(engine_path);
        // 排除的檔名（qBittorrent 只在沒有指定檔案時套用；磁力連結在拿到 metadata 後由 fork 套用）。
        let excluded_file_names = (downloads.excluded_enabled
            && (downloads.exclude_no_extension || !downloads.excluded_names.is_empty()))
        .then(|| librqbit::ExcludedFileNames {
            patterns: downloads
                .excluded_names
                .iter()
                .map(|w| format!(r"\A(?:{})\z", crate::rss::rule::wildcard_to_regex(w.trim())))
                .collect(),
            without_extension: downloads.exclude_no_extension,
        });
        // 停止條件（qBittorrent `TorrentImpl::setStopCondition`）：「收到 metadata 時」在這裡等於加入後
        // 不要開始（librqbit 新增磁力連結時會先拿到 metadata 才加入）；「檔案檢查完成時」在輪詢時處理。
        let stop_condition = if request.stopped {
            crate::backend::StopCondition::None
        } else {
            request.stop_condition.unwrap_or(downloads.stop_condition)
        };
        let stopped = request.stopped || stop_condition == crate::backend::StopCondition::MetadataReceived;
        let content_layout = match request.content_layout.unwrap_or(downloads.content_layout) {
            crate::backend::ContentLayout::Original => librqbit::ContentLayout::Original,
            crate::backend::ContentLayout::Subfolder => librqbit::ContentLayout::Subfolder,
            crate::backend::ContentLayout::NoSubfolder => librqbit::ContentLayout::NoSubfolder,
        };
        // 已經在清單裡時（qBittorrent `AddTorrentManager::handleDuplicateTorrent`）：照設定合併 tracker，
        // 手動加入而且設定要詢問時先不合併，問過使用者再說（`GUIAddTorrentManager`）。
        let ask_merge = request.merge_trackers == MergeTrackers::Ask
            && downloads.show_add_dialog
            && downloads.confirm_merge_trackers;
        let merge = match request.merge_trackers {
            MergeTrackers::Yes => true,
            MergeTrackers::Ask if ask_merge => false,
            MergeTrackers::Auto | MergeTrackers::Ask => downloads.merge_trackers,
        };
        let duplicate_request = request.clone();
        let options = AddTorrentOptions {
            paused: stopped,
            content_layout,
            merge_trackers_on_duplicate: merge,
            torrent_file_size_limit: Some(size_limit),
            save_path,
            trackers: (!extra_trackers.is_empty()).then_some(extra_trackers),
            excluded_file_names,
            only_files: request.only_files.clone(),
            // 同 qBittorrent：資料夾裡已經有的檔案先檢查，能用的部分就不必重新下載。
            overwrite: true,
            ..AddTorrentOptions::default()
        };
        let category = request.category.trim().to_string();
        let share_limits = request.share_limits;
        let tags: BTreeSet<String> =
            request.tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        // 加入後刪除 .torrent 檔（qBittorrent `TorrentFileGuard`；只刪副檔名是 .torrent 的檔案）。
        let delete_file = match &request.source {
            AddSource::File(path)
                if downloads.delete_torrent_file != TorrentFileDelete::Never && is_torrent_file(path) =>
            {
                Some(PathBuf::from(path))
            }
            _ => None,
        };

        let session = Arc::clone(&engine.session);
        let shared = Arc::clone(self);
        self.spawn(async move {
            let response = session.add_torrent(add, Some(options)).await.map_err(|e| {
                let detail = format!("{e:#}");
                if detail.contains("no known way to resolve peers") {
                    BackendError::new(
                        "找不到這個磁力連結的下載來源",
                        "連結裡沒有 tracker，而且 DHT 已關閉；請開啟 DHT（不要加 --no-dht），或改用含 tracker 的連結",
                    )
                    .with_detail(detail)
                } else if is_torrent_too_large(&detail) {
                    torrent_too_large(None, size_limit).with_detail(detail)
                } else if let Some(e) = v2_add_error(&detail) {
                    e
                } else {
                    BackendError::new("無法新增 torrent", "請確認連結或檔案正確、網路連線正常，再試一次").with_detail(detail)
                }
            })?;
            let (handle, already) = match response {
                AddTorrentResponse::Added(_, handle) => (handle, false),
                AddTorrentResponse::AlreadyManaged(_, handle) => (handle, true),
                AddTorrentResponse::ListOnly(_) => return Ok(()),
            };
            if already {
                let name = handle.name().unwrap_or_else(|| handle.info_hash().as_string());
                let private = handle.with_metadata(|m| m.info.info().private).unwrap_or(false);
                let mut state = shared.lock();
                if ask_merge {
                    state.duplicates.push(crate::backend::DuplicateTorrent {
                        name,
                        private,
                        merge_default: downloads.merge_trackers,
                        request: duplicate_request,
                    });
                    return Ok(());
                }
                // 同 qBittorrent 的執行紀錄：「偵測到重複加入的 torrent……結果：……」。
                let result = if !merge {
                    "合併 tracker 已停用"
                } else if private {
                    "私人 torrent 不能合併 tracker"
                } else {
                    "已合併新來源的 tracker"
                };
                crate::log::log_msg(
                    format!("偵測到重複加入的 torrent「{name}」，結果：{result}"),
                    crate::log::MsgType::Normal,
                );
                if merge && !private {
                    // 合併後的 tracker 清單記進資料庫（重新啟動時照這份設定）。
                    let hash = handle.info_hash().as_string();
                    let list: Vec<String> = handle.trackers().iter().map(std::string::ToString::to_string).collect();
                    if let Some(meta) = state.meta.get_mut(&hash) {
                        meta.trackers = Some(list);
                        state.save_meta(&hash);
                    }
                    return Ok(());
                }
                let how = if private {
                    "私人 torrent 只能用它自己的 tracker".to_string()
                } else {
                    "不需要再新增一次；要合併新來源的 tracker，請在「設定 → 下載」開啟「合併 tracker 到已存在的 torrent」".to_string()
                };
                return Err(BackendError::new(format!("「{name}」已經在清單裡了"), how));
            }
            if let Some(file) = delete_file {
                if let Err(e) = std::fs::remove_file(&file) {
                    eprintln!("無法刪除已加入的 .torrent 檔 {}：{e}", file.display());
                }
            }
            let hash = handle.info_hash().as_string();
            let mut state = shared.lock();
            state.meta.insert(
                hash.clone(),
                TorrentMeta {
                    category,
                    tags,
                    added_on: Some(now_unix()),
                    user_stopped: Some(stopped),
                    share_limits,
                    move_on_finish,
                    ..TorrentMeta::default()
                },
            );
            state.save_meta(&hash);
            state.reload_labels();
            crate::log::log_msg(format!("已新增 torrent「{}」", handle.name().unwrap_or_else(|| hash.clone())), crate::log::MsgType::Normal);
            let runtime = Runtime {
                engine_id: Some(handle.id()),
                stop_after_check: stop_condition == crate::backend::StopCondition::FilesChecked,
                ..Runtime::default()
            };
            state.runtime.insert(hash.clone(), runtime);
            if state.downloads.run_on_added_enabled {
                state.run_on_added.push(hash);
            }
            Ok(())
        });
        Ok(())
    }

    /// 「自動從網址新增 tracker」：開啟時下載清單，之後每 24 小時一次（qBittorrent
    /// `updateTrackersFromURL`）；設定改變時馬上重新下載。清單存在資料夾裡，下次啟動先用它。
    fn spawn_tracker_list_updater(self: &Arc<Self>) {
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            loop {
                let wake = shared.tracker_list_changed.notified();
                let (enabled, url) = {
                    let state = shared.lock();
                    (state.auto_trackers.from_url_enabled, state.auto_trackers.url.trim().to_string())
                };
                if enabled && !url.is_empty() {
                    match crate::rss::fetch::fetch_for(crate::net::Purpose::General, url).await {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            let list = parse_tracker_list(&text);
                            let _ = std::fs::write(shared.config.data_dir.join(TRACKERS_FROM_URL_FILE), &text);
                            eprintln!("已更新 tracker 清單（{} 個）", list.len());
                            crate::log::log_msg(
                                format!("已更新自動新增的 tracker 清單（{} 個）", list.len()),
                                crate::log::MsgType::Info,
                            );
                            shared.lock().trackers_from_url = list;
                        }
                        Err(e) => shared.lock().push_error(
                            BackendError::new(
                                "無法更新自動新增的 tracker 清單",
                                "請確認設定裡的網址正確、網路連線正常；24 小時後會再試一次",
                            )
                            .with_detail(e.detail),
                        ),
                    }
                }
                tokio::select! {
                    _ = wake => {}
                    _ = tokio::time::sleep(TRACKERS_FROM_URL_INTERVAL) => {}
                }
            }
        });
    }

    /// 讀 IP 過濾檔（在背景執行緒，檔案可能很大）加上手動封鎖的 IP，交給引擎（qBittorrent
    /// `SessionImpl::processBannedIPs`／`enableIPFilter`）。
    fn apply_ip_filter(self: &Arc<Self>) {
        let Some(engine) = self.engine.get() else { return };
        let session = Arc::clone(&engine.session);
        let settings = self.lock().ip_filter.clone();
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            let parsed = tokio::task::spawn_blocking(move || {
                let mut ranges = Vec::new();
                let mut status = None;
                if settings.enabled && !settings.path.trim().is_empty() {
                    match crate::ip_filter::load(std::path::Path::new(settings.path.trim())) {
                        Ok(f) => {
                            status = Some(if f.errors > 0 {
                                format!("已封鎖 {} 個範圍，{} 行格式不對而略過", f.ranges.len(), f.errors)
                            } else {
                                format!("已封鎖 {} 個範圍", f.ranges.len())
                            });
                            ranges = f.ranges;
                        }
                        Err(e) => status = Some(e),
                    }
                }
                ranges.extend(settings.banned.iter().filter_map(|ip| crate::ip_filter::parse_ip(ip)).map(|ip| ip..=ip));
                (ranges, status)
            })
            .await;
            let Ok((ranges, status)) = parsed else { return };
            if let Some(status) = &status {
                // 同 qBittorrent：讀取 IP 過濾檔的結果寫進執行紀錄（成功是資訊，失敗是警告）。
                let ok = status.starts_with("已封鎖");
                crate::log::log_msg(
                    format!("IP 過濾：{status}"),
                    if ok { crate::log::MsgType::Info } else { crate::log::MsgType::Warning },
                );
            }
            let dropped = session.set_ip_filter(ranges);
            if dropped > 0 {
                eprintln!("IP 過濾：中斷 {dropped} 個被封鎖的使用者");
            }
            shared.lock().ip_filter_status = status;
        });
    }

    fn apply_connection_limits(&self, limits: ConnectionLimits) {
        if let Some(engine) = self.engine.get() {
            engine
                .session
                .set_connection_limits(limits.global.map(|n| n as usize), limits.per_torrent.map(|n| n as usize));
        }
    }

    fn apply_upload_slots(&self, slots: UploadSlots) {
        if let Some(engine) = self.engine.get() {
            engine.session.set_upload_slots(slots.global, slots.per_torrent);
        }
    }

    fn apply_limits(&self, limits: Limits) {
        if let Some(engine) = self.engine.get() {
            let (download, upload) = limits.active();
            engine.session.ratelimits.set_download_bps(limit_to_nonzero(download));
            engine.session.ratelimits.set_upload_bps(limit_to_nonzero(upload));
        }
    }
}

/// qBittorrent 的 peer 旗標（`PeerInfo::determineFlags`，src/base/bittorrent/peerinfo.cpp）：
/// 回傳（以空白分隔的旗標, 每行一個「旗標 = 說明」）。choke 狀態來自 fork 的 choker（上傳 slot 與
/// optimistic unchoke，照 libtorrent）；沒有 S（snubbed）與 NAT 打洞（h）。
fn peer_flags(f: &librqbit::PeerFlags, utp: bool) -> (String, String) {
    let mut flags: Vec<(char, &str)> = Vec::new();
    if f.interesting {
        flags.push(if f.remote_choked {
            ('d', "想下載，但對方不傳（我方感興趣、對方 choke）")
        } else {
            ('D', "正在下載（我方感興趣、對方 unchoke）")
        });
    }
    if f.remote_interested {
        flags.push(if f.choked {
            ('u', "對方想下載，但我方不傳（對方感興趣、我方 choke）")
        } else {
            ('U', "正在上傳（對方感興趣、我方 unchoke）")
        });
    }
    if !f.remote_choked && !f.interesting {
        flags.push(('K', "對方 unchoke，但我方不感興趣"));
    }
    if !f.choked && !f.remote_interested {
        flags.push(('?', "我方 unchoke，但對方不感興趣"));
    }
    if f.optimistic {
        flags.push(('O', "optimistic unchoke（輪流給沒有上傳 slot 的 peer 機會）"));
    }
    if f.incoming {
        flags.push(('I', "對方連進來的連線"));
    }
    if f.from_dht {
        flags.push(('H', "從 DHT 找到的 peer"));
    }
    if f.from_pex {
        flags.push(('X', "從 peer 交換（PEX）找到的 peer"));
    }
    if f.from_lsd {
        flags.push(('L', "從區域網路（LSD）找到的 peer"));
    }
    if f.rc4_encrypted {
        flags.push(('E', "整條連線都加密"));
    }
    if f.plaintext_encrypted {
        flags.push(('e', "只有握手加密"));
    }
    if utp {
        flags.push(('P', "μTP"));
    }
    let text = flags.iter().map(|(c, _)| c.to_string()).collect::<Vec<_>>().join(" ");
    let description = flags.iter().map(|(c, d)| format!("{c} = {d}")).collect::<Vec<_>>().join("\n");
    (text, description)
}

/// 讓 torrent 的 HTTP 來源和 `list` 一樣：少的加上、多的移除。
fn apply_web_seed_list(handle: &Handle, list: &[String]) {
    let wanted: Vec<reqwest::Url> = list.iter().filter_map(|u| reqwest::Url::parse(u).ok()).collect();
    for url in handle.shared().web_seeds.urls() {
        if !wanted.contains(&url) {
            handle.remove_web_seed(&url);
        }
    }
    for url in wanted {
        handle.add_web_seed(url);
    }
}

/// librqbit 後端。
pub struct LibrqbitBackend {
    shared: Arc<Shared>,
}

impl LibrqbitBackend {
    /// 開啟資料庫並在背景啟動 librqbit。不會阻塞：引擎啟動完成前 `poll` 回傳空的清單，
    /// 啟動失敗的原因會出現在 `Delta::errors`。
    pub fn start(config: EngineConfig) -> LibrqbitBackend {
        let (runtime, own_runtime) = match tokio::runtime::Handle::try_current() {
            Ok(handle) => (handle, None),
            Err(_) => {
                let rt =
                    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("無法建立 tokio runtime");
                (rt.handle().clone(), Some(rt))
            }
        };

        let mut errors = Vec::new();
        let store = match MetadataStore::open(&config.data_dir.join("qbt-rs.sqlite")) {
            Ok(store) => Some(store),
            Err(error) => {
                errors.push(error);
                None
            }
        };
        let meta = store.as_ref().map(super::store::MetadataStore::load_all).transpose().unwrap_or_else(|e| {
            errors.push(e);
            None
        });
        let setting = |key: &str| store.as_ref().and_then(|s| s.setting::<u64>(key));
        let limits = Limits {
            download: setting("download_limit").unwrap_or(0),
            upload: setting("upload_limit").unwrap_or(0),
            alt_download: setting("alt_download_limit").unwrap_or(DEFAULT_ALT_LIMIT),
            alt_upload: setting("alt_upload_limit").unwrap_or(DEFAULT_ALT_LIMIT),
            alt_enabled: setting("alt_speed_enabled").unwrap_or(0) == 1,
        };
        let stored_port = store.as_ref().and_then(|s| s.setting::<u16>("listen_port"));
        let queue = load_queue_settings(store.as_ref());
        let share_limits = load_share_limits(store.as_ref());
        let upload_slots = load_upload_slots(store.as_ref());
        let connection = load_connection_settings(store.as_ref());
        // RSS 與一般用途的 proxy 馬上生效。
        crate::net::set(connection.proxy.clone());
        let connection_limits = load_connection_limits(store.as_ref());
        let auto_trackers = load_auto_trackers(store.as_ref());
        let ip_filter = load_ip_filter(store.as_ref());
        let speed = load_speed_extras(store.as_ref());
        let previously_uploaded = setting("alltime_ul").unwrap_or(0);
        let previously_downloaded = setting("alltime_dl").unwrap_or(0);
        let downloads = load_download_settings(store.as_ref(), &config.download_dir);
        let disk = downloads.disk_options();
        let trackers_from_url = std::fs::read_to_string(config.data_dir.join(TRACKERS_FROM_URL_FILE))
            .map(|text| parse_tracker_list(&text))
            .unwrap_or_default();
        // 這次啟動實際用的：命令列的 --no-upnp／--no-dht／--no-lsd 優先。
        let net = effective_connection(&config, &connection);
        let category_limits = store.as_ref().and_then(|s| s.category_share_limits().ok()).unwrap_or_default();
        let peer_protocol = store
            .as_ref()
            .and_then(|s| s.setting::<String>("peer_protocol"))
            .and_then(|k| PeerProtocol::from_key(&k))
            .unwrap_or_default();
        let encryption = store
            .as_ref()
            .and_then(|s| s.setting::<String>("encryption"))
            .and_then(|k| EncryptionMode::from_key(&k))
            .unwrap_or_default();

        let mut state = State {
            store,
            meta: meta.unwrap_or_default(),
            categories: Vec::new(),
            tags: Vec::new(),
            runtime: HashMap::new(),
            snapshots: HashMap::new(),
            removed: Vec::new(),
            revision: 0,
            labels_revision: 0,
            errors,
            last_tick: None,
            last_flush: Instant::now(),
            peer_counters: HashMap::new(),
            limits,
            duplicates: Vec::new(),
            pending_adds: Vec::new(),
            queue,
            share_limits,
            upload_slots,
            category_limits,
            connection,
            connection_limits,
            auto_trackers,
            trackers_from_url,
            ip_filter,
            ip_filter_status: None,
            scheduler: speed.scheduler,
            schedule: speed.schedule,
            scheduled_alt: None,
            limit_utp: speed.limit_utp,
            limit_lan: speed.limit_lan,
            pending_ops: HashSet::new(),
            session_rates: Rates::default(),
            peer_protocol,
            encryption,
            downloads,
            run_on_added: Vec::new(),
            previously_uploaded,
            previously_downloaded,
        };
        state.reload_labels();

        // 第一次啟動（沒指定、也沒存過）隨機挑埠，同 qBittorrent `SessionImpl`（1024～65535 隨機，存起來）。
        // 隨機挑到被占用的埠時換一個再試；成功後才存，免得每次啟動都卡在同一個被占用的埠。
        let random = config.listen_port.is_none() && stored_port.is_none();
        let port = config.listen_port.or(stored_port).unwrap_or_else(random_port);

        let shared = Arc::new(Shared {
            runtime,
            _own_runtime: own_runtime,
            config,
            engine: OnceLock::new(),
            state: Mutex::new(state),
            tracker_list_changed: tokio::sync::Notify::new(),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
        });

        let task = Arc::clone(&shared);
        shared.runtime.spawn(async move {
            let attempts = if random { RANDOM_PORT_ATTEMPTS } else { 1 };
            match create_session_retrying(
                &task.config,
                &net,
                disk,
                port,
                attempts,
                random_port,
                peer_protocol,
                encryption,
            )
            .await
            {
                Ok((session, port)) => {
                    // 同 qBittorrent 啟動時記下的資訊（SessionImpl::initializeNativeSession）。
                    use crate::log::{log_msg, MsgType::Info};
                    let on = |v: bool| if v { "開啟" } else { "關閉" };
                    log_msg(format!("HTTP User-Agent：「qbt-rs/{}」", env!("CARGO_PKG_VERSION")), Info);
                    log_msg(format!("分散式雜湊表（DHT）：{}", on(net.dht)), Info);
                    log_msg(format!("區域網路使用者探索（LSD）：{}", on(net.lsd)), Info);
                    log_msg(format!("使用者交換（PeX）：{}", on(net.pex)), Info);
                    log_msg(format!("匿名模式：{}", on(net.anonymous)), Info);
                    log_msg(format!("協定加密：{}", encryption.label()), Info);
                    log_msg(format!("UPnP / NAT-PMP 連接埠轉送：{}", on(net.port_forwarding)), Info);
                    log_msg(format!("正在監聽連接埠 {port}（{}）", peer_protocol.label()), crate::log::MsgType::Normal);
                    if stored_port != Some(port) {
                        task.lock().persist(|store| store.set_setting("listen_port", port));
                    }
                    let api = Api::new(Arc::clone(&session), None);
                    if task.engine.set(Engine { session, api }).is_ok() {
                        let (limits, pending, slots, connections, scope) = {
                            let mut state = task.lock();
                            (
                                state.limits,
                                std::mem::take(&mut state.pending_adds),
                                state.upload_slots,
                                state.connection_limits,
                                (state.limit_utp, state.limit_lan),
                            )
                        };
                        if let Some(engine) = task.engine.get() {
                            engine.session.set_rate_limit_scope(scope.0, scope.1);
                        }
                        task.apply_limits(limits);
                        task.apply_upload_slots(slots);
                        task.apply_connection_limits(connections);
                        task.spawn_tracker_list_updater();
                        task.apply_ip_filter();
                        for request in pending {
                            if let Err(error) = task.add(request) {
                                task.lock().push_error(error);
                            }
                        }
                    }
                }
                Err(error) => task.lock().push_error(error),
            }
        });

        LibrqbitBackend { shared }
    }

    /// 引擎是否已經啟動完成（測試用）。
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.shared.engine.get().is_some()
    }

    /// 引擎啟動失敗的原因（測試用；不取走錯誤）。
    #[cfg(test)]
    fn peek_startup_error(&self) -> Option<BackendError> {
        self.shared.lock().errors.iter().find(|e| e.what == "BT 引擎無法啟動").cloned()
    }

    /// 監聽中的埠（測試用）。
    pub fn listen_port(&self) -> Option<u16> {
        self.shared.engine.get().and_then(|e| e.session.listen_addr()).map(|a| a.port())
    }

    fn handle(&self, id: &TorrentId) -> Result<(&Engine, Handle), BackendError> {
        let engine = self.shared.engine()?;
        let hash = hash_of(id)?;
        let handle = engine
            .session
            .get(TorrentIdOrHash::Hash(hash))
            .ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"))?;
        Ok((engine, handle))
    }

    /// 讀取 librqbit 的狀態，更新快取的快照（只有內容真的改變的才會換新的版本號）。
    fn refresh(&self, engine: &Engine, state: &mut State) {
        // 結束中：session 正在暫停所有 torrent，這時排程會以為有空位又把它們開始。
        if self.shared.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // ── 0. IP 過濾擋下的使用者寫進執行紀錄的「封鎖的 IP」（qBittorrent handlePeerBlockedAlert） ──
        for blocked in engine.session.take_blocked_peers() {
            let reason = match blocked.kind {
                librqbit::BlockedPeerKind::Incoming => "IP 過濾（連入）",
                librqbit::BlockedPeerKind::Outgoing => "IP 過濾（連出）",
                librqbit::BlockedPeerKind::Disconnected => "IP 過濾（已中斷連線）",
            };
            crate::log::add_peer(blocked.addr.ip().to_canonical().to_string(), true, reason);
        }
        // ── 0. 替代速率的排程（qBittorrent `BandwidthScheduler`：只在進出時段時切換） ──
        if state.scheduler {
            let local = chrono::Local::now().naive_local();
            let schedule = state.schedule;
            if let Some(alt) = schedule.transition(&mut state.scheduled_alt, local.date(), local.time()) {
                if state.limits.alt_enabled != alt {
                    state.limits.alt_enabled = alt;
                    state.persist(|store| store.set_setting("alt_speed_enabled", u8::from(alt)));
                    self.shared.apply_limits(state.limits);
                }
            }
        }
        let now = Instant::now();
        let tick = state.last_tick.map(|t| now.saturating_duration_since(t)).filter(|d| *d <= MAX_TICK);
        state.last_tick = Some(now);

        let handles: Vec<Handle> =
            engine.session.with_torrents(|iter| iter.map(|(_, handle)| Arc::clone(handle)).collect());

        // ── 1. 讀取每個 torrent 的狀態，補齊 App 層的資料 ──
        let mut items: Vec<(String, Handle, librqbit::TorrentStats)> = Vec::with_capacity(handles.len());
        let mut finished_now = Vec::new();
        for handle in handles {
            let hash = handle.info_hash().as_string();

            // librqbit 從上次的續傳狀態恢復、但資料庫裡沒有的 torrent：補一筆。
            if !state.meta.contains_key(&hash) {
                state.meta.insert(hash.clone(), TorrentMeta { added_on: Some(now_unix()), ..TorrentMeta::default() });
                state.save_meta(&hash);
            }
            // 從舊版資料升上來、還不知道是不是使用者停止的：依引擎目前的暫停意圖決定一次。
            if state.meta.get(&hash).is_some_and(|m| m.user_stopped.is_none()) {
                if let Some(meta) = state.meta.get_mut(&hash) {
                    meta.user_stopped = Some(handle.is_paused());
                }
                state.save_meta(&hash);
            }
            let meta = state.meta.get(&hash).cloned().unwrap_or_default();
            let runtime = state.runtime.entry(hash.clone()).or_default();
            if runtime.engine_id != Some(handle.id()) {
                *runtime = Runtime { engine_id: Some(handle.id()), ..Runtime::default() };
            }
            if runtime.info.is_none() {
                runtime.info = static_info(&handle);
            }
            // 使用者改過的 HTTP 來源與 tracker 清單、停用的 DHT／PeX／LSD：librqbit 不保存，啟動後設定一次。
            if !runtime.lists_applied {
                runtime.lists_applied = true;
                if let Some(list) = &meta.web_seeds {
                    apply_web_seed_list(&handle, list);
                }
                if let Some(list) = &meta.trackers {
                    engine.session.set_trackers(&handle, list.iter().filter_map(|u| reqwest::Url::parse(u).ok()));
                }
                if meta.dht_disabled || meta.pex_disabled || meta.lsd_disabled {
                    let (dht, pex, lsd) = (!meta.dht_disabled, !meta.pex_disabled, !meta.lsd_disabled);
                    engine.session.set_peer_discovery(&handle, dht, pex, lsd);
                }
            }
            if !runtime.priorities_applied {
                // 長度不符（例如 metadata 還沒到）時 fork 會拒絕；下一次輪詢再試。
                runtime.priorities_applied =
                    meta.file_priorities.is_none() || handle.set_file_priorities(meta.file_priorities).is_ok();
            }

            let stats = handle.stats();
            // 「完成時重新檢查」：記下上次檢查後有沒有下載過（同 qBittorrent 的 m_unchecked）。
            match stats.state {
                TorrentStatsState::Initializing { .. } => runtime.unchecked = false,
                TorrentStatsState::Live if !stats.finished => runtime.unchecked = true,
                _ => {}
            }
            if let Some(raw) = stats.error.as_ref().filter(|e| !is_transient_engine_error(e)) {
                if runtime.logged_error.as_ref() != Some(raw) {
                    eprintln!("torrent {hash} 的引擎錯誤：{raw}");
                    runtime.logged_error = Some(raw.clone());
                }
            }
            // 停止條件「檔案檢查完成時」：第一次檢查完（不再是 Initializing）就停止（qBittorrent
            // `handleTorrentChecked`）。
            if runtime.stop_after_check && !matches!(stats.state, TorrentStatsState::Initializing { .. }) {
                runtime.stop_after_check = false;
                if let Some(meta) = state.meta.get_mut(&hash) {
                    meta.user_stopped = Some(true);
                    meta.forced = false;
                }
                state.save_meta(&hash);
                crate::log::log_msg(
                    format!(
                        "檔案檢查完成，依停止條件停止 torrent「{}」",
                        handle.name().unwrap_or_else(|| hash.clone())
                    ),
                    crate::log::MsgType::Normal,
                );
            }
            // 累計啟用與做種時間（只在引擎真的在跑的時候算）。
            if let (Some(tick), TorrentStatsState::Live) = (tick, &stats.state) {
                if let Some(meta) = state.meta.get_mut(&hash) {
                    meta.active_secs += tick.as_secs_f64().round() as u64;
                    if stats.finished {
                        meta.seeding_secs += tick.as_secs_f64().round() as u64;
                    }
                }
            }
            // 完成時重新檢查（qBittorrent `TorrentImpl::handleTorrentFinished`）：檢查完、還是完成的
            // 才算完成；檢查期間不記完成時間，也不執行「完成時」的動作。
            if stats.finished
                && state.downloads.recheck_on_completion
                && state.meta.get(&hash).is_some_and(|m| m.completed_on.is_none())
                && state.runtime.get_mut(&hash).is_some_and(|r| std::mem::take(&mut r.unchecked))
            {
                crate::log::log_msg(
                    format!("torrent 下載完成，依設定重新檢查「{}」", handle.name().unwrap_or_else(|| hash.clone())),
                    crate::log::MsgType::Normal,
                );
                let session = Arc::clone(&engine.session);
                let target = Arc::clone(&handle);
                let name = handle.name().unwrap_or_else(|| hash.clone());
                self.shared.spawn(async move {
                    session.recheck(&target).await.map_err(|e| {
                        BackendError::new(format!("完成時無法重新檢查「{name}」"), "可以在右鍵選單手動「強制重新檢查」")
                            .with_detail(format!("{e:#}"))
                    })
                });
                items.push((hash, handle, stats));
                continue;
            }
            // 第一次完成：記下完成時間；未完成時放在另一個路徑的要搬到儲存路徑，再執行「完成時」的外部程式
            // （同 qBittorrent：搬移完成後才算完成）。
            if stats.finished && state.meta.get(&hash).is_some_and(|m| m.completed_on.is_none()) {
                if let Some(meta) = state.meta.get_mut(&hash) {
                    meta.completed_on = Some(now_unix());
                }
                state.save_meta(&hash);
                crate::log::log_msg(
                    format!("torrent 下載完成「{}」", handle.name().unwrap_or_else(|| hash.clone())),
                    crate::log::MsgType::Normal,
                );
                finished_now.push(hash.clone());
            }
            items.push((hash, handle, stats));
        }

        // ── 2. 佇列：重新編號，決定哪些該執行 ──
        let entries: Vec<QueueEntry> = items
            .iter()
            .map(|(hash, _, stats)| {
                let meta = state.meta.get(hash).cloned().unwrap_or_default();
                QueueEntry {
                    id: hash.clone(),
                    user_stopped: meta.user_stopped.unwrap_or(false),
                    forced: meta.forced,
                    finished: stats.finished,
                    errored: matches!(stats.state, TorrentStatsState::Error),
                    queue_position: meta.queue_position,
                    added_on: meta.added_on.unwrap_or(0),
                }
            })
            .collect();
        let positions = queue::renumber(&entries);
        let mut moved = Vec::new();
        for (entry, position) in entries.iter().zip(&positions) {
            if let Some(meta) = state.meta.get_mut(&entry.id) {
                if meta.queue_position != *position {
                    meta.queue_position = *position;
                    moved.push((entry.id.clone(), *position));
                }
            }
        }
        if !moved.is_empty() {
            state.persist(|store| store.save_queue_positions(&moved));
        }
        let should_run = queue::schedule(&state.queue, &entries);

        // ── 3. 讓引擎的狀態符合排程結果（檢查中的不動：librqbit 在檢查時暫停會中斷檢查） ──
        for (hash, handle, stats) in &items {
            if state.pending_ops.contains(hash) {
                continue;
            }
            let run = should_run.contains(hash);
            let start = match stats.state {
                TorrentStatsState::Live if !run => false,
                TorrentStatsState::Paused if run => true,
                _ => continue,
            };
            state.pending_ops.insert(hash.clone());
            let session = Arc::clone(&engine.session);
            let shared = Arc::clone(&self.shared);
            let (hash, handle) = (hash.clone(), Arc::clone(handle));
            self.shared.spawn(async move {
                let result = if start { session.unpause(&handle).await } else { session.pause(&handle).await };
                shared.lock().pending_ops.remove(&hash);
                result.map_err(|e| {
                    let what = if start { "無法開始這個 torrent" } else { "無法停止這個 torrent" };
                    BackendError::new(what, "請稍後再試一次").with_detail(format!("{e:#}"))
                })
            });
        }

        // ── 4. 平滑速率：每秒取一次累計位元組數（libtorrent 的算法，見 rate.rs） ──
        for (hash, handle, stats) in &items {
            // 個別速率限制：資料庫裡的值為準（librqbit 不保存，重新啟動後要再設定）。
            if let Some(meta) = state.meta.get(hash) {
                let wanted = librqbit::limits::LimitsConfig {
                    download_bps: limit_to_nonzero(meta.download_limit),
                    upload_bps: limit_to_nonzero(meta.upload_limit),
                };
                if handle.ratelimits() != wanted {
                    handle.set_ratelimits(wanted);
                }
                // 依順序下載、先下載首尾 piece：同樣以資料庫為準。
                if handle.sequential_download() != meta.sequential {
                    handle.set_sequential_download(meta.sequential);
                }
                if handle.first_last_piece_priority() != meta.first_last_piece {
                    handle.set_first_last_piece_priority(meta.first_last_piece);
                }
                // 超級做種：同樣以資料庫為準（librqbit 不保存）。
                if handle.super_seeding() != meta.super_seeding {
                    handle.set_super_seeding(meta.super_seeding);
                }
            }
            let (fetched, uploaded) = match &stats.live {
                Some(live) => (live.snapshot.fetched_bytes, live.snapshot.uploaded_bytes),
                None => (0, 0),
            };
            let runtime = state.runtime.entry(hash.clone()).or_default();
            let (seen_f, seen_u) = std::mem::replace(&mut runtime.transfer_seen, (fetched, uploaded));
            let delta = |now: u64, seen: u64| if now >= seen { now - seen } else { now };
            let (df, du) = (delta(fetched, seen_f), delta(uploaded, seen_u));
            if df > 0 || du > 0 {
                if let Some(meta) = state.meta.get_mut(hash) {
                    meta.total_downloaded += df;
                    meta.total_uploaded += du;
                    meta.last_activity = Some(now_unix());
                }
                runtime.session_transfer.0 += df;
                runtime.session_transfer.1 += du;
            }

            let rates = &mut runtime.rates;
            match (&stats.state, &stats.live) {
                (TorrentStatsState::Live, Some(live)) => {
                    rates.sample(live.snapshot.fetched_bytes, live.snapshot.uploaded_bytes, now)
                }
                _ => rates.reset(),
            }
        }
        let counters = engine.session.stats_snapshot().counters;
        state.session_rates.sample(counters.fetched_bytes, counters.uploaded_bytes, now);

        // ── 5. 快照（只有內容真的改變的才換新的版本號） ──
        let mut seen = HashSet::with_capacity(items.len());
        let mut reached = Vec::new();
        for (hash, handle, stats) in &items {
            seen.insert(hash.clone());
            let meta = state.meta.get(hash).cloned().unwrap_or_default();
            let queued = !should_run.contains(hash)
                && !meta.user_stopped.unwrap_or(false)
                && !matches!(stats.state, TorrentStatsState::Error);
            let runtime = state.runtime.get(hash);
            let rates = runtime.map(|r| r.rates.get()).unwrap_or_default();
            let session = runtime.map(|r| r.session_transfer).unwrap_or_default();
            let info = runtime.and_then(|r| r.info.as_ref());
            // torrent 的「預設」用分類的設定，分類的「預設」再往上找（qBittorrent `effectiveShareLimits`）。
            let parent_limits =
                share_limits::category_limits(&meta.category, &state.category_limits, &state.share_limits);
            let snapshot = build_snapshot(handle, stats, &meta, info, queued, rates, session, &parent_limits);
            if let Some((action, why)) = share_limit_reached(&parent_limits, &meta, stats, &snapshot) {
                reached.push((hash.clone(), Arc::clone(handle), action, why));
            }
            let changed = state.snapshots.get(hash).map(|(old, _)| old != &snapshot).unwrap_or(true);
            if changed {
                let revision = state.bump();
                state.snapshots.insert(hash.clone(), (snapshot, revision));
            }
        }
        // ── 6. 分享限制：達到後的動作（同 qBittorrent `processTorrentShareLimits`） ──
        for (hash, handle, action, message) in reached {
            self.apply_share_limit_action(engine, state, &hash, &handle, action, message);
        }
        // ── 7. 下載完成與剛加入：搬到儲存路徑、執行外部程式 ──
        self.handle_finished(engine, state, &items, finished_now);
        self.handle_added(state, &items);

        let gone: Vec<String> = state.snapshots.keys().filter(|h| !seen.contains(*h)).cloned().collect();
        for hash in gone {
            state.snapshots.remove(&hash);
            state.runtime.remove(&hash);
            state.peer_counters.retain(|(h, _), _| h != &hash);
            let revision = state.bump();
            state.removed.push((revision, TorrentId(hash)));
        }
        // 移除紀錄只需要保留到 GUI 下次輪詢；留最近的一些就夠了。
        if state.removed.len() > 4096 {
            let excess = state.removed.len() - 4096;
            state.removed.drain(..excess);
        }

        if now.saturating_duration_since(state.last_flush) >= TIMES_FLUSH_EVERY {
            state.last_flush = now;
            let times: Vec<TimesRow> = state.meta.iter().map(|(h, m)| TimesRow::of(h, m)).collect();
            state.persist(|store| store.save_times(&times));
            // 歷來的上傳、下載量（同 qBittorrent 定期存 Stats/AllStats）。
            save_all_time(state, &counters);
        }
    }

    /// 剛下載完成的 torrent：要搬到儲存路徑的先搬，再執行「完成時」的外部程式。
    fn handle_finished(
        &self,
        engine: &Engine,
        state: &mut State,
        items: &[(String, Handle, librqbit::TorrentStats)],
        finished: Vec<String>,
    ) {
        for hash in finished {
            let Some((_, handle, _)) = items.iter().find(|(h, _, _)| *h == hash) else { continue };
            let program = state.downloads.run_on_finished_enabled.then(|| state.downloads.run_on_finished.clone());
            let target = state.meta.get_mut(&hash).and_then(|m| m.move_on_finish.take());
            self.send_finished_mail(state, &hash, handle, target.as_deref());
            let mut info = state.snapshots.get(&hash).map(|(t, _)| run_info(handle, t, state.info(&hash)));
            match target {
                None => {
                    if let (Some(program), Some(info)) = (program, info) {
                        self.run_program(state, &program, &info);
                    }
                }
                Some(target) => {
                    state.save_meta(&hash);
                    if let Some(info) = info.as_mut() {
                        info.retarget(&target);
                    }
                    let session = Arc::clone(&engine.session);
                    let handle = Arc::clone(handle);
                    let shared = Arc::clone(&self.shared);
                    self.shared.runtime.spawn(async move {
                        let moved = session.move_storage(&handle, PathBuf::from(&target)).await;
                        let mut state = shared.lock();
                        match moved {
                            Ok(()) => {
                                crate::log::log_msg(
                                    format!(
                                        "已把下載完成的 torrent「{}」搬到儲存路徑「{target}」",
                                        handle.name().unwrap_or_default()
                                    ),
                                    crate::log::MsgType::Normal,
                                );
                                if let (Some(program), Some(info)) = (program, info) {
                                    if let Err(e) = crate::autorun::run(&program, &info) {
                                        state.push_error(external_program_error(e));
                                    }
                                }
                            }
                            Err(e) => state.push_error(
                                BackendError::new(
                                    "下載完成了，但無法搬到儲存路徑，檔案還在未完成的資料夾",
                                    "請確認儲存路徑可以寫入、空間足夠，再用「搬移儲存位置」手動搬移",
                                )
                                .with_detail(format!("{e:#}")),
                            ),
                        }
                    });
                }
            }
        }
    }

    /// 下載完成時寄電子郵件通知（qBittorrent `Application::torrentFinished` 的 sendNotificationEmail）。
    /// 在背景寄，結果寫進執行紀錄。
    fn send_finished_mail(&self, state: &State, hash: &str, handle: &Handle, target: Option<&str>) {
        let mail = &state.downloads.mail;
        if !mail.enabled {
            return;
        }
        let Some((t, _)) = state.snapshots.get(hash) else { return };
        let save_path = target.map(str::to_string).unwrap_or_else(|| handle.save_path().display().to_string());
        let (subject, body) = crate::mail::finished_mail(
            &t.name,
            &crate::format::format_size(Some(t.wanted_size), crate::format::UnitSystem::Binary),
            &save_path,
            &crate::format::format_duration(t.active_time_secs),
        );
        crate::log::log_msg(format!("Torrent「{}」下載完成，寄出電子郵件通知", t.name), crate::log::MsgType::Normal);
        let settings = mail.clone();
        self.shared.runtime.spawn(async move {
            let results = crate::mail::send(&settings, &subject, &body).await;
            crate::mail::log_results("電子郵件通知", &results);
        });
    }

    /// 剛加入的 torrent：執行「加入時」的外部程式（磁力連結等到有 metadata 才執行，同 qBittorrent
    /// 的 torrentAdded 在 metadata 之後才有完整資料）。
    fn handle_added(&self, state: &mut State, items: &[(String, Handle, librqbit::TorrentStats)]) {
        if state.run_on_added.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut state.run_on_added);
        for hash in pending {
            let ready = items.iter().find(|(h, _, _)| *h == hash).and_then(|(_, handle, _)| {
                let (t, _) = state.snapshots.get(&hash)?;
                t.has_metadata.then(|| run_info(handle, t, state.info(&hash)))
            });
            match ready {
                Some(info) => {
                    let program = state.downloads.run_on_added.clone();
                    if state.downloads.run_on_added_enabled {
                        self.run_program(state, &program, &info);
                    }
                }
                // 已經移除的就不執行；還沒有 metadata 的等下一次。
                None if items.iter().any(|(h, _, _)| *h == hash) => state.run_on_added.push(hash),
                None => {}
            }
        }
    }

    fn run_program(&self, state: &mut State, program: &str, info: &crate::autorun::RunInfo) {
        if let Err(e) = crate::autorun::run(program, info) {
            state.push_error(external_program_error(e));
        }
    }

    /// 分享限制達到後的動作（qBittorrent `SessionImpl::processTorrentShareLimits` 的後半）。
    fn apply_share_limit_action(
        &self,
        engine: &Engine,
        state: &mut State,
        hash: &str,
        handle: &Handle,
        action: ShareLimitAction,
        why: &str,
    ) {
        let name = state.snapshots.get(hash).map(|(t, _)| t.name.clone()).unwrap_or_default();
        let Some(meta) = state.meta.get_mut(hash) else { return };
        let stopped = meta.user_stopped.unwrap_or(false);
        match action {
            ShareLimitAction::Remove | ShareLimitAction::RemoveWithContent => {
                // 已經在移除（或正在開始／停止，下一次輪詢再處理）。
                if !state.pending_ops.insert(hash.to_string()) {
                    return;
                }
                let delete_files = action == ShareLimitAction::RemoveWithContent;
                let what =
                    if delete_files { "正在移除 torrent 並刪除其內容。" } else { "正在移除 torrent。" };
                crate::log::log_msg(format!("{why}{what}torrent：「{name}」"), crate::log::MsgType::Normal);
                let Ok(id) = hash_of(&TorrentId(hash.to_string())) else { return };
                let session = Arc::clone(&engine.session);
                let shared = Arc::clone(&self.shared);
                let key = hash.to_string();
                self.shared.spawn(async move {
                    let result = session.delete(TorrentIdOrHash::Hash(id), delete_files).await;
                    let mut state = shared.lock();
                    state.pending_ops.remove(&key);
                    result.map_err(|e| {
                        BackendError::new(
                            "達到分享限制，但無法移除 torrent",
                            "請手動移除；若要刪除檔案，請確認檔案沒有被其他程式開啟",
                        )
                        .with_detail(format!("{e:#}"))
                    })?;
                    state.meta.remove(&key);
                    state.persist(|store| store.remove(&key));
                    Ok(())
                });
            }
            ShareLimitAction::Stop if !stopped => {
                meta.user_stopped = Some(true);
                meta.forced = false;
                state.save_meta(hash);
                crate::log::log_msg(format!("{why}已停止 torrent。torrent：「{name}」"), crate::log::MsgType::Normal);
            }
            ShareLimitAction::EnableSuperSeeding if !stopped && !meta.super_seeding => {
                meta.super_seeding = true;
                state.save_meta(hash);
                handle.set_super_seeding(true);
                crate::log::log_msg(format!("{why}已啟用超級做種。torrent：「{name}」"), crate::log::MsgType::Normal);
            }
            _ => {}
        }
    }

    /// 使用者按了「開始」：因為錯誤停下來的（例如磁碟滿了）再試一次（qBittorrent 的
    /// `TorrentImpl::start` 也會清除錯誤）。librqbit 會重新檢查檔案，之後照排程執行。
    fn restart_errored(&self, ids: &[TorrentId]) {
        for id in ids {
            let Ok((engine, handle)) = self.handle(id) else { continue };
            let stats = handle.stats();
            if handle.is_moving()
                || !matches!(stats.state, TorrentStatsState::Error)
                || stats.error.as_deref().is_some_and(is_transient_engine_error)
            {
                continue;
            }
            let session = Arc::clone(&engine.session);
            self.shared.spawn(async move {
                session.unpause(&handle).await.map_err(|e| {
                    BackendError::new(
                        "無法重新開始這個 torrent",
                        "請先排除造成錯誤的原因（例如磁碟空間、資料夾權限），再試一次",
                    )
                    .with_detail(format!("{e:#}"))
                })
            });
        }
    }

    /// 使用者的操作改變了排程條件（停止、開始、佇列順序、設定）：馬上重新排程，不等下一次輪詢。
    fn reschedule(&self) {
        if let Some(engine) = self.shared.engine.get() {
            let mut state = self.shared.lock();
            self.refresh(engine, &mut state);
        }
    }

    /// 修改選取的 torrent 的 App 層資料並存檔，再重新排程。
    /// 對每個 torrent 寫一則紀錄：「{what}「名稱」」。
    fn log_torrents(&self, ids: &[TorrentId], what: &str) {
        let state = self.shared.lock();
        for id in ids {
            let name = state
                .snapshots
                .get(id.as_str())
                .map(|(t, _)| t.name.clone())
                .unwrap_or_else(|| id.as_str().to_string());
            crate::log::log_msg(format!("{what}「{name}」"), crate::log::MsgType::Normal);
        }
    }

    fn edit_meta(&self, ids: &[TorrentId], edit: impl Fn(&mut TorrentMeta)) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            for id in ids {
                let hash = id.as_str().to_string();
                let Some(meta) = state.meta.get_mut(&hash) else {
                    return Err(BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"));
                };
                edit(meta);
                state.save_meta(&hash);
            }
        }
        self.reschedule();
        Ok(())
    }

    /// 佇列上下移。
    fn move_queue(&self, ids: &[TorrentId], how: QueueMove) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            let mut waiting: Vec<(String, u32)> =
                state.meta.iter().filter_map(|(h, m)| m.queue_position.map(|p| (h.clone(), p))).collect();
            waiting.sort_by_key(|(_, p)| *p);
            let mut order: Vec<String> = waiting.into_iter().map(|(h, _)| h).collect();
            let selected: HashSet<String> = ids.iter().map(|id| id.as_str().to_string()).collect();
            queue::move_in_queue(&mut order, &selected, how);
            let mut moved = Vec::new();
            for (position, hash) in order.iter().enumerate() {
                if let Some(meta) = state.meta.get_mut(hash) {
                    if meta.queue_position != Some(position as u32) {
                        meta.queue_position = Some(position as u32);
                        moved.push((hash.clone(), Some(position as u32)));
                    }
                }
            }
            state.persist(|store| store.save_queue_positions(&moved));
        }
        self.reschedule();
        Ok(())
    }

    fn session_stats(&self, state: &State) -> SessionStats {
        let (download_limit, upload_limit) = state.limits.active();
        let mut stats = SessionStats {
            download_limit,
            upload_limit,
            alt_speed_enabled: state.limits.alt_enabled,
            connection_status: ConnectionStatus::Disconnected,
            ..SessionStats::default()
        };
        if let Some(engine) = self.shared.engine.get() {
            let snapshot = engine.session.stats_snapshot();
            (stats.download_rate, stats.upload_rate) = state.session_rates.get();
            stats.session_downloaded = snapshot.counters.fetched_bytes;
            stats.session_uploaded = snapshot.counters.uploaded_bytes;
            // 同 qBittorrent：預設儲存路徑所在磁碟的可用空間。
            stats.free_space = super::disk::free_space(std::path::Path::new(&state.downloads.save_path));
            // 外部 IP：peer 在擴充握手裡告訴我們的位址（BEP 10 的 yourip，fork 的 Session::external_ip）。
            // qBittorrent 從 libtorrent 的 external_ip_alert 取得，來源也包括這個。
            stats.external_ip = match engine.session.external_ip.get() {
                (Some(v4), Some(v6)) => Some(format!("{v4}, {v6}")),
                (Some(ip), None) | (None, Some(ip)) => Some(ip.to_string()),
                (None, None) => None,
            };
            stats.dht_nodes = engine.session.get_dht().map(|dht| {
                let s = dht.stats();
                (s.routing_table_size + s.routing_table_size_v6) as u32
            });
            // librqbit 沒有「外面連得進來嗎」的資訊：有在監聽就當作連線正常。
            stats.connection_status = if engine.session.listen_addr().is_some() {
                ConnectionStatus::Connected
            } else {
                ConnectionStatus::Firewalled
            };
        }
        stats
    }

    /// 新增或移除 HTTP 來源，並把結果清單記進資料庫（librqbit 不保存）。
    /// 改 tracker 清單：交給引擎（執行中馬上生效），並記進資料庫（librqbit 不保存）。
    fn edit_trackers(
        &self,
        id: &TorrentId,
        edit: impl FnOnce(&mut Vec<String>) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        let (engine, handle) = self.handle(id)?;
        let mut list: Vec<String> = handle.trackers().iter().map(std::string::ToString::to_string).collect();
        let before = list.clone();
        edit(&mut list)?;
        let name = handle.name().unwrap_or_default();
        for url in list.iter().filter(|u| !before.contains(u)) {
            crate::log::log_msg(format!("已新增 tracker「{url}」到 torrent「{name}」"), crate::log::MsgType::Normal);
        }
        for url in before.iter().filter(|u| !list.contains(u)) {
            crate::log::log_msg(format!("已從 torrent「{name}」移除 tracker「{url}」"), crate::log::MsgType::Normal);
        }
        engine.session.set_trackers(&handle, list.iter().filter_map(|u| reqwest::Url::parse(u).ok()));
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        if let Some(meta) = state.meta.get_mut(&hash) {
            meta.trackers = Some(list);
            state.save_meta(&hash);
        }
        Ok(())
    }

    fn edit_web_seeds(&self, id: &TorrentId, urls: &[String], add: bool) -> Result<(), BackendError> {
        let (_, handle) = self.handle(id)?;
        for text in urls {
            let url = reqwest::Url::parse(text).map_err(|e| {
                BackendError::new(format!("「{text}」不是有效的網址"), "請輸入完整的網址").with_detail(e.to_string())
            })?;
            if add {
                handle.add_web_seed(url);
            } else {
                handle.remove_web_seed(&url);
            }
        }
        let list: Vec<String> = handle.shared().web_seeds.urls().iter().map(std::string::ToString::to_string).collect();
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        if let Some(meta) = state.meta.get_mut(&hash) {
            meta.web_seeds = Some(list);
            state.save_meta(&hash);
        }
        Ok(())
    }

    /// 個別速率限制：記進資料庫，並立刻套用到引擎（不必等下一次輪詢）。
    fn set_torrent_limit(&self, ids: &[TorrentId], limit: u64, upload: bool) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                if upload {
                    meta.upload_limit = limit;
                } else {
                    meta.download_limit = limit;
                }
                state.save_meta(&hash);
            }
        }
        drop(state);
        for id in ids {
            if let Ok((_, handle)) = self.handle(id) {
                let mut config = handle.ratelimits();
                if upload {
                    config.upload_bps = limit_to_nonzero(limit);
                } else {
                    config.download_bps = limit_to_nonzero(limit);
                }
                handle.set_ratelimits(config);
            }
        }
        Ok(())
    }

    /// 依順序下載／先下載首尾 piece：存進資料庫，馬上套用到引擎（每秒的輪詢也會再對一次）。
    fn set_piece_order(&self, ids: &[TorrentId], edit: impl Fn(&mut TorrentMeta)) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        let mut apply = Vec::new();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                edit(meta);
                apply.push((id.clone(), meta.sequential, meta.first_last_piece));
                state.save_meta(&hash);
            }
        }
        drop(state);
        for (id, sequential, first_last) in apply {
            if let Ok((_, handle)) = self.handle(&id) {
                handle.set_sequential_download(sequential);
                handle.set_first_last_piece_priority(first_last);
            }
        }
        Ok(())
    }

    fn set_tags(&self, ids: &[TorrentId], edit: impl Fn(&mut BTreeSet<String>)) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                edit(&mut meta.tags);
                state.save_meta(&hash);
            }
        }
        state.reload_labels();
        Ok(())
    }

    /// 設定檔案優先度。「不下載」用 librqbit 的 `only_files`；一般／高／最高用 fork 的
    /// `update_file_priorities`（決定先下載哪些檔案）。優先度記在資料庫，重新啟動後再設定一次。
    fn set_file_priority(
        &self,
        id: &TorrentId,
        files: &[usize],
        priority: DownloadPriority,
    ) -> Result<(), BackendError> {
        let Some(level) = priority_level(priority) else {
            return Ok(()); // 「混合」只是顯示用，不能選
        };
        let (engine, handle) = self.handle(id)?;
        let real_files: Vec<usize> = handle
            .with_metadata(|m| {
                m.file_infos.iter().enumerate().filter(|(_, f)| !f.attrs.padding).map(|(i, _)| i).collect()
            })
            .map_err(|_| BackendError::new("還沒有檔案清單", "請等 metadata 下載完成後再設定"))?;
        let count = handle.with_metadata(|m| m.file_infos.len()).unwrap_or(0);

        let hash = id.as_str().to_string();
        let mut levels = {
            let state = self.shared.lock();
            state.meta.get(&hash).and_then(|m| m.file_priorities.clone()).filter(|l| l.len() == count)
        }
        .unwrap_or_else(|| {
            // 第一次設定：從 librqbit 目前的選取狀態開始（沒選的是「不下載」）。
            let only: Option<HashSet<usize>> = handle.only_files().map(|v| v.into_iter().collect());
            (0..count).map(|i| if only.as_ref().is_none_or(|s| s.contains(&i)) { 1 } else { 0 }).collect()
        });
        for index in files {
            if let Some(slot) = levels.get_mut(*index) {
                *slot = level;
            }
        }

        let selected: HashSet<usize> = real_files.iter().copied().filter(|i| levels[*i] > 0).collect();
        if selected.is_empty() {
            return Err(BackendError::new("至少要下載一個檔案", "如果整個 torrent 都不要了，請改用「停止」或「移除」"));
        }
        let current: HashSet<usize> = handle
            .only_files()
            .map(|v| v.into_iter().collect())
            .unwrap_or_else(|| real_files.iter().copied().collect());

        // 全部都是一般（或不下載）時不必另外設定順序。
        let stored = levels.iter().any(|l| *l > 1 || *l == 0).then(|| levels.clone());
        {
            let mut state = self.shared.lock();
            if let Some(meta) = state.meta.get_mut(&hash) {
                meta.file_priorities = stored.clone();
            }
            state.save_meta(&hash);
        }

        let session = Arc::clone(&engine.session);
        self.shared.spawn(async move {
            if selected != current {
                session.update_only_files(&handle, &selected).await.map_err(|e| {
                    BackendError::new("無法變更要下載的檔案", "請稍後再試一次").with_detail(format!("{e:#}"))
                })?;
            }
            session.update_file_priorities(&handle, stored).await.map_err(|e| {
                BackendError::new("無法變更檔案的下載順序", "請稍後再試一次").with_detail(format!("{e:#}"))
            })
        });
        Ok(())
    }
}

impl Drop for LibrqbitBackend {
    fn drop(&mut self) {
        // 結束前把累計時間寫回資料庫。
        let mut state = self.shared.lock();
        let times: Vec<TimesRow> = state.meta.iter().map(|(h, m)| TimesRow::of(h, m)).collect();
        state.persist(|store| store.save_times(&times));
    }
}

/// 佇列設定存在 settings 表；上限用 -1 表示不限制（同 qBittorrent）。
fn load_queue_settings(store: Option<&MetadataStore>) -> QueueSettings {
    let defaults = QueueSettings::default();
    let Some(store) = store else {
        return defaults;
    };
    let limit = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(value) if value < 0 => None,
        Some(value) => Some(value.min(u32::MAX as i64) as u32),
        None => default,
    };
    QueueSettings {
        enabled: store.setting::<u8>("queue_enabled").map(|v| v == 1).unwrap_or(defaults.enabled),
        max_downloads: limit("max_active_downloads", defaults.max_downloads),
        max_uploads: limit("max_active_uploads", defaults.max_uploads),
        max_active: limit("max_active_torrents", defaults.max_active),
    }
}

fn save_queue_settings(store: &mut MetadataStore, settings: &QueueSettings) -> Result<(), BackendError> {
    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
    store.set_setting("queue_enabled", u8::from(settings.enabled))?;
    store.set_setting("max_active_downloads", limit(settings.max_downloads))?;
    store.set_setting("max_active_uploads", limit(settings.max_uploads))?;
    store.set_setting("max_active_torrents", limit(settings.max_active))
}

/// 這個 torrent 達到分享限制時，回傳要做的動作與紀錄文字。
fn share_limit_reached(
    global: &ShareLimits,
    meta: &TorrentMeta,
    stats: &librqbit::TorrentStats,
    t: &TorrentSnapshot,
) -> Option<(ShareLimitAction, &'static str)> {
    let limits = meta.share_limits.resolve(global);
    let status = ShareStatus {
        finished: stats.finished,
        forced: meta.forced,
        ratio: t.ratio,
        seeding_secs: meta.seeding_secs,
        inactive_secs: t.time_since_activity_secs,
    };
    share_limits::check(&limits, &status).map(|reached| (limits.action, reached.describe()))
}

/// 連線設定存在 settings 表（監聽埠是原本的 listen_port）。
fn load_connection_settings(store: Option<&MetadataStore>) -> ConnectionSettings {
    let defaults = ConnectionSettings::default();
    let Some(store) = store else {
        return defaults;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    ConnectionSettings {
        port: store.setting::<u16>("listen_port"),
        port_forwarding: flag("port_forwarding", defaults.port_forwarding),
        dht: flag("dht", defaults.dht),
        pex: flag("pex", defaults.pex),
        lsd: flag("lsd", defaults.lsd),
        max_checking: store.setting::<u32>("max_checking").filter(|&n| n > 0).unwrap_or(defaults.max_checking),
        anonymous: flag("anonymous_mode", defaults.anonymous),
        proxy: {
            let d = ProxySettings::default();
            let text = |key: &str| store.setting::<String>(key).unwrap_or_default();
            ProxySettings {
                kind: store.setting::<String>("proxy_type").and_then(|k| ProxyKind::from_key(&k)).unwrap_or(d.kind),
                host: text("proxy_host"),
                port: store.setting::<u16>("proxy_port").unwrap_or(d.port),
                auth: flag("proxy_auth", d.auth),
                username: text("proxy_username"),
                password: text("proxy_password"),
                hostname_lookup: flag("proxy_hostname_lookup", d.hostname_lookup),
                bittorrent: flag("proxy_bittorrent", d.bittorrent),
                peers: flag("proxy_peers", d.peers),
                rss: flag("proxy_rss", d.rss),
                general: flag("proxy_general", d.general),
            }
        },
    }
}

fn save_connection_settings(store: &mut MetadataStore, s: &ConnectionSettings) -> Result<(), BackendError> {
    if let Some(port) = s.port {
        store.set_setting("listen_port", port)?;
    }
    store.set_setting("port_forwarding", u8::from(s.port_forwarding))?;
    store.set_setting("dht", u8::from(s.dht))?;
    store.set_setting("pex", u8::from(s.pex))?;
    store.set_setting("lsd", u8::from(s.lsd))?;
    store.set_setting("max_checking", s.max_checking.max(1))?;
    store.set_setting("anonymous_mode", u8::from(s.anonymous))?;
    let p = &s.proxy;
    store.set_setting("proxy_type", p.kind.key())?;
    store.set_setting("proxy_host", p.host.trim())?;
    store.set_setting("proxy_port", p.port)?;
    store.set_setting("proxy_auth", u8::from(p.auth))?;
    store.set_setting("proxy_username", &p.username)?;
    // 同 qBittorrent：密碼以未加密的方式儲存（設定頁有說明）。
    store.set_setting("proxy_password", &p.password)?;
    store.set_setting("proxy_hostname_lookup", u8::from(p.hostname_lookup))?;
    store.set_setting("proxy_bittorrent", u8::from(p.bittorrent))?;
    store.set_setting("proxy_peers", u8::from(p.peers))?;
    store.set_setting("proxy_rss", u8::from(p.rss))?;
    store.set_setting("proxy_general", u8::from(p.general))
}

/// 這次啟動實際用的連線設定：命令列關掉的（--no-upnp、--no-dht、--no-lsd）優先於儲存的設定。
fn effective_connection(config: &EngineConfig, saved: &ConnectionSettings) -> ConnectionSettings {
    ConnectionSettings {
        port_forwarding: saved.port_forwarding && config.upnp,
        dht: saved.dht && config.dht,
        lsd: saved.lsd && config.lsd,
        ..saved.clone()
    }
}

/// 全域分享限制存在 settings 表，數字同 qBittorrent 的設定檔（-1 不限制）。
fn load_share_limits(store: Option<&MetadataStore>) -> ShareLimits {
    let defaults = ShareLimits::GLOBAL_DEFAULT;
    let Some(store) = store else {
        return defaults;
    };
    let minutes = |key: &str, default: Limit<u32>| match store.setting::<i64>(key) {
        Some(v) if v < 0 => Limit::Unlimited,
        Some(v) => Limit::Set(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    ShareLimits {
        ratio: match store.setting::<f64>("share_ratio_limit") {
            Some(v) if v >= 0.0 => Limit::Set(v),
            Some(_) => Limit::Unlimited,
            None => defaults.ratio,
        },
        seeding_minutes: minutes("share_seeding_minutes", defaults.seeding_minutes),
        inactive_minutes: minutes("share_inactive_minutes", defaults.inactive_minutes),
        mode: match store.setting::<i64>("share_limits_mode").map(ShareLimitsMode::from_code) {
            Some(ShareLimitsMode::Default) | None => defaults.mode,
            Some(mode) => mode,
        },
        action: match store.setting::<i64>("share_limit_action").map(ShareLimitAction::from_code) {
            Some(ShareLimitAction::Default) | None => defaults.action,
            Some(action) => action,
        },
    }
}

/// 從網址下載的 tracker 清單存在資料夾裡的這個檔案（qBittorrent 也存一份）。
const TRACKERS_FROM_URL_FILE: &str = "additional_trackers_from_url.txt";
/// 多久重新下載一次（qBittorrent 的 m_updateTrackersFromURLTimer）。
const TRACKERS_FROM_URL_INTERVAL: Duration = Duration::from_secs(24 * 3600);

/// tracker 清單：一行一個，空行與前後空白不算（qBittorrent `parseTrackerEntries`，層級不用）。
fn parse_tracker_list(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

fn load_ip_filter(store: Option<&MetadataStore>) -> IpFilterSettings {
    let Some(store) = store else {
        return IpFilterSettings::default();
    };
    IpFilterSettings {
        enabled: store.setting::<u8>("ip_filter_enabled").is_some_and(|v| v == 1),
        path: store.setting::<String>("ip_filter_path").unwrap_or_default(),
        banned: store
            .setting::<String>("banned_ips")
            .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
            .unwrap_or_default(),
    }
}

fn load_auto_trackers(store: Option<&MetadataStore>) -> AutoTrackers {
    let Some(store) = store else {
        return AutoTrackers::default();
    };
    AutoTrackers {
        enabled: store.setting::<u8>("add_trackers").is_some_and(|v| v == 1),
        list: store.setting::<String>("additional_trackers").unwrap_or_default(),
        from_url_enabled: store.setting::<u8>("add_trackers_from_url").is_some_and(|v| v == 1),
        url: store.setting::<String>("additional_trackers_url").unwrap_or_default(),
    }
}

/// 把 `old` 換成 `new`（qBittorrent `editSelectedTracker`：新網址已經在清單裡時不改）。
pub(crate) fn edit_tracker_in(list: &mut [String], old: &str, new: String) -> Result<(), BackendError> {
    if old == new {
        return Ok(());
    }
    if list.contains(&new) {
        return Err(BackendError::new("這個 tracker 已經在清單裡了", "請輸入別的網址，或直接移除原本的那一個"));
    }
    let slot = list
        .iter_mut()
        .find(|u| **u == old)
        .ok_or_else(|| BackendError::new("找不到要編輯的 tracker", "它可能已經被移除了，請重新整理清單"))?;
    *slot = new;
    Ok(())
}

fn folder_hint() -> &'static str {
    if cfg!(windows) {
        "請輸入像「D:\\下載」這樣的路徑"
    } else {
        "請輸入像「/home/使用者/下載」這樣、以 / 開頭的路徑"
    }
}

/// 歷來的上傳、下載量＝之前的加上這次 session 的計數。
fn save_all_time(state: &mut State, counters: &librqbit::session_stats::SessionCountersSnapshot) {
    let (ul, dl) =
        (state.previously_uploaded + counters.uploaded_bytes, state.previously_downloaded + counters.fetched_bytes);
    state.persist(|store| {
        store.set_setting("alltime_ul", ul)?;
        store.set_setting("alltime_dl", dl)
    });
}

fn external_program_error(detail: String) -> BackendError {
    BackendError::new("無法執行設定裡的外部程式", "請確認程式路徑正確、可以執行（設定 → 下載 → 執行外部程式）")
        .with_detail(detail)
}

/// 副檔名是 .torrent（加入後刪除檔案前檢查，避免刪到別的檔案）。
fn is_torrent_file(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
}

/// 外部程式的變數（qBittorrent `runExternalProgram` 用的 torrent 資料）。
fn run_info(handle: &Handle, t: &TorrentSnapshot, info: Option<&StaticInfo>) -> crate::autorun::RunInfo {
    let output = handle.output_folder();
    let (file_count, single) =
        handle.with_metadata(|m| (m.file_infos.len(), m.info.info().files.is_none())).unwrap_or((0, true));
    let first_file = handle.with_metadata(|m| m.file_infos.first().map(|f| f.relative_filename.clone())).ok().flatten();
    // 單一檔案：內容路徑是那個檔案、沒有根目錄；多檔案：兩者都是 torrent 的資料夾。
    let (content_path, root_path) = match (single, first_file) {
        (true, Some(file)) => (output.join(file).display().to_string(), String::new()),
        _ => (output.display().to_string(), output.display().to_string()),
    };
    crate::autorun::RunInfo {
        name: t.name.clone(),
        category: t.category.clone(),
        tags: t.tags.iter().cloned().collect(),
        content_path,
        root_path,
        save_path: handle.save_path().display().to_string(),
        file_count,
        total_size: t.total_size,
        current_tracker: t.current_tracker.clone(),
        info_hash_v1: t.info_hash_v1.clone(),
        info_hash_v2: t.info_hash_v2.clone(),
        id: t.id.0.clone(),
        comment: info.map(|i| i.comment.clone()).unwrap_or_default(),
    }
}

/// 下載設定存在 settings 表；沒有存過的用預設值（儲存路徑是啟動時的預設下載資料夾）。
fn load_download_settings(store: Option<&MetadataStore>, download_dir: &std::path::Path) -> DownloadSettings {
    let d = DownloadSettings::with_save_path(&download_dir.display().to_string());
    let Some(store) = store else {
        return d;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    let text = |key: &str, default: &str| store.setting::<String>(key).unwrap_or_else(|| default.to_string());
    let save_path = text("save_path", &d.save_path);
    // 沒存過未完成的路徑時，跟著儲存路徑（同 qBittorrent 的預設：儲存路徑底下的 temp）。
    let download_path = text("download_path", &DownloadSettings::with_save_path(&save_path).download_path);
    DownloadSettings {
        use_download_path: flag("download_path_enabled", d.use_download_path),
        download_path,
        add_stopped: flag("add_stopped", d.add_stopped),
        content_layout: store
            .setting::<u8>("content_layout")
            .map(crate::backend::ContentLayout::from_code)
            .unwrap_or_default(),
        stop_condition: store
            .setting::<u8>("stop_condition")
            .map(crate::backend::StopCondition::from_code)
            .unwrap_or_default(),
        show_add_dialog: flag("show_add_dialog", d.show_add_dialog),
        delete_torrent_file: store
            .setting::<u8>("torrent_file_delete")
            .map(TorrentFileDelete::from_code)
            .unwrap_or_default(),
        excluded_enabled: flag("excluded_names_enabled", d.excluded_enabled),
        excluded_names: store
            .setting::<String>("excluded_names")
            .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
            .unwrap_or_default(),
        exclude_no_extension: flag("exclude_no_extension", d.exclude_no_extension),
        run_on_added_enabled: flag("run_on_added_enabled", d.run_on_added_enabled),
        run_on_added: text("run_on_added", ""),
        run_on_finished_enabled: flag("run_on_finished_enabled", d.run_on_finished_enabled),
        run_on_finished: text("run_on_finished", ""),
        watched_folders: store
            .setting::<String>("watched_folders")
            .map(|j| crate::watch::from_json(&j))
            .unwrap_or_default(),
        mail: crate::mail::MailSettings {
            enabled: flag("mail_enabled", false),
            sender: text("mail_sender", ""),
            recipients: text("mail_recipients", ""),
            server: text("mail_smtp_server", ""),
            encryption: store
                .setting::<u8>("mail_smtp_encryption")
                .map(crate::mail::SmtpEncryption::from_code)
                .unwrap_or_default(),
            auth: flag("mail_smtp_auth", false),
            username: text("mail_smtp_username", ""),
            password: text("mail_smtp_password", ""),
        },
        preallocate: flag("preallocation", d.preallocate),
        append_extension: flag("append_extension", d.append_extension),
        unwanted_folder: flag("unwanted_folder", d.unwanted_folder),
        merge_trackers: flag("merge_trackers", d.merge_trackers),
        confirm_merge_trackers: flag("confirm_merge_trackers", d.confirm_merge_trackers),
        recheck_on_completion: flag("recheck_on_completion", d.recheck_on_completion),
        torrent_file_size_limit_mib: store
            .setting::<u64>("torrent_file_size_limit_mib")
            .filter(|&v| v > 0)
            .unwrap_or(d.torrent_file_size_limit_mib),
        save_path,
    }
}

fn save_download_settings(store: &mut MetadataStore, d: &DownloadSettings) -> Result<(), BackendError> {
    store.set_setting("save_path", &d.save_path)?;
    store.set_setting("download_path_enabled", u8::from(d.use_download_path))?;
    store.set_setting("download_path", &d.download_path)?;
    store.set_setting("add_stopped", u8::from(d.add_stopped))?;
    store.set_setting("content_layout", d.content_layout.to_code())?;
    store.set_setting("stop_condition", d.stop_condition.to_code())?;
    store.set_setting("show_add_dialog", u8::from(d.show_add_dialog))?;
    store.set_setting("torrent_file_delete", d.delete_torrent_file.to_code())?;
    store.set_setting("excluded_names_enabled", u8::from(d.excluded_enabled))?;
    store.set_setting("excluded_names", d.excluded_names.join("\n"))?;
    store.set_setting("exclude_no_extension", u8::from(d.exclude_no_extension))?;
    store.set_setting("run_on_added_enabled", u8::from(d.run_on_added_enabled))?;
    store.set_setting("run_on_added", &d.run_on_added)?;
    store.set_setting("run_on_finished_enabled", u8::from(d.run_on_finished_enabled))?;
    store.set_setting("run_on_finished", &d.run_on_finished)?;
    store.set_setting("watched_folders", crate::watch::to_json(&d.watched_folders))?;
    store.set_setting("preallocation", u8::from(d.preallocate))?;
    store.set_setting("append_extension", u8::from(d.append_extension))?;
    store.set_setting("unwanted_folder", u8::from(d.unwanted_folder))?;
    store.set_setting("merge_trackers", u8::from(d.merge_trackers))?;
    store.set_setting("confirm_merge_trackers", u8::from(d.confirm_merge_trackers))?;
    store.set_setting("recheck_on_completion", u8::from(d.recheck_on_completion))?;
    store.set_setting("torrent_file_size_limit_mib", d.torrent_file_size_limit_mib)?;
    let m = &d.mail;
    store.set_setting("mail_enabled", u8::from(m.enabled))?;
    store.set_setting("mail_sender", &m.sender)?;
    store.set_setting("mail_recipients", &m.recipients)?;
    store.set_setting("mail_smtp_server", &m.server)?;
    store.set_setting("mail_smtp_encryption", m.encryption.to_code())?;
    store.set_setting("mail_smtp_auth", u8::from(m.auth))?;
    store.set_setting("mail_smtp_username", &m.username)?;
    // 同 qBittorrent 以未加密的方式儲存（README 有說明）。
    store.set_setting("mail_smtp_password", &m.password)
}

/// 速度設定裡 `Limits` 以外的部分（排程與套用範圍）。
fn load_speed_extras(store: Option<&MetadataStore>) -> SpeedSettings {
    let d = SpeedSettings::default();
    let Some(store) = store else {
        return d;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    let time = |key: &str, default| {
        store.setting::<String>(key).and_then(|t| crate::model::speed_schedule::parse_time(&t)).unwrap_or(default)
    };
    SpeedSettings {
        scheduler: flag("scheduler_enabled", d.scheduler),
        schedule: SpeedSchedule {
            start: time("scheduler_start", d.schedule.start),
            end: time("scheduler_end", d.schedule.end),
            days: store.setting::<u8>("scheduler_days").map(ScheduleDays::from_code).unwrap_or(d.schedule.days),
        },
        limit_utp: flag("limit_utp", d.limit_utp),
        limit_lan: flag("limit_lan", d.limit_lan),
        ..d
    }
}

/// 連線數上限存在 settings 表；-1（或 0）表示不限制（同 qBittorrent 的 MaxConnections）。
fn load_connection_limits(store: Option<&MetadataStore>) -> ConnectionLimits {
    let defaults = ConnectionLimits::default();
    let Some(store) = store else {
        return defaults;
    };
    let limit = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(v) if v <= 0 => None,
        Some(v) => Some(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    ConnectionLimits {
        global: limit("max_connections", defaults.global),
        per_torrent: limit("max_connections_per_torrent", defaults.per_torrent),
    }
}

/// 上傳名額存在 settings 表；-1 表示不限制（同 qBittorrent 的 MaxUploads／MaxUploadsPerTorrent）。
fn load_upload_slots(store: Option<&MetadataStore>) -> UploadSlots {
    let defaults = UploadSlots::default();
    let Some(store) = store else {
        return defaults;
    };
    let slot = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(v) if v <= 0 => None,
        Some(v) => Some(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    UploadSlots {
        global: slot("max_uploads", defaults.global),
        per_torrent: slot("max_uploads_per_torrent", defaults.per_torrent),
    }
}

fn save_share_limits(store: &mut MetadataStore, limits: &ShareLimits) -> Result<(), BackendError> {
    let minutes = |l: Limit<u32>| l.value().map(i64::from).unwrap_or(-1);
    store.set_setting("share_ratio_limit", limits.ratio.value().unwrap_or(-1.0))?;
    store.set_setting("share_seeding_minutes", minutes(limits.seeding_minutes))?;
    store.set_setting("share_inactive_minutes", minutes(limits.inactive_minutes))?;
    store.set_setting("share_limits_mode", limits.mode.to_code())?;
    store.set_setting("share_limit_action", limits.action.to_code())
}

/// 建立 librqbit 的 session。
/// 連線協定 → librqbit 的監聽模式。librqbit 只有在有 uTP 監聽 socket 時才會主動用 uTP 連線，
/// 所以「只用 TCP」時連出去也只用 TCP。
pub fn listener_mode(protocol: PeerProtocol) -> ListenerMode {
    match protocol {
        PeerProtocol::TcpOnly => ListenerMode::TcpOnly,
        PeerProtocol::TcpAndUtp => ListenerMode::TcpAndUtp,
    }
}

/// 加密模式 → librqbit（fork 補上的 MSE/PE）的加密政策。
pub fn encryption_policy(mode: EncryptionMode) -> librqbit::EncryptionPolicy {
    match mode {
        EncryptionMode::Allow => librqbit::EncryptionPolicy::Enabled,
        EncryptionMode::Require => librqbit::EncryptionPolicy::Required,
        EncryptionMode::Disable => librqbit::EncryptionPolicy::Disabled,
    }
}

/// 隨機挑的埠被占用時最多試幾個。
const RANDOM_PORT_ATTEMPTS: usize = 5;

/// 啟動引擎；失敗時用 `pick` 換一個埠再試，總共試 `attempts` 次。回傳引擎與實際用的埠。
#[allow(clippy::too_many_arguments)]
async fn create_session_retrying(
    config: &EngineConfig,
    net: &ConnectionSettings,
    disk: librqbit::storage::DiskOptions,
    mut port: u16,
    attempts: usize,
    mut pick: impl FnMut() -> u16,
    protocol: PeerProtocol,
    encryption: EncryptionMode,
) -> Result<(Arc<Session>, u16), BackendError> {
    let mut tried = 1;
    loop {
        match create_session(config, net, disk, port, protocol, encryption).await {
            Ok(session) => return Ok((session, port)),
            Err(error) if tried >= attempts => return Err(error),
            Err(error) => {
                eprintln!("連接埠 {port} 無法使用，換一個再試：{}", error.detail.as_deref().unwrap_or_default());
                port = pick();
                tried += 1;
            }
        }
    }
}

async fn create_session(
    config: &EngineConfig,
    net: &ConnectionSettings,
    disk: librqbit::storage::DiskOptions,
    port: u16,
    protocol: PeerProtocol,
    encryption: EncryptionMode,
) -> Result<Arc<Session>, BackendError> {
    let folder_error = |path: &std::path::Path, e: std::io::Error| {
        BackendError::new(
            format!("無法建立資料夾「{}」", path.display()),
            "請確認有寫入權限，或用 --download-dir／--data-dir 指定其他資料夾",
        )
        .with_detail(e.to_string())
    };
    std::fs::create_dir_all(&config.download_dir).map_err(|e| folder_error(&config.download_dir, e))?;
    let session_dir = config.data_dir.join("session");
    std::fs::create_dir_all(&session_dir).map_err(|e| folder_error(&session_dir, e))?;

    // 關掉 IPv6 的電腦（例如 Linux 開機參數 ipv6.disable=1）建不了 [::] 的 socket，整個引擎會
    // 起不來；這時只用 IPv4（librqbit upstream #666）。
    let ipv6 = ipv6_available();
    if !ipv6 {
        crate::log::log_msg("這台電腦沒有啟用 IPv6，只使用 IPv4 連線".to_string(), crate::log::MsgType::Info);
    }
    let options = SessionOptions {
        dht: net.dht.then(|| DhtSessionConfig {
            bootstrap_addrs: None,
            port: None,
            persistence: Some(DhtPersistenceConfig {
                dump_interval: None,
                config_filename: Some(config.data_dir.join("dht.json")),
            }),
        }),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json { folder: Some(session_dir) }),
        // 注意：預設的 listen 是 None，會關掉外來連線與做種（CLAUDE.md「地雷」）。
        listen: Some(ListenerOptions {
            mode: listener_mode(protocol),
            listen_addr: listen_addr(ipv6, port),
            ipv4_only: !ipv6,
            enable_upnp_port_forwarding: net.port_forwarding,
            // qBittorrent 的「使用 UPnP / NAT-PMP 連接埠轉發」同時開啟兩者。
            enable_natpmp_port_forwarding: net.port_forwarding,
            ..ListenerOptions::default()
        }),
        disable_local_service_discovery: !net.lsd,
        disable_pex: !net.pex,
        anonymous_mode: net.anonymous,
        // .!qB 副檔名、.unwanted 資料夾、預先配置（「選項 → 下載」）。
        disk,
        concurrent_init_limit: Some(net.max_checking.max(1) as usize),
        connect: Some(librqbit::ConnectionOptions {
            encryption: encryption_policy(encryption),
            // qBittorrent「用於 BitTorrent」：tracker 一律走 proxy，peer 只在「peer 連線也用」時。
            proxy_url: net.proxy.bittorrent_url(),
            proxy_trackers_only: !net.proxy.peers,
            ..librqbit::ConnectionOptions::default()
        }),
        client_name_and_version: Some(format!("qbt-rs {}", env!("CARGO_PKG_VERSION"))),
        ipv4_only: !ipv6,
        ..SessionOptions::default()
    };
    Session::new_with_opts(config.download_dir.clone(), options).await.map_err(|e| {
        BackendError::new(
            "BT 引擎無法啟動",
            format!("可能是連接埠 {port} 已經被其他程式使用，請關閉其他 BT 軟體，或用 --port 換一個連接埠"),
        )
        .with_detail(format!("{e:#}"))
    })
}

/// 這台電腦能不能建立 IPv6 的 socket。
fn ipv6_available() -> bool {
    std::net::UdpSocket::bind((std::net::Ipv6Addr::UNSPECIFIED, 0)).is_ok()
}

/// 監聽的位址：有 IPv6 時用 `[::]`（同時收 IPv4、IPv6），沒有時用 `0.0.0.0`。
fn listen_addr(ipv6: bool, port: u16) -> SocketAddr {
    if ipv6 {
        SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 0], port))
    } else {
        SocketAddr::from(([0, 0, 0, 0], port))
    }
}

/// torrent 檔裡不會變的資訊。還沒有 metadata 時回傳 `None`。
fn static_info(handle: &Handle) -> Option<StaticInfo> {
    handle
        .with_metadata(|m| {
            let lengths = m.info.lengths();
            let mut info = StaticInfo {
                total_size: lengths.total_length(),
                piece_count: lengths.total_pieces(),
                piece_length: lengths.default_piece_length() as u64,
                is_private: m.info.info().private,
                v2_only: m.info.is_v2_only(),
                info_hash_v2: m.info_hash_v2.map(|h| h.as_string()),
                ..StaticInfo::default()
            };
            if let Ok(torrent) = librqbit::torrent_from_bytes(&m.torrent_bytes) {
                let text = |b: &Option<librqbit::ByteBuf<'_>>| {
                    b.as_ref().map(|b| String::from_utf8_lossy(b.as_ref()).into_owned()).unwrap_or_default()
                };
                info.comment = text(&torrent.comment);
                info.created_by = text(&torrent.created_by);
                info.created_on = torrent.creation_date.map(|d| d as i64);
            }
            info
        })
        .ok()
}

/// 一個 tracker 的狀態（fork 的 TrackerStatus）→ Tracker 分頁的一列。
fn tracker_entry(url: String, status: &librqbit::TrackerStatus, now: Instant) -> TrackerEntry {
    use librqbit::TrackerStatusState as S;
    TrackerEntry {
        url,
        tier: 0,
        updating: status.state == S::Updating,
        state: match status.state {
            S::NotContacted | S::Updating => TrackerState::NotContacted,
            S::Working => TrackerState::Working,
            S::TrackerError => TrackerState::TrackerError,
            S::NotWorking => TrackerState::NotWorking,
        },
        // tracker 自己回覆的訊息（拒絕原因、警告）照原文顯示，同 qBittorrent；連不上時的錯誤是
        // 程式內部的英文字串，改成「發生什麼事＋怎麼處理」（CLAUDE.md §8）。
        message: match status.state {
            S::NotWorking => {
                "連不上這個 tracker，稍後會自動重試；如果一直這樣，請確認網路連線或改用其他 tracker".into()
            }
            _ => status.message.clone().unwrap_or_default(),
        },
        num_peers: status.peers,
        num_seeds: status.seeders,
        num_leeches: status.leechers,
        num_downloaded: status.downloaded,
        next_announce_secs: status.next_announce.map(|t| t.saturating_duration_since(now).as_secs()),
        min_announce_secs: status.min_interval.map(|d| d.as_secs()),
        endpoints: Vec::new(),
    }
}

/// 把 librqbit 的狀態翻成列表上的一列。
// 參數都是同一個 torrent 的不同來源（引擎、資料庫、速率、全域設定），合成一個 struct 只是換個地方列。
#[allow(clippy::too_many_arguments)]
fn build_snapshot(
    handle: &Handle,
    stats: &librqbit::TorrentStats,
    meta: &TorrentMeta,
    info: Option<&StaticInfo>,
    queued: bool,
    // 平滑過的 (下載, 上傳) bytes/s。
    rates: (u64, u64),
    // 這次執行期間的 (下載, 上傳) 位元組。
    session: (u64, u64),
    global_limits: &ShareLimits,
) -> TorrentSnapshot {
    let hash = handle.info_hash().as_string();
    let has_metadata = handle.metadata.load().is_some();
    let name = meta
        .name_override
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| handle.name())
        .unwrap_or_else(|| hash.clone());

    let (download_rate, upload_rate) = rates;
    let (live_peers, live_seeders, fetched) = match &stats.live {
        Some(live) => {
            (live.snapshot.peer_stats.live, live.snapshot.peer_stats.live_seeders, live.snapshot.fetched_bytes)
        }
        None => (0, 0, 0),
    };
    // 「停止」看使用者的意圖；引擎因為佇列而暫停的不算停止，而是「佇列中」。
    let engine_paused =
        matches!(stats.state, TorrentStatsState::Paused | TorrentStatsState::Initializing { paused: true });
    let stopped = meta.user_stopped.unwrap_or(engine_paused);
    let running = matches!(stats.state, TorrentStatsState::Live);
    let (download_rate, upload_rate) = if running { (download_rate, upload_rate) } else { (0, 0) };

    let state = derive_state(&StateInputs {
        // 搬移中 librqbit 的狀態是暫時的錯誤狀態，要先判斷搬移（derive_state 裡搬移優先於錯誤）。
        moving: handle.is_moving(),
        has_error: matches!(stats.state, TorrentStatsState::Error)
            && !stats.error.as_deref().is_some_and(is_transient_engine_error),
        has_metadata,
        stopped,
        queued,
        forced: meta.forced && !stopped,
        checking_files: matches!(stats.state, TorrentStatsState::Initializing { .. }),
        finished: stats.finished,
        was_finished: meta.completed_on.is_some(),
        download_rate,
        upload_rate,
        ..StateInputs::default()
    });

    let mut t = TorrentSnapshot::new(TorrentId(hash.clone()), name, state);
    t.stopped = stopped;
    t.error_message = if handle.is_moving() || stats.error.as_deref().is_some_and(is_transient_engine_error) {
        String::new()
    } else {
        stats.error.as_deref().map(friendly_engine_error).unwrap_or_default()
    };
    t.has_metadata = has_metadata;
    t.is_private = info.is_some_and(|i| i.is_private);
    t.queue_position = meta.queue_position;

    t.wanted_size = stats.total_bytes;
    t.total_size = info.map(|i| i.total_size).unwrap_or(stats.total_bytes);
    t.completed_size = stats.progress_bytes;
    t.remaining_size = stats.total_bytes.saturating_sub(stats.progress_bytes);
    t.progress = if stats.total_bytes > 0 {
        (stats.progress_bytes as f64 / stats.total_bytes as f64).min(1.0)
    } else if stats.finished {
        1.0
    } else {
        0.0
    };

    t.seeds_connected = live_seeders;
    t.leechers_connected = live_peers.saturating_sub(live_seeders);
    t.download_rate = download_rate;
    t.upload_rate = upload_rate;
    t.eta_secs = if !stats.finished && download_rate > 0 { t.remaining_size / download_rate } else { MAX_ETA_SECS };
    t.ratio = real_ratio(stats.uploaded_bytes, fetched, stats.progress_bytes);
    let months = meta.active_secs as f64 / (30.0 * 86_400.0);
    t.popularity = if months > 0.0 { t.ratio / months } else { 0.0 };

    t.category = meta.category.clone();
    t.tags = meta.tags.clone();
    t.added_on = meta.added_on;
    t.completed_on = meta.completed_on;
    t.created_on = info.and_then(|i| i.created_on);

    // Tracker 狀態（fork 補上的）：每次宣告與 scrape 的結果。從來沒有執行過的 torrent 還沒有紀錄，
    // 這時只列出網址、狀態是「尚未聯絡」。
    let statuses: HashMap<String, librqbit::TrackerStatus> = handle.tracker_statuses().into_iter().collect();
    let mut urls: Vec<String> = handle.trackers().iter().map(std::string::ToString::to_string).collect();
    urls.sort();
    let now = Instant::now();
    t.trackers = urls
        .into_iter()
        .map(|url| match statuses.get(&url) {
            Some(status) => tracker_entry(url, status, now),
            None => TrackerEntry { url, ..TrackerEntry::default() },
        })
        .collect();
    // 同 qBittorrent：括號裡的整個 swarm 數量取各 tracker 回報的最大值。
    t.seeds_total = t.trackers.iter().filter_map(|e| e.num_seeds).max();
    t.leechers_total = t.trackers.iter().filter_map(|e| e.num_leeches).max();
    t.current_tracker =
        t.trackers.iter().find(|e| e.state == TrackerState::Working).map(|e| e.url.clone()).unwrap_or_default();
    t.next_announce_secs = t.trackers.iter().filter_map(|e| e.next_announce_secs).min().unwrap_or(0);

    // librqbit 的計數每次開始都歸零；累計量由 App 層加總（見 State::transfer_seen）。
    t.total_downloaded = meta.total_downloaded;
    t.total_uploaded = meta.total_uploaded;
    (t.session_downloaded, t.session_uploaded) = session;
    t.download_limit = meta.download_limit;
    t.upload_limit = meta.upload_limit;
    t.sequential = meta.sequential;
    t.first_last_piece = meta.first_last_piece;
    t.super_seeding = meta.super_seeding;
    t.share_limits = meta.share_limits;
    // 同 qBittorrent 的「分享率上限」欄：生效的值（個別設定是「預設」時用全域的）。
    t.ratio_limit = meta.share_limits.resolve(global_limits).ratio.value();
    t.time_since_activity_secs = meta.last_activity.map(|at| (now_unix() - at).max(0) as u64);
    // 可得性：libtorrent 的 distributed copies（連線中的 peer 加上自己）；沒在執行時沒有資料。
    t.availability = handle.distributed_copies();
    t.active_time_secs = meta.active_secs;
    t.seeding_time_secs = meta.seeding_secs;

    // qBittorrent 的「儲存路徑」不含多檔案 torrent 的內容資料夾。
    // 未完成時放在另一個路徑的：儲存路徑是完成後要搬去的地方，「未完成的路徑」是目前的位置。
    match &meta.move_on_finish {
        Some(target) => {
            t.save_path = target.clone();
            t.download_path = handle.save_path().display().to_string();
        }
        None => t.save_path = handle.save_path().display().to_string(),
    }
    t.dht_disabled = meta.dht_disabled;
    t.pex_disabled = meta.pex_disabled;
    t.lsd_disabled = meta.lsd_disabled;
    t.info_hash_v1 = (!info.is_some_and(|i| i.v2_only)).then_some(hash);
    t.info_hash_v2 = info.and_then(|i| i.info_hash_v2.clone());
    t
}

impl TorrentBackend for LibrqbitBackend {
    fn name(&self) -> &'static str {
        "librqbit 9.1（rqbit fork）"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            force_start: true,
            recheck: true,
            queue: true,
            file_priority: true,
            move_storage: true,
            per_torrent_limits: true,
            reannounce: true,
            alt_speed: true,
            piece_order: true,
            super_seeding: true,
            share_limits: true,
        }
    }

    fn poll(&self, since: Revision) -> Delta {
        let mut state = self.shared.lock();
        if let Some(engine) = self.shared.engine.get() {
            self.refresh(engine, &mut state);
        }
        Delta {
            revision: state.revision,
            changed: state.snapshots.values().filter(|(_, rev)| *rev > since).map(|(t, _)| t.clone()).collect(),
            removed: if since == 0 {
                Vec::new()
            } else {
                state.removed.iter().filter(|(rev, _)| *rev > since).map(|(_, id)| id.clone()).collect()
            },
            session: self.session_stats(&state),
            labels_changed: state.labels_revision > since,
            errors: std::mem::take(&mut state.errors),
            duplicates: std::mem::take(&mut state.duplicates),
        }
    }

    fn details(&self, id: &TorrentId) -> Option<TorrentDetails> {
        let (engine, handle) = self.handle(id).ok()?;
        let state = self.shared.lock();
        let info = state.info(id.as_str()).cloned().unwrap_or_default();
        drop(state);
        let (pieces, pieces_have) = match engine.api.api_dump_haves(TorrentIdOrHash::Hash(handle.info_hash())) {
            Ok((bits, len)) => {
                let have: Vec<bool> = bits.iter().by_vals().take(len as usize).collect();
                let count = have.iter().filter(|b| **b).count() as u32;
                (downsample_pieces(&have, MAX_PIECE_CELLS), count)
            }
            Err(_) => (Vec::new(), 0),
        };
        let connections = handle.stats().live.map(|l| l.snapshot.peer_stats.live).unwrap_or(0);
        Some(TorrentDetails {
            comment: info.comment,
            created_by: info.created_by,
            piece_count: info.piece_count,
            piece_length: info.piece_length,
            pieces_have,
            wasted: 0,
            connections,
            connections_limit: None,
            reannounce_in_secs: 0,
            pieces,
        })
    }

    fn peers(&self, id: &TorrentId) -> Vec<PeerInfo> {
        let Ok((engine, handle)) = self.handle(id) else {
            return Vec::new();
        };
        let Ok(snapshot) = engine.api.api_peer_stats(TorrentIdOrHash::Hash(handle.info_hash()), Default::default())
        else {
            return Vec::new();
        };
        let now = Instant::now();
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        let piece_count = state.info(&hash).map(|i| i.piece_count).unwrap_or(0);
        let mut peers: Vec<PeerInfo> = snapshot
            .peers
            .iter()
            .map(|(address, stats)| {
                let fetched = stats.counters.fetched_bytes;
                let uploaded = stats.counters.uploaded_bytes;
                // 速率＝和上次取得時的累計量相減（librqbit 沒有每個 peer 的速率）。
                let key = (hash.clone(), address.clone());
                let (download_rate, upload_rate) = match state.peer_counters.get(&key) {
                    Some((f0, u0, t0)) => {
                        let secs = now.saturating_duration_since(*t0).as_secs_f64();
                        if secs >= 0.5 {
                            (
                                (fetched.saturating_sub(*f0) as f64 / secs) as u64,
                                (uploaded.saturating_sub(*u0) as f64 / secs) as u64,
                            )
                        } else {
                            (0, 0)
                        }
                    }
                    None => (0, 0),
                };
                state.peer_counters.insert(key, (fetched, uploaded, now));
                let (ip, port) = match address.parse::<SocketAddr>() {
                    Ok(addr) => (addr.ip().to_string(), addr.port()),
                    Err(_) => (address.clone(), 0),
                };
                let connection = match stats.conn_kind.map(|k| format!("{k:?}")).as_deref() {
                    Some("Utp") => "μTP",
                    Some("Socks") => "BT（SOCKS）",
                    _ => "BT",
                };
                let (flags, flags_description) = peer_flags(&stats.flags, connection == "μTP");
                PeerInfo {
                    country: String::new(),
                    ip,
                    port,
                    connection: connection.to_string(),
                    flags,
                    flags_description,
                    client: stats.client_name.clone().unwrap_or_default(),
                    peer_id_client: String::new(),
                    progress: match (stats.pieces_have, piece_count) {
                        (Some(have), total) if total > 0 => Some((have as f64 / total as f64).min(1.0)),
                        _ => None,
                    },
                    download_rate,
                    upload_rate,
                    total_downloaded: fetched,
                    total_uploaded: uploaded,
                    relevance: stats.relevance,
                }
            })
            .collect();
        let present: HashSet<&String> = snapshot.peers.keys().collect();
        state.peer_counters.retain(|(h, a), _| h != &hash || present.contains(a));
        peers.sort_by(|a, b| a.ip.cmp(&b.ip).then(a.port.cmp(&b.port)));
        peers
    }

    fn web_seeds(&self, id: &TorrentId) -> Vec<WebSeedEntry> {
        let Ok((_, handle)) = self.handle(id) else {
            return Vec::new();
        };
        handle
            .web_seeds()
            .into_iter()
            .map(|s| WebSeedEntry {
                url: s.url,
                state: if s.error.is_some() {
                    WebSeedState::Error
                } else if s.active {
                    WebSeedState::Downloading
                } else {
                    WebSeedState::Idle
                },
                downloaded: s.downloaded_bytes,
                message: s.error.as_deref().map(friendly_web_seed_error).unwrap_or_default(),
            })
            .collect()
    }

    fn files(&self, id: &TorrentId) -> Vec<FileEntry> {
        let Ok((_, handle)) = self.handle(id) else {
            return Vec::new();
        };
        let stats = handle.stats();
        let only: Option<HashSet<usize>> = handle.only_files().map(|v| v.into_iter().collect());
        // 檔案可得性（qBittorrent `fetchAvailableFileFractions`）：檔案裡有 peer 擁有的 piece 佔幾成；
        // 做種中（libtorrent 回傳空的）或沒在執行時沒有資料。
        let availability = if stats.finished { None } else { handle.piece_availability() };
        let levels = self.shared.lock().meta.get(id.as_str()).and_then(|m| m.file_priorities.clone());
        handle
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| !f.attrs.padding)
                    .map(|(index, f)| {
                        let done = stats.file_progress.get(index).copied().unwrap_or(0).min(f.len);
                        let wanted = only.as_ref().is_none_or(|set| set.contains(&index));
                        let path: Vec<String> = f
                            .relative_filename
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().into_owned())
                            .collect();
                        FileEntry {
                            index,
                            path: path.join("/"),
                            size: f.len,
                            progress: if f.len == 0 { 1.0 } else { done as f64 / f.len as f64 },
                            priority: if !wanted {
                                DownloadPriority::Ignored
                            } else {
                                levels
                                    .as_ref()
                                    .and_then(|l| l.get(index))
                                    .map(|l| priority_from_level((*l).max(1)))
                                    .unwrap_or(DownloadPriority::Normal)
                            },
                            remaining: if wanted { f.len - done } else { 0 },
                            availability: availability.as_ref().map(|a| {
                                let range = f.piece_range_usize();
                                if range.is_empty() {
                                    1.0
                                } else {
                                    let available = range.clone().filter(|&p| a.get(p).is_some_and(|&c| c > 0)).count();
                                    available as f64 / range.len() as f64
                                }
                            }),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn categories(&self) -> Vec<String> {
        self.shared.lock().categories.clone()
    }

    fn queue_settings(&self) -> Option<QueueSettings> {
        Some(self.shared.lock().queue)
    }

    fn global_share_limits(&self) -> Option<ShareLimits> {
        Some(self.shared.lock().share_limits)
    }

    fn upload_slots(&self) -> Option<UploadSlots> {
        Some(self.shared.lock().upload_slots)
    }

    fn listen_port(&self) -> Option<u16> {
        LibrqbitBackend::listen_port(self)
    }

    fn connection_settings(&self) -> Option<ConnectionSettings> {
        Some(self.shared.lock().connection.clone())
    }

    fn connection_limits(&self) -> Option<ConnectionLimits> {
        Some(self.shared.lock().connection_limits)
    }

    fn auto_trackers(&self) -> Option<AutoTrackers> {
        Some(self.shared.lock().auto_trackers.clone())
    }

    fn ip_filter(&self) -> Option<IpFilterSettings> {
        Some(self.shared.lock().ip_filter.clone())
    }

    fn download_settings(&self) -> Option<DownloadSettings> {
        Some(self.shared.lock().downloads.clone())
    }

    fn save_before_exit(&self) {
        let Some(engine) = self.shared.engine.get() else { return };
        let counters = engine.session.stats_snapshot().counters;
        let mut state = self.shared.lock();
        let times: Vec<TimesRow> = state.meta.iter().map(|(h, m)| TimesRow::of(h, m)).collect();
        state.persist(|store| store.save_times(&times));
        save_all_time(&mut state, &counters);
    }

    fn shutdown(&self) -> DoneFuture {
        self.shared.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
        let Some(session) = self.shared.engine.get().map(|e| Arc::clone(&e.session)) else {
            return Box::pin(std::future::ready(()));
        };
        // 在引擎的 runtime 上執行（stop 需要 tokio 的計時器），GUI 只等它結束。
        let stopping = self.shared.runtime.spawn(async move { session.stop().await });
        Box::pin(async move {
            let _ = stopping.await;
        })
    }

    fn flush(&self) -> DoneFuture {
        let Some(session) = self.shared.engine.get().map(|e| Arc::clone(&e.session)) else {
            return Box::pin(std::future::ready(()));
        };
        let flushing = self.shared.runtime.spawn(async move { session.flush_bitfields().await });
        Box::pin(async move {
            let _ = flushing.await;
        })
    }

    fn statistics(&self) -> Option<Statistics> {
        let counters = self.shared.engine.get()?.session.stats_snapshot().counters;
        let state = self.shared.lock();
        let snapshots = || state.snapshots.values().map(|(t, _)| t);
        Some(Statistics {
            all_time_upload: state.previously_uploaded + counters.uploaded_bytes,
            all_time_download: state.previously_downloaded + counters.fetched_bytes,
            session_waste: counters.wasted_bytes,
            connected_peers: snapshots().map(|t| t.seeds_connected + t.leechers_connected).sum(),
            queued_tracker_announces: snapshots().flat_map(|t| &t.trackers).filter(|e| e.updating).count() as u32,
        })
    }

    fn speed_settings(&self) -> Option<SpeedSettings> {
        let s = self.shared.lock();
        Some(SpeedSettings {
            download: s.limits.download,
            upload: s.limits.upload,
            alt_download: s.limits.alt_download,
            alt_upload: s.limits.alt_upload,
            scheduler: s.scheduler,
            schedule: s.schedule,
            limit_utp: s.limit_utp,
            limit_lan: s.limit_lan,
        })
    }

    fn ip_filter_status(&self) -> Option<String> {
        self.shared.lock().ip_filter_status.clone()
    }

    fn category_share_limits(&self) -> Option<HashMap<String, ShareLimits>> {
        Some(self.shared.lock().category_limits.clone())
    }

    fn preview(&self, source: AddSource) -> PreviewFuture {
        let session = self.shared.engine.get().map(|e| Arc::clone(&e.session));
        let size_limit = self.shared.lock().downloads.torrent_file_size_limit();
        Box::pin(async move {
            let session = session.ok_or_else(not_ready)?;
            let add = add_torrent_source(&source, size_limit)?;
            // list_only：librqbit 只取得 metadata、不加入 torrent。
            let options = AddTorrentOptions {
                list_only: true,
                torrent_file_size_limit: Some(size_limit),
                ..AddTorrentOptions::default()
            };
            let response = tokio::time::timeout(PREVIEW_TIMEOUT, session.add_torrent(add, Some(options)))
                .await
                .map_err(|_| {
                    BackendError::new(
                        "等了很久還是拿不到這個 torrent 的檔案清單",
                        "可能目前沒有人分享，請稍後再試；也可以直接按「新增」下載全部檔案",
                    )
                })?
                .map_err(|e| {
                    let detail = format!("{e:#}");
                    if is_torrent_too_large(&detail) {
                        return torrent_too_large(None, size_limit).with_detail(detail);
                    }
                    v2_add_error(&detail).unwrap_or_else(|| {
                        BackendError::new("無法讀取這個 torrent 的檔案清單", "請確認連結或檔案正確、網路連線正常")
                            .with_detail(detail)
                    })
                })?;
            match response {
                // librqbit 的 list_only 先於「已經在清單裡」的檢查，所以要自己查（同 qBittorrent 在新增
                // 對話框就提示）。
                AddTorrentResponse::ListOnly(list) if session.get(TorrentIdOrHash::Hash(list.info_hash)).is_some() => {
                    Err(BackendError::new("這個 torrent 已經在清單裡了", "不需要再新增一次"))
                }
                AddTorrentResponse::ListOnly(list) => {
                    let name = list
                        .info
                        .name()
                        .map(std::borrow::Cow::into_owned)
                        .unwrap_or_else(|| list.info_hash.as_string());
                    let files = list
                        .info
                        .iter_file_details()
                        .enumerate()
                        .filter(|(_, fd)| !fd.attrs().padding)
                        .map(|(index, fd)| PreviewFile { index, path: fd.filename.to_vec().join("/"), size: fd.len })
                        .collect();
                    Ok(TorrentPreview { name, files })
                }
                AddTorrentResponse::AlreadyManaged(..) => {
                    Err(BackendError::new("這個 torrent 已經在清單裡了", "不需要再新增一次"))
                }
                AddTorrentResponse::Added(..) => {
                    Err(BackendError::new("讀取檔案清單時意外加入了這個 torrent", "請到清單裡確認，需要的話把它移除"))
                }
            }
        })
    }

    fn peer_protocol(&self) -> Option<PeerProtocol> {
        Some(self.shared.lock().peer_protocol)
    }

    fn encryption(&self) -> Option<EncryptionMode> {
        Some(self.shared.lock().encryption)
    }

    fn tags(&self) -> Vec<String> {
        self.shared.lock().tags.clone()
    }

    fn default_save_path(&self) -> String {
        self.shared.lock().downloads.save_path.clone()
    }

    fn execute(&self, command: Command) -> Result<(), BackendError> {
        match command {
            // 開始、停止、強制開始只改使用者的意圖，實際的開始／暫停由排程決定（同 qBittorrent：
            // 「開始」之後如果沒有名額，會變成「佇列中」）。
            Command::Start(ids) => {
                self.log_torrents(&ids, "已開始 torrent");
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(false);
                    m.forced = false;
                })?;
                self.restart_errored(&ids);
                Ok(())
            }
            Command::Stop(ids) => {
                self.log_torrents(&ids, "已停止 torrent");
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(true);
                    m.forced = false;
                })
            }
            Command::ForceStart(ids) => {
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(false);
                    m.forced = true;
                })?;
                self.restart_errored(&ids);
                Ok(())
            }
            Command::QueueTop(ids) => self.move_queue(&ids, QueueMove::Top),
            Command::QueueUp(ids) => self.move_queue(&ids, QueueMove::Up),
            Command::QueueDown(ids) => self.move_queue(&ids, QueueMove::Down),
            Command::QueueBottom(ids) => self.move_queue(&ids, QueueMove::Bottom),
            Command::SetGlobalShareLimits(limits) => {
                {
                    let mut state = self.shared.lock();
                    state.share_limits = limits;
                    state.persist(|store| save_share_limits(store, &limits));
                }
                self.reschedule();
                Ok(())
            }
            Command::SetCategoryShareLimits { category, limits } => {
                let category = category.trim().trim_matches('/').to_string();
                if category.is_empty() {
                    return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
                }
                {
                    let mut state = self.shared.lock();
                    if limits == ShareLimits::default() {
                        state.category_limits.remove(&category);
                    } else {
                        state.category_limits.insert(category.clone(), limits);
                    }
                    state.persist(|store| store.set_category_share_limits(&category, &limits));
                    state.reload_labels();
                }
                self.reschedule();
                Ok(())
            }
            Command::SetConnectionSettings(settings) => {
                if settings.port == Some(0) {
                    return Err(BackendError::new("監聽埠不正確", "請輸入 1 到 65535 之間的數字"));
                }
                let settings = ConnectionSettings { max_checking: settings.max_checking.max(1), ..settings };
                crate::net::set(settings.proxy.clone());
                let mut state = self.shared.lock();
                state.persist(|store| save_connection_settings(store, &settings));
                state.connection = settings;
                Ok(())
            }
            Command::SetDownloadSettings(settings) => {
                let absolute = |p: &str| p.trim().is_empty() || std::path::Path::new(p.trim()).is_absolute();
                if settings.save_path.trim().is_empty() || !absolute(&settings.save_path) {
                    return Err(BackendError::new("預設儲存路徑要是完整的資料夾路徑", folder_hint()));
                }
                if settings.use_download_path
                    && (settings.download_path.trim().is_empty() || !absolute(&settings.download_path))
                {
                    return Err(BackendError::new("未完成的 torrent 的路徑要是完整的資料夾路徑", folder_hint()));
                }
                let settings = DownloadSettings {
                    save_path: settings.save_path.trim().to_string(),
                    download_path: settings.download_path.trim().to_string(),
                    excluded_names: settings
                        .excluded_names
                        .iter()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect(),
                    ..settings
                };
                // 同 qBittorrent：改了副檔名或 .unwanted 設定，每個 torrent 的檔案馬上改名。
                if let Some(engine) = self.shared.engine.get() {
                    let session = Arc::clone(&engine.session);
                    let disk = settings.disk_options();
                    self.shared.runtime.spawn_blocking(move || session.set_disk_options(disk));
                }
                let mut state = self.shared.lock();
                state.persist(|store| save_download_settings(store, &settings));
                state.downloads = settings;
                Ok(())
            }
            Command::SetSpeedSettings(speed) => {
                let mut state = self.shared.lock();
                state.limits.download = speed.download;
                state.limits.upload = speed.upload;
                state.limits.alt_download = speed.alt_download;
                state.limits.alt_upload = speed.alt_upload;
                // 剛開啟（或改了時段）：下一次輪詢照目前的時段設定一次。
                if !state.scheduler || state.schedule != speed.schedule {
                    state.scheduled_alt = None;
                }
                state.scheduler = speed.scheduler;
                state.schedule = speed.schedule;
                state.limit_utp = speed.limit_utp;
                state.limit_lan = speed.limit_lan;
                state.persist(|store| {
                    store.set_setting("download_limit", speed.download)?;
                    store.set_setting("upload_limit", speed.upload)?;
                    store.set_setting("alt_download_limit", speed.alt_download)?;
                    store.set_setting("alt_upload_limit", speed.alt_upload)?;
                    store.set_setting("scheduler_enabled", u8::from(speed.scheduler))?;
                    store.set_setting(
                        "scheduler_start",
                        crate::model::speed_schedule::format_time(speed.schedule.start),
                    )?;
                    store
                        .set_setting("scheduler_end", crate::model::speed_schedule::format_time(speed.schedule.end))?;
                    store.set_setting("scheduler_days", speed.schedule.days.to_code())?;
                    store.set_setting("limit_utp", u8::from(speed.limit_utp))?;
                    store.set_setting("limit_lan", u8::from(speed.limit_lan))
                });
                let limits = state.limits;
                drop(state);
                self.shared.apply_limits(limits);
                if let Some(engine) = self.shared.engine.get() {
                    engine.session.set_rate_limit_scope(speed.limit_utp, speed.limit_lan);
                }
                self.reschedule();
                Ok(())
            }
            Command::AddTrackers { id, urls } => {
                let urls = urls.iter().map(|u| crate::backend::parse_tracker_url(u)).collect::<Result<Vec<_>, _>>()?;
                self.edit_trackers(&id, |list| {
                    for url in urls {
                        if !list.contains(&url) {
                            list.push(url);
                        }
                    }
                    Ok(())
                })
            }
            Command::EditTracker { id, old, new } => {
                let new = crate::backend::parse_tracker_url(&new)?;
                self.edit_trackers(&id, |list| edit_tracker_in(list, &old, new))
            }
            Command::RemoveTrackers { id, urls } => self.edit_trackers(&id, |list| {
                list.retain(|u| !urls.contains(u));
                Ok(())
            }),
            Command::ReannounceTrackers { id, urls } => {
                let (engine, handle) = self.handle(&id)?;
                let urls: Vec<reqwest::Url> = urls.iter().filter_map(|u| reqwest::Url::parse(u).ok()).collect();
                engine.session.reannounce_trackers(&handle, &urls);
                Ok(())
            }
            Command::BanPeers(ips) => {
                // 加到手動封鎖的清單（不受 IP 過濾開關影響），已經連上的馬上斷線。
                let mut next = self.shared.lock().ip_filter.clone();
                for ip in ips {
                    let ip = ip.trim().to_string();
                    // 同 qBittorrent `banSelectedPeers`。
                    crate::log::log_msg(format!("已手動封鎖使用者「{ip}」"), crate::log::MsgType::Normal);
                    crate::log::add_peer(ip.clone(), false, "");
                    if !next.banned.contains(&ip) {
                        next.banned.push(ip);
                    }
                }
                self.execute(Command::SetIpFilter(next))
            }
            Command::AddPeers { id, peers } => {
                let (_, handle) = self.handle(&id)?;
                // 同 qBittorrent：私人 torrent 不能自己加 peer。
                if handle.with_metadata(|m| m.info.info().private).unwrap_or(false) {
                    return Err(BackendError::new(
                        "私人 torrent 不能自己新增使用者",
                        "私人 torrent 只能從它的 tracker 取得使用者",
                    ));
                }
                if handle.live().is_none() {
                    return Err(BackendError::new(
                        "這個 torrent 沒有在執行，不能新增使用者",
                        "請先開始這個 torrent，等檢查完成後再新增",
                    ));
                }
                let failed: Vec<String> = peers
                    .iter()
                    .filter(|addr| handle.connect_peer(**addr).is_err())
                    .map(std::string::ToString::to_string)
                    .collect();
                if failed.is_empty() {
                    Ok(())
                } else {
                    Err(BackendError::new(
                        format!("有 {} 個使用者無法新增", failed.len()),
                        "請確認這個 torrent 還在執行，再試一次",
                    )
                    .with_detail(failed.join(", ")))
                }
            }
            Command::SetIpFilter(filter) => {
                if let Some(bad) = filter.banned.iter().find(|ip| crate::ip_filter::parse_ip(ip).is_none()) {
                    return Err(BackendError::new(
                        format!("「{bad}」不是正確的 IP 位址"),
                        "請一行輸入一個 IPv4 或 IPv6 位址",
                    ));
                }
                {
                    let mut state = self.shared.lock();
                    state.persist(|store| {
                        store.set_setting("ip_filter_enabled", u8::from(filter.enabled))?;
                        store.set_setting("ip_filter_path", filter.path.trim())?;
                        store.set_setting("banned_ips", filter.banned.join("\n"))
                    });
                    state.ip_filter = filter;
                }
                self.shared.apply_ip_filter();
                Ok(())
            }
            Command::SetAutoTrackers(auto) => {
                {
                    let mut state = self.shared.lock();
                    state.persist(|store| {
                        store.set_setting("add_trackers", u8::from(auto.enabled))?;
                        store.set_setting("additional_trackers", &auto.list)?;
                        store.set_setting("add_trackers_from_url", u8::from(auto.from_url_enabled))?;
                        store.set_setting("additional_trackers_url", auto.url.trim())
                    });
                    if !auto.from_url_enabled || auto.url.trim().is_empty() {
                        state.trackers_from_url.clear();
                    }
                    state.auto_trackers = auto;
                }
                self.shared.tracker_list_changed.notify_one();
                Ok(())
            }
            Command::SetConnectionLimits(limits) => {
                // 同 qBittorrent：0 和 -1 都是不限制。
                let limits = ConnectionLimits {
                    global: limits.global.filter(|&n| n > 0),
                    per_torrent: limits.per_torrent.filter(|&n| n > 0),
                };
                {
                    let mut state = self.shared.lock();
                    state.connection_limits = limits;
                    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
                    state.persist(|store| {
                        store.set_setting("max_connections", limit(limits.global))?;
                        store.set_setting("max_connections_per_torrent", limit(limits.per_torrent))
                    });
                }
                self.shared.apply_connection_limits(limits);
                Ok(())
            }
            Command::SetUploadSlots(slots) => {
                // 同 qBittorrent：0 和 -1 都是不限制。
                let slots = UploadSlots {
                    global: slots.global.filter(|&n| n > 0),
                    per_torrent: slots.per_torrent.filter(|&n| n > 0),
                };
                {
                    let mut state = self.shared.lock();
                    state.upload_slots = slots;
                    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
                    state.persist(|store| {
                        store.set_setting("max_uploads", limit(slots.global))?;
                        store.set_setting("max_uploads_per_torrent", limit(slots.per_torrent))
                    });
                }
                self.shared.apply_upload_slots(slots);
                Ok(())
            }
            Command::SetShareLimits { ids, limits } => self.edit_meta(&ids, |m| m.share_limits = limits),
            Command::SetSuperSeeding { ids, enabled } => {
                self.edit_meta(&ids, |m| m.super_seeding = enabled)?;
                for id in &ids {
                    if let Ok((_, handle)) = self.handle(id) {
                        handle.set_super_seeding(enabled);
                    }
                }
                Ok(())
            }
            Command::SetQueueSettings(settings) => {
                {
                    let mut state = self.shared.lock();
                    state.queue = settings;
                    state.persist(|store| save_queue_settings(store, &settings));
                }
                self.reschedule();
                Ok(())
            }
            Command::Remove { ids, delete_files } => {
                let engine = self.shared.engine()?;
                for id in ids {
                    let hash = hash_of(&id)?;
                    let session = Arc::clone(&engine.session);
                    let shared = Arc::clone(&self.shared);
                    self.shared.spawn(async move {
                        let deleted = session.delete(TorrentIdOrHash::Hash(hash), delete_files).await.map_err(|e| {
                            BackendError::new(
                                "無法移除這個 torrent",
                                "請稍後再試一次；若要刪除檔案，請確認檔案沒有被其他程式開啟",
                            )
                            .with_detail(format!("{e:#}"))
                        });
                        if deleted.is_err() && session.get(TorrentIdOrHash::Hash(hash)).is_some() {
                            return deleted;
                        }
                        // torrent 已經不在清單裡了（可能只是檔案刪不掉）：App 層的資料也一起移除。
                        let mut state = shared.lock();
                        let key = id.as_str().to_string();
                        let name =
                            state.snapshots.get(&key).map(|(t, _)| t.name.clone()).unwrap_or_else(|| key.clone());
                        crate::log::log_msg(
                            if delete_files {
                                format!("已移除 torrent 並刪除檔案「{name}」")
                            } else {
                                format!("已移除 torrent「{name}」")
                            },
                            crate::log::MsgType::Normal,
                        );
                        state.meta.remove(&key);
                        state.persist(|store| store.remove(&key));
                        deleted
                    });
                }
                Ok(())
            }
            Command::Rename { id, name } => {
                let mut state = self.shared.lock();
                let hash = id.as_str().to_string();
                let meta = state
                    .meta
                    .get_mut(&hash)
                    .ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"))?;
                let name = name.trim();
                meta.name_override = (!name.is_empty()).then(|| name.to_string());
                state.save_meta(&hash);
                Ok(())
            }
            Command::SetCategory { ids, category } => {
                let category = category.trim().trim_matches('/').to_string();
                let mut state = self.shared.lock();
                for id in &ids {
                    let hash = id.as_str().to_string();
                    if let Some(meta) = state.meta.get_mut(&hash) {
                        meta.category = category.clone();
                        state.save_meta(&hash);
                    }
                }
                state.reload_labels();
                Ok(())
            }
            Command::AddTags { ids, tags } => self.set_tags(&ids, |set| set.extend(tags.iter().cloned())),
            Command::RemoveTags { ids, tags } => self.set_tags(&ids, |set| set.retain(|t| !tags.contains(t))),
            Command::RemoveCategory(name) => {
                let mut state = self.shared.lock();
                let prefix = format!("{name}/");
                // 同 qBittorrent `removeCategory`：這個分類與子分類的 torrent 改到父分類。
                let parent = share_limits::parent_category(&name).to_string();
                for meta in state.meta.values_mut() {
                    if meta.category == name || meta.category.starts_with(&prefix) {
                        meta.category = parent.clone();
                    }
                }
                state.category_limits.retain(|c, _| c != &name && !c.starts_with(&prefix));
                state.persist(|store| store.remove_category(&name));
                state.reload_labels();
                Ok(())
            }
            Command::CreateTag(name) => {
                let mut state = self.shared.lock();
                state.persist(|store| store.create_tag(name.trim()));
                state.reload_labels();
                Ok(())
            }
            Command::RemoveTag(name) => {
                let mut state = self.shared.lock();
                for meta in state.meta.values_mut() {
                    meta.tags.remove(&name);
                }
                state.persist(|store| store.remove_tag(&name));
                state.reload_labels();
                Ok(())
            }
            Command::SetFilePriority { id, files, priority } => self.set_file_priority(&id, &files, priority),
            Command::Add(request) => self.shared.add(request),
            Command::SetGlobalDownloadLimit(limit) | Command::SetGlobalUploadLimit(limit) => {
                let upload = matches!(command, Command::SetGlobalUploadLimit(_));
                let mut state = self.shared.lock();
                // 同 qBittorrent：開著替代速率時，改的是替代速率那一組。
                let (key, slot) = match (state.limits.alt_enabled, upload) {
                    (false, false) => ("download_limit", &mut state.limits.download),
                    (false, true) => ("upload_limit", &mut state.limits.upload),
                    (true, false) => ("alt_download_limit", &mut state.limits.alt_download),
                    (true, true) => ("alt_upload_limit", &mut state.limits.alt_upload),
                };
                *slot = limit;
                let limits = state.limits;
                state.persist(|store| store.set_setting(key, limit));
                drop(state);
                self.shared.apply_limits(limits);
                Ok(())
            }
            Command::SetPeerProtocol(protocol) => {
                let mut state = self.shared.lock();
                state.peer_protocol = protocol;
                state.persist(|store| store.set_setting("peer_protocol", protocol.key()));
                Ok(())
            }
            Command::SetEncryption(mode) => {
                let mut state = self.shared.lock();
                state.encryption = mode;
                state.persist(|store| store.set_setting("encryption", mode.key()));
                Ok(())
            }
            Command::SetAltSpeed(enabled) => {
                let mut state = self.shared.lock();
                state.limits.alt_enabled = enabled;
                let limits = state.limits;
                state.persist(|store| store.set_setting("alt_speed_enabled", u8::from(enabled)));
                drop(state);
                self.shared.apply_limits(limits);
                Ok(())
            }
            Command::Recheck(ids) => {
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    let session = Arc::clone(&engine.session);
                    self.shared.spawn(async move {
                        session.recheck(&handle).await.map_err(|e| {
                            let detail = format!("{e:#}");
                            if detail.contains("already being checked") {
                                BackendError::new("這個 torrent 正在檢查中", "請等目前的檢查完成").with_detail(detail)
                            } else {
                                BackendError::new("無法重新檢查這個 torrent", "請確認檔案沒有被其他程式鎖住，再試一次")
                                    .with_detail(detail)
                            }
                        })
                    });
                }
                Ok(())
            }
            Command::Reannounce(ids) => {
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    // 同 qBittorrent：所有 tracker 立刻宣告（不管最短間隔），公開 torrent 另外查一次 DHT。
                    // 只對執行中的 torrent 有作用（librqbit 暫停時不跟 tracker 聯絡）。
                    engine.session.reannounce(&handle);
                }
                Ok(())
            }
            Command::SetLocation { ids, save_path, download_path } => {
                let absolute = |p: &str| !p.trim().is_empty() && std::path::Path::new(p.trim()).is_absolute();
                if !absolute(&save_path) || download_path.as_deref().is_some_and(|p| !absolute(p)) {
                    return Err(BackendError::new("儲存位置要是完整的資料夾路徑", folder_hint()));
                }
                let save_path = save_path.trim().to_string();
                for id in ids {
                    let (_, handle) = self.handle(&id)?;
                    let hash = id.as_str().to_string();
                    let finished = handle.stats().finished;
                    // 還沒下載完、有另一個路徑：放在那裡，完成後搬到儲存路徑（qBittorrent
                    // `TorrentImpl::adjustStorageLocation`）。
                    let (target, move_on_finish) = match download_path.as_deref().map(str::trim) {
                        Some(dp) if !finished => (dp.to_string(), Some(save_path.clone())),
                        _ => (save_path.clone(), None),
                    };
                    {
                        let mut state = self.shared.lock();
                        if let Some(meta) = state.meta.get_mut(&hash) {
                            meta.move_on_finish = move_on_finish;
                        }
                        state.save_meta(&hash);
                    }
                    if std::path::Path::new(&target) != handle.save_path() {
                        self.execute(Command::Move { ids: vec![id], save_path: target })?;
                    }
                }
                Ok(())
            }
            Command::SetPeerDiscovery { ids, dht_disabled, pex_disabled, lsd_disabled } => {
                for id in ids {
                    let (engine, handle) = self.handle(&id)?;
                    let hash = id.as_str().to_string();
                    let flags = {
                        let mut state = self.shared.lock();
                        let Some(meta) = state.meta.get_mut(&hash) else { continue };
                        meta.dht_disabled = dht_disabled.unwrap_or(meta.dht_disabled);
                        meta.pex_disabled = pex_disabled.unwrap_or(meta.pex_disabled);
                        meta.lsd_disabled = lsd_disabled.unwrap_or(meta.lsd_disabled);
                        let flags = (meta.dht_disabled, meta.pex_disabled, meta.lsd_disabled);
                        state.save_meta(&hash);
                        flags
                    };
                    engine.session.set_peer_discovery(&handle, !flags.0, !flags.1, !flags.2);
                }
                Ok(())
            }
            Command::ExportTorrents { ids, folder } => {
                let folder = PathBuf::from(folder.trim());
                if !folder.is_absolute() || !folder.is_dir() {
                    return Err(BackendError::new("找不到要存放匯出檔案的資料夾", "請輸入已經存在的資料夾的完整路徑"));
                }
                let mut failed = false;
                for id in &ids {
                    let (_, handle) = self.handle(id)?;
                    let name = handle.name().unwrap_or_else(|| handle.info_hash().as_string());
                    let path = unique_torrent_path(&folder, &valid_file_name(&name));
                    let result = handle
                        .export_torrent_bytes()
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|bytes| std::fs::write(&path, &bytes).map_err(|e| e.to_string()));
                    match result {
                        Ok(()) => crate::log::log_msg(
                            format!("已匯出 torrent「{name}」到「{}」", path.display()),
                            crate::log::MsgType::Info,
                        ),
                        Err(reason) => {
                            // 同 qBittorrent：每個失敗的寫一則警告，最後再告訴使用者看執行紀錄。
                            crate::log::log_msg(
                                format!("無法匯出 torrent「{name}」到「{}」：{reason}", path.display()),
                                crate::log::MsgType::Warning,
                            );
                            failed = true;
                        }
                    }
                }
                if failed {
                    return Err(BackendError::new(
                        "有些 .torrent 檔匯出失敗",
                        "詳細原因請看執行紀錄；可以換一個資料夾再試一次",
                    ));
                }
                Ok(())
            }
            Command::Move { ids, save_path } => {
                let target = PathBuf::from(save_path.trim());
                if save_path.trim().is_empty() || !target.is_absolute() {
                    return Err(BackendError::new(
                        "搬移的目的地要是完整的資料夾路徑",
                        if cfg!(windows) {
                            "請輸入像「D:\\下載\\影片」這樣的路徑"
                        } else {
                            "請輸入像「/home/使用者/下載/影片」這樣、以 / 開頭的路徑"
                        },
                    ));
                }
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    let session = Arc::clone(&engine.session);
                    let target = target.clone();
                    let name = handle.name().unwrap_or_default();
                    self.shared.spawn(async move {
                        let shown = target.display().to_string();
                        session
                            .move_storage(&handle, target)
                            .await
                            .map(|()| {
                                crate::log::log_msg(
                                    format!("已搬移 torrent「{name}」到「{shown}」"),
                                    crate::log::MsgType::Normal,
                                );
                            })
                            .map_err(|e| {
                                let detail = format!("{e:#}");
                                if detail.contains("destination file already exists") {
                                    BackendError::new(
                                        "目的地已經有同名的檔案，沒有搬移任何檔案",
                                        "請換一個資料夾，或先把那些檔案移走",
                                    )
                                } else if detail.contains("being checked") {
                                    BackendError::new("這個 torrent 正在檢查中，不能搬移", "請等檢查完成後再搬移")
                                } else if detail.contains("already being moved") {
                                    BackendError::new("這個 torrent 正在搬移中", "請等目前的搬移完成")
                                } else {
                                    BackendError::new(
                                        "無法搬移檔案，已經搬過去的檔案都搬回原處了",
                                        "請確認目的地資料夾可以寫入、空間足夠，再試一次",
                                    )
                                }
                                .with_detail(detail)
                            })
                    });
                }
                Ok(())
            }
            Command::AddWebSeeds { id, urls } => self.edit_web_seeds(&id, &urls, true),
            Command::RemoveWebSeeds { id, urls } => self.edit_web_seeds(&id, &urls, false),
            Command::SetDownloadLimit { ids, limit } => self.set_torrent_limit(&ids, limit, false),
            Command::SetUploadLimit { ids, limit } => self.set_torrent_limit(&ids, limit, true),
            Command::SetSequential { ids, enabled } => self.set_piece_order(&ids, |m| m.sequential = enabled),
            Command::SetFirstLastPiece { ids, enabled } => self.set_piece_order(&ids, |m| m.first_last_piece = enabled),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_settings_round_trip_through_settings() {
        let dir = std::path::Path::new("/下載");
        let mut store = MetadataStore::open_in_memory().unwrap();
        let d = load_download_settings(Some(&store), dir);
        assert_eq!(d, DownloadSettings::with_save_path("/下載"));
        assert!(d.show_add_dialog && !d.use_download_path && !d.add_stopped, "同 qBittorrent 的預設");
        assert_eq!(d.download_path, "/下載/temp");
        assert!(!d.preallocate && !d.append_extension && !d.unwanted_folder, "同 qBittorrent：三個磁碟選項預設關閉");
        assert!(!d.merge_trackers && d.confirm_merge_trackers, "同 qBittorrent：不合併 tracker、手動加入時詢問");
        assert_eq!(d.disk_options(), librqbit::storage::DiskOptions::default());
        assert!(!d.recheck_on_completion, "同 qBittorrent：完成時不重新檢查");
        assert_eq!(d.torrent_file_size_limit(), 100 * 1024 * 1024, "同 qBittorrent：100 MiB");
        let changed = DownloadSettings {
            save_path: "/資料".into(),
            recheck_on_completion: true,
            torrent_file_size_limit_mib: 7,
            preallocate: true,
            append_extension: true,
            unwanted_folder: true,
            merge_trackers: true,
            confirm_merge_trackers: false,
            excluded_names: vec!["*.nfo".into(), "sample".into()],
            delete_torrent_file: TorrentFileDelete::Always,
            run_on_finished: "notify-send \"%N\"".into(),
            content_layout: crate::backend::ContentLayout::NoSubfolder,
            stop_condition: crate::backend::StopCondition::FilesChecked,
            mail: crate::mail::MailSettings {
                enabled: true,
                sender: "a@example.com".into(),
                recipients: "b@example.com;c@example.com".into(),
                server: "smtp.example.com:587".into(),
                encryption: crate::mail::SmtpEncryption::StartTls,
                auth: true,
                username: "使用者".into(),
                password: "密碼".into(),
            },
            watched_folders: vec![crate::watch::WatchedFolder {
                path: "/監視".into(),
                recursive: true,
                save_path: "/存放".into(),
                category: "影片".into(),
            }],
            ..d
        };
        save_download_settings(&mut store, &changed).unwrap();
        assert_eq!(load_download_settings(Some(&store), dir), changed);
        // 只存過儲存路徑：未完成的路徑跟著它。
        let mut store = MetadataStore::open_in_memory().unwrap();
        store.set_setting("save_path", "/資料").unwrap();
        assert_eq!(load_download_settings(Some(&store), dir).download_path, "/資料/temp");
        assert!(is_torrent_file("/a/b.TORRENT") && !is_torrent_file("/a/b.txt"));
    }

    #[test]
    fn speed_extras_round_trip_through_settings() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        assert_eq!(load_speed_extras(Some(&store)), SpeedSettings::default(), "沒存過：預設值");
        store.set_setting("scheduler_enabled", 1).unwrap();
        store.set_setting("scheduler_start", "22:00").unwrap();
        store.set_setting("scheduler_end", "壞掉").unwrap();
        store.set_setting("scheduler_days", 9).unwrap();
        store.set_setting("limit_lan", 0).unwrap();
        let s = load_speed_extras(Some(&store));
        assert!(s.scheduler && s.limit_utp && !s.limit_lan);
        assert_eq!(crate::model::speed_schedule::format_time(s.schedule.start), "22:00");
        assert_eq!(s.schedule.end, SpeedSchedule::default().end, "格式不對時用預設值");
        assert_eq!(s.schedule.days, ScheduleDays::Sunday);
    }

    #[test]
    fn xdg_download_dir() {
        let home = std::path::Path::new("/home/someone");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/桌面\"\nXDG_DOWNLOAD_DIR=\"$HOME/下載\"\n";
        assert_eq!(parse_xdg_download_dir(text, home), Some(PathBuf::from("/home/someone/下載")));
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"/data/dl\"", home), Some(PathBuf::from("/data/dl")));
        // 指到家目錄本身（user-dirs 停用某個資料夾的寫法）或沒有設定時不採用。
        assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", home), None);
        assert_eq!(parse_xdg_download_dir("", home), None);
    }

    #[test]
    fn ratio_follows_qbittorrent() {
        assert_eq!(real_ratio(0, 0, 0), 0.0);
        assert_eq!(real_ratio(10, 0, 0), MAX_RATIO);
        assert_eq!(real_ratio(50, 100, 100), 0.5);
        // 直接做種現成的檔案：下載量幾乎是 0，改用已完成量當分母。
        assert_eq!(real_ratio(500, 0, 1000), 0.5);
        assert_eq!(real_ratio(u64::MAX, 1, 1), MAX_RATIO);
    }

    #[test]
    fn pieces_are_downsampled_conservatively() {
        let have = vec![true, true, false, true];
        assert_eq!(downsample_pieces(&have, 10), have);
        assert_eq!(downsample_pieces(&have, 2), vec![true, false]);
        let many: Vec<bool> = (0..10_000).map(|i| i % 100 != 0).collect();
        let cells = downsample_pieces(&many, MAX_PIECE_CELLS);
        assert_eq!(cells.len(), MAX_PIECE_CELLS);
    }

    #[test]
    fn bytes_source_needs_no_file() {
        let data = crate::watch::tests::torrent_bytes();
        let add = add_torrent_source(&AddSource::Bytes { name: "監視".into(), data: data.clone() }, u64::MAX).unwrap();
        assert!(matches!(add, AddTorrent::TorrentFileBytes(b) if b.as_ref() == data.as_slice()));
    }

    #[test]
    fn engine_errors_become_actionable_messages() {
        for raw in ["No space left on device (os error 28)", "Permission denied (os error 13)", "something odd"] {
            let message = friendly_engine_error(raw);
            assert!(message.contains('請'), "{message}");
            assert!(!message.contains("os error"), "不直接顯示原始錯誤：{message}");
        }
    }

    #[test]
    fn protocol_maps_to_listener_mode_and_round_trips() {
        assert!(matches!(listener_mode(PeerProtocol::TcpOnly), ListenerMode::TcpOnly));
        assert!(matches!(listener_mode(PeerProtocol::TcpAndUtp), ListenerMode::TcpAndUtp));
        for p in [PeerProtocol::TcpOnly, PeerProtocol::TcpAndUtp] {
            assert_eq!(PeerProtocol::from_key(p.key()), Some(p));
        }
        assert_eq!(PeerProtocol::from_key("??"), None);
        assert_eq!(PeerProtocol::default(), PeerProtocol::TcpOnly);
    }

    #[test]
    fn encryption_modes_map_to_librqbit() {
        use librqbit::EncryptionPolicy as P;
        assert_eq!(encryption_policy(EncryptionMode::Allow), P::Enabled);
        assert_eq!(encryption_policy(EncryptionMode::Require), P::Required);
        assert_eq!(encryption_policy(EncryptionMode::Disable), P::Disabled);
        for m in EncryptionMode::ALL {
            assert_eq!(EncryptionMode::from_key(m.key()), Some(m));
        }
    }

    #[test]
    fn transient_none_state_is_not_an_error() {
        assert!(is_transient_engine_error("bug: torrent in broken \"None\" state"));
        assert!(!is_transient_engine_error("No space left on device"));
    }

    #[test]
    fn command_line_switches_override_saved_connection_settings() {
        let mut config = EngineConfig::platform_default();
        let saved = ConnectionSettings { pex: false, max_checking: 3, ..ConnectionSettings::default() };
        assert_eq!(effective_connection(&config, &saved), saved, "沒有命令列選項時照儲存的");
        config.dht = false;
        config.upnp = false;
        let net = effective_connection(&config, &saved);
        assert!(!net.dht && !net.port_forwarding, "--no-dht／--no-upnp 優先");
        assert!(net.lsd && !net.pex && net.max_checking == 3);
        // 儲存與讀回。
        let mut store = MetadataStore::open_in_memory().unwrap();
        assert_eq!(load_connection_settings(Some(&store)), ConnectionSettings::default());
        let changed = ConnectionSettings {
            port: Some(6881),
            port_forwarding: false,
            dht: false,
            pex: false,
            lsd: false,
            max_checking: 4,
            anonymous: true,
            proxy: ProxySettings {
                kind: ProxyKind::Http,
                host: "127.0.0.1".into(),
                port: 3128,
                rss: true,
                ..ProxySettings::default()
            },
        };
        save_connection_settings(&mut store, &changed).unwrap();
        assert_eq!(load_connection_settings(Some(&store)), changed);
    }

    #[test]
    fn random_ports_are_in_range() {
        for _ in 0..100 {
            let port = random_port();
            assert!((10_000..60_000).contains(&port));
        }
    }

    // ───────────────────────────── 整合測試：真的跑 librqbit ─────────────────────────────

    use crate::model::TorrentState;

    /// 測試用的暫存資料夾，結束時刪除。
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> TempDir {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("qbt-rs-{label}-{}-{nanos}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// 測試用的監聽埠：讓系統配一個目前沒人用的埠（TCP 與 UDP 都能綁）。
    /// 原本用 `random_port()`，範圍和系統配給對外連線的臨時埠重疊，完整測試時偶爾撞到被占用的埠，
    /// 引擎起不來，測試就卡到「等太久：引擎啟動」。
    fn free_port() -> u16 {
        loop {
            let tcp = std::net::TcpListener::bind("[::]:0").unwrap();
            let port = tcp.local_addr().unwrap().port();
            if std::net::UdpSocket::bind(("::", port)).is_ok() {
                return port;
            }
        }
    }

    /// 等引擎啟動；啟動失敗時直接顯示原因（不要等到逾時）。
    fn wait_ready(backend: &LibrqbitBackend) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !backend.is_ready() {
            if let Some(error) = backend.peek_startup_error() {
                panic!("引擎無法啟動：{} {:?}", error.message(), error.detail);
            }
            assert!(Instant::now() < deadline, "等太久：引擎啟動");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// 反覆輪詢直到條件成立；逾時就失敗。
    fn wait_for<T>(what: &str, seconds: u64, mut check: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            if let Some(value) = check() {
                return value;
            }
            assert!(Instant::now() < deadline, "等太久：{what}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn snapshot(backend: &LibrqbitBackend, id: &TorrentId) -> Option<TorrentSnapshot> {
        backend.poll(0).changed.into_iter().find(|t| &t.id == id)
    }

    /// 寫入失敗（這裡用同名的檔案擋住資料夾）而停在錯誤狀態的 torrent：排除原因後按「開始」就會繼續。
    #[test]
    fn start_retries_after_an_error() {
        let root = TempDir::new("engine-retry");
        let content: Vec<u8> = (0..200 * 1024u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 9) as u8).collect();
        let source = root.0.join("做種").join("合集");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("一.bin"), &content).unwrap();
        std::fs::write(source.join("二.bin"), &content).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let bytes = rt.block_on(async {
            let options = librqbit::CreateTorrentOptions { piece_length: Some(16 * 1024), ..Default::default() };
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap().to_vec()
        });
        let _guard = rt.enter();
        let start = |name: &str| {
            let backend = LibrqbitBackend::start(EngineConfig {
                download_dir: root.0.join(name),
                data_dir: root.0.join(format!("{name}-資料")),
                listen_port: Some(free_port()),
                upnp: false,
                dht: false,
                lsd: false,
            });
            wait_ready(&backend);
            let source = AddSource::Bytes { name: "合集".into(), data: bytes.clone() };
            backend
                .execute(Command::Add(AddRequest {
                    source,
                    save_path: String::new(),
                    category: String::new(),
                    tags: vec![],
                    stopped: false,
                    only_files: None,
                    share_limits: Default::default(),
                    content_layout: None,
                    stop_condition: None,
                    merge_trackers: MergeTrackers::Auto,
                }))
                .unwrap();
            backend
        };
        let seeder = start("做種");
        let peer = SocketAddr::from(([127, 0, 0, 1], seeder.listen_port().unwrap()));
        let state_is = |backend: &LibrqbitBackend, state: fn(&TorrentSnapshot) -> bool| {
            backend.poll(0).changed.into_iter().find(&state).map(|t| t.id)
        };
        wait_for("做種端檢查完", 20, || state_is(&seeder, |t| t.progress >= 1.0 && !t.state.is_checking()));

        let blocked = root.0.join("下載").join("合集");
        std::fs::create_dir_all(root.0.join("下載")).unwrap();
        std::fs::write(&blocked, b"x").unwrap();
        let client = start("下載");
        let live = |t: &TorrentSnapshot| !t.state.is_checking() && !t.state.is_errored() && !t.stopped;
        let id = wait_for("下載端開始", 20, || state_is(&client, live));
        // 引擎開始執行後才能加 peer。
        let add_peer = |id: &TorrentId| {
            wait_for("加入做種端", 20, || {
                client.poll(0);
                client.execute(Command::AddPeers { id: id.clone(), peers: vec![peer] }).ok()
            })
        };
        add_peer(&id);
        wait_for("寫入失敗", 20, || state_is(&client, |t| t.state.is_errored()));

        std::fs::remove_file(&blocked).unwrap();
        client.execute(Command::Start(vec![id.clone()])).unwrap();
        add_peer(&id);
        wait_for("下載完成", 30, || state_is(&client, |t| t.progress >= 1.0 && !t.state.is_checking()));
        assert_eq!(std::fs::read(blocked.join("二.bin")).unwrap(), content);
        rt.block_on(client.shutdown());
        rt.block_on(seeder.shutdown());
    }

    /// 不用檔案就能加入的 torrent：`files` 個 1 KiB 的檔案，內容不存在（檢查後是 0%）。
    fn made_up_torrent(name: &str, files: usize, trackers: usize) -> Vec<u8> {
        let length = files * 1024;
        let mut out = b"d13:announce-listl".to_vec();
        for t in 0..trackers {
            let url = format!("http://127.0.0.1:9/{t}/announce");
            out.extend_from_slice(format!("l{}:{url}e", url.len()).as_bytes());
        }
        out.extend_from_slice(b"e4:infod5:filesl");
        for f in 0..files {
            let file = format!("f{f:06}");
            out.extend_from_slice(format!("d6:lengthi1024e4:pathl{}:{file}ee", file.len()).as_bytes());
        }
        out.extend_from_slice(format!("e4:name{}:{name}12:piece lengthi16384e6:pieces", name.len()).as_bytes());
        let hashes = vec![b'x'; length.div_ceil(16384) * 20];
        out.extend_from_slice(format!("{}:", hashes.len()).as_bytes());
        out.extend_from_slice(&hashes);
        out.extend_from_slice(b"ee");
        out
    }

    /// 量測大量 torrent 時的成本（不是檢查對錯，平常不跑）：
    /// `cargo test --release many_torrents -- --ignored --nocapture`
    #[test]
    #[ignore = "只是量測"]
    fn many_torrents_cost() {
        const TORRENTS: usize = 1000;
        let root = TempDir::new("engine-many");
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let config = || EngineConfig {
            download_dir: root.0.join("下載"),
            data_dir: root.0.join("資料"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        };
        let backend = LibrqbitBackend::start(config());
        wait_ready(&backend);
        let started = Instant::now();
        for i in 0..TORRENTS {
            let bytes = made_up_torrent(&format!("t{i}"), if i == 0 { 50_000 } else { 20 }, 5);
            let source = AddSource::Bytes { name: format!("t{i}"), data: bytes };
            backend
                .execute(Command::Add(AddRequest {
                    source,
                    save_path: String::new(),
                    category: String::new(),
                    tags: vec![],
                    stopped: true,
                    only_files: None,
                    share_limits: Default::default(),
                    content_layout: None,
                    stop_condition: None,
                    merge_trackers: MergeTrackers::Auto,
                }))
                .unwrap();
        }
        wait_for("全部加入並檢查完", 300, || {
            let d = backend.poll(0);
            assert!(d.errors.is_empty(), "{:?}", d.errors);
            (d.changed.len() == TORRENTS && d.changed.iter().all(|t| !t.state.is_checking())).then_some(())
        });
        println!("加入 {TORRENTS} 個：{:?}", started.elapsed());
        let mut revision = backend.poll(0).revision;
        let started = Instant::now();
        const POLLS: u32 = 50;
        for _ in 0..POLLS {
            revision = backend.poll(revision).revision;
        }
        println!("輪詢一次：{:?}", started.elapsed() / POLLS);
        rt.block_on(backend.shutdown());
        drop(backend);
        let started = Instant::now();
        let backend = LibrqbitBackend::start(config());
        wait_ready(&backend);
        println!("重新啟動：{:?}", started.elapsed());
        rt.block_on(backend.shutdown());
    }

    /// 下載設定：未完成的放在另一個路徑、完成後搬到儲存路徑再執行外部程式；加入後刪除 .torrent 檔；
    /// 排除的檔名。不連網路：檔案事先放在未完成的資料夾，檢查完就算下載完成。
    #[cfg(unix)]
    #[test]
    fn download_settings_move_finished_and_run_programs() {
        let root = TempDir::new("engine-downloads");
        let session_dir = root.0.join("session");
        let incomplete = root.0.join("未完成");
        let final_dir = root.0.join("完成");
        let data_dir = root.0.join("資料");
        let source = root.0.join("來源").join("合集");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(incomplete.join("合集")).unwrap();
        // 兩個檔案都剛好是整數個 piece：被排除的說明.txt 不會和一.bin 共用 piece（共用的 piece
        // 少了說明.txt 的資料就驗證不過，qBittorrent 也一樣）。
        let content: Vec<u8> = (0..640 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(source.join("一.bin"), &content).unwrap();
        std::fs::write(source.join("說明.txt"), vec![b'r'; 64 * 1024]).unwrap();
        // 只有要下載的檔案在未完成的資料夾裡；說明.txt 被排除，不需要。
        std::fs::write(incomplete.join("合集").join("一.bin"), &content).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent_bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合集.torrent");
        std::fs::write(&torrent_path, &torrent_bytes).unwrap();
        let script = root.0.join("記錄.sh");
        std::fs::write(&script, "printf '%s|%s|%s' \"$2\" \"$3\" \"$4\" > \"$1\"\n").unwrap();
        let finished_log = root.0.join("完成.txt");
        let added_log = root.0.join("加入.txt");
        // 下載完成的電子郵件通知寄到本機的假 SMTP 伺服器。
        let (smtp_port, smtp_log) = rt.block_on(crate::mail::tests::fake_smtp("", None));

        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: session_dir.clone(),
            data_dir,
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let defaults = backend.download_settings().unwrap();
        assert_eq!(defaults.save_path, session_dir.display().to_string(), "預設儲存路徑是啟動時的下載資料夾");
        assert_eq!(defaults.download_path, session_dir.join("temp").display().to_string());
        assert!(backend
            .execute(Command::SetDownloadSettings(DownloadSettings { save_path: "相對".into(), ..defaults.clone() }))
            .unwrap_err()
            .message()
            .contains("完整"));
        backend
            .execute(Command::SetDownloadSettings(DownloadSettings {
                save_path: final_dir.display().to_string(),
                use_download_path: true,
                download_path: incomplete.display().to_string(),
                delete_torrent_file: TorrentFileDelete::IfAdded,
                excluded_enabled: true,
                excluded_names: vec!["*.TXT".into()],
                run_on_added_enabled: true,
                run_on_added: format!("/bin/sh {} {} \"%N\" %C %Z", script.display(), added_log.display()),
                run_on_finished_enabled: true,
                run_on_finished: format!("/bin/sh {} {} \"%N\" %D %F", script.display(), finished_log.display()),
                mail: crate::mail::MailSettings {
                    enabled: true,
                    sender: "qbt@example.com".into(),
                    recipients: "me@example.com".into(),
                    server: format!("127.0.0.1:{smtp_port}"),
                    encryption: crate::mail::SmtpEncryption::None,
                    ..Default::default()
                },
                ..defaults
            }))
            .unwrap();
        assert_eq!(backend.default_save_path(), final_dir.display().to_string());

        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let done = wait_for("完成後搬到儲存路徑", 30, || {
            backend.poll(0);
            let t = backend.shared.lock().snapshots.values().next().map(|(t, _)| t.clone())?;
            (t.save_path == final_dir.display().to_string()
                && t.download_path.is_empty()
                && !t.state.is_checking()
                && final_dir.join("合集").join("一.bin").exists())
            .then_some(t)
        });
        assert_eq!(done.wanted_size, content.len() as u64, "說明.txt 被排除了");
        assert!(!torrent_path.exists(), "加入後刪除 .torrent 檔");
        assert!(!incomplete.join("合集").join("一.bin").exists(), "已經從未完成的資料夾搬走");
        let log = wait_for("完成時的外部程式", 10, || {
            std::fs::read_to_string(&finished_log).ok().filter(|t| !t.is_empty())
        });
        assert_eq!(log, format!("合集|{}|{}", final_dir.display(), final_dir.join("合集").display()), "搬移之後的路徑");
        let mail = wait_for("下載完成的電子郵件通知", 10, || {
            smtp_log.lock().unwrap().iter().find(|l| l.starts_with("DATA:")).cloned()
        });
        let body = mail.split("\n\n").nth(1).unwrap().replace('\n', "");
        let body = String::from_utf8(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap())
            .unwrap();
        assert!(body.contains("Torrent 名稱：合集"), "{body}");
        assert!(body.contains(&format!("儲存路徑：{}", final_dir.display())), "搬移之後的路徑：{body}");
        assert!(smtp_log.lock().unwrap().contains(&"RCPT TO:<me@example.com>".to_string()));
        let log = wait_for("加入時的外部程式", 10, || {
            std::fs::read_to_string(&added_log).ok().filter(|t| !t.is_empty())
        });
        assert_eq!(log, format!("合集|2|{}", content.len() + 64 * 1024));
        // 執行紀錄（qBittorrent 也記下這些）。
        let logged: Vec<String> = crate::log::messages(None).into_iter().map(|m| m.text).collect();
        for expected in [
            "已新增 torrent「合集」",
            "torrent 下載完成「合集」",
            "已把下載完成的 torrent「合集」搬到儲存路徑",
            "執行外部程式。torrent：「合集」",
        ] {
            assert!(logged.iter().any(|t| t.contains(expected)), "執行紀錄裡要有「{expected}」");
        }
        let txt = final_dir.join("合集").join("說明.txt");
        assert_eq!(std::fs::metadata(&txt).map(|m| m.len()).unwrap_or(0), 0, "被排除的檔案沒有資料");

        // 順便測「使用者」分頁的新增與永久封鎖（同一個做種中的 torrent）。
        let id = done.id;
        let closed: std::net::SocketAddr = format!("127.0.0.1:{}", free_port()).parse().unwrap();
        backend.execute(Command::AddPeers { id: id.clone(), peers: vec![closed] }).unwrap();
        backend.execute(Command::BanPeers(vec!["192.0.2.7".into(), "2001:db8::7".into()])).unwrap();
        backend.execute(Command::BanPeers(vec!["192.0.2.7".into()])).unwrap();
        assert_eq!(
            backend.ip_filter().unwrap().banned,
            vec!["192.0.2.7".to_string(), "2001:db8::7".to_string()],
            "不重複"
        );
        assert!(crate::log::peers(None).iter().any(|p| p.ip == "2001:db8::7" && !p.blocked), "封鎖的 IP 寫進執行紀錄");
        backend.execute(Command::Stop(vec![id.clone()])).unwrap();
        wait_for("停止", 10, || {
            backend.poll(0);
            backend.shared.lock().snapshots.values().next().filter(|(t, _)| t.stopped).map(|_| ())
        });
        let error = wait_for("停止後不能新增使用者", 10, || {
            backend.execute(Command::AddPeers { id: id.clone(), peers: vec![closed] }).err()
        });
        assert!(error.message().contains("沒有在執行"));
    }

    /// 「選項 → 下載」的磁碟選項（qBittorrent `AddExtensionToIncompleteFiles`、`UseUnwantedFolder`）：
    /// 啟動時從資料庫讀出交給引擎，未完成的檔案帶 .!qB；
    /// 按「完成」關掉後馬上改回原本的檔名。不連網路。
    /// 沒選的檔案根本不建立（libtorrent 的 part file，qBittorrent 也一樣），
    /// .unwanted 只放已經有資料、後來才取消的檔案（那部分在 rqbit 的 e2e_disk_options 測）。
    #[test]
    fn disk_options_rename_files() {
        let root = TempDir::new("engine-disk");
        let save = root.0.join("下載");
        let data_dir = root.0.join("資料");
        let source = root.0.join("來源").join("合集");
        std::fs::create_dir_all(&source).unwrap();
        let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(source.join("一.bin"), &content).unwrap();
        std::fs::write(source.join("二.bin"), &content).unwrap();
        {
            let mut store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
            store.set_setting("append_extension", 1).unwrap();
            store.set_setting("unwanted_folder", 1).unwrap();
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent_bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合集.torrent");
        std::fs::write(&torrent_path, &torrent_bytes).unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: save.clone(),
            data_dir,
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let settings = backend.shared.lock().downloads.clone();
        assert!(settings.append_extension && settings.unwanted_folder && !settings.preallocate, "從資料庫讀回來");
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: true,
                only_files: Some(vec![0]),
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        // 檔案編號照 create_torrent 讀資料夾的順序，不一定是檔名順序：哪個是第 0 個都可以。
        let dir = save.join("合集");
        let (wanted, unwanted) = wait_for("未完成的檔案帶 .!qB", 30, || {
            [("一.bin", "二.bin"), ("二.bin", "一.bin")]
                .into_iter()
                .find(|(w, _)| dir.join(format!("{w}.!qB")).exists())
        });
        assert!(!dir.join(wanted).exists(), "沒有不帶副檔名的檔案");
        let not_created = |u: &str| {
            !dir.join(u).exists()
                && !dir.join(format!("{u}.!qB")).exists()
                && !dir.join(".unwanted").join(u).exists()
                && !dir.join(".unwanted").join(format!("{u}.!qB")).exists()
        };
        assert!(not_created(unwanted), "沒選的檔案不建立");

        backend
            .execute(Command::SetDownloadSettings(DownloadSettings {
                append_extension: false,
                unwanted_folder: false,
                ..settings
            }))
            .unwrap();
        wait_for("關掉後改回原本的檔名", 30, || dir.join(wanted).exists().then_some(()));
        assert!(
            !dir.join(format!("{wanted}.!qB")).exists() && !dir.join(".unwanted").exists(),
            "沒有 .unwanted 資料夾"
        );
        assert!(not_created(unwanted), "沒選的檔案還是不建立");
    }

    /// 重複加入（qBittorrent `handleDuplicateTorrent`、`GUIAddTorrentManager`）與匯出 .torrent
    /// （`exportTorrent`）。不連網路：磁力連結在找 metadata 之前就認出重複。
    #[test]
    fn duplicate_add_merges_trackers_and_export() {
        use crate::backend::MergeTrackers;
        let root = TempDir::new("engine-duplicate");
        let source = root.0.join("來源").join("一.bin");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, vec![7u8; 64 * 1024]).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options = librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec!["http://a.invalid/announce".into()],
                piece_length: Some(16 * 1024),
            };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap()
        });
        let hash = torrent.info_hash().as_string();
        let torrent_path = root.0.join("一.torrent");
        std::fs::write(&torrent_path, torrent.as_bytes().unwrap()).unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("來源"),
            data_dir: root.0.join("資料"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let request = |source: AddSource, merge| AddRequest {
            source,
            save_path: String::new(),
            category: String::new(),
            tags: vec![],
            stopped: true,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: merge,
        };
        backend
            .execute(Command::Add(request(AddSource::File(torrent_path.display().to_string()), MergeTrackers::Auto)))
            .unwrap();
        let id = wait_for("加入", 30, || {
            backend.poll(0);
            backend.shared.lock().snapshots.values().next().map(|(t, _)| t.id.clone())
        });
        let trackers = |backend: &LibrqbitBackend| -> Vec<String> {
            let (_, handle) = backend.handle(&id).unwrap();
            handle.trackers().iter().map(std::string::ToString::to_string).collect()
        };
        let magnet = AddSource::Url(format!("magnet:?xt=urn:btih:{hash}&tr=http%3A%2F%2Fb.invalid%2Fannounce"));
        let error = |backend: &LibrqbitBackend| {
            wait_for("重複加入的說明", 10, || backend.poll(0).errors.into_iter().last())
        };

        // 預設不合併：說明已經在清單裡，怎麼開啟合併。
        backend.execute(Command::Add(request(magnet.clone(), MergeTrackers::Auto))).unwrap();
        let e = error(&backend);
        assert!(e.what.contains("已經在清單裡") && e.how.contains("合併 tracker"), "{e:?}");
        assert_eq!(trackers(&backend), vec!["http://a.invalid/announce".to_string()]);

        // 手動加入、設定要詢問（預設）：不合併，等 GUI 問使用者。
        backend.execute(Command::Add(request(magnet, MergeTrackers::Ask))).unwrap();
        let asked = wait_for("詢問是否合併", 10, || backend.poll(0).duplicates.into_iter().next());
        assert_eq!(asked.name, "一.bin");
        assert!(!asked.private && !asked.merge_default);
        assert_eq!(trackers(&backend).len(), 1);

        // 回答「是」：合併，記進資料庫。
        backend.execute(Command::Add(AddRequest { merge_trackers: MergeTrackers::Yes, ..asked.request })).unwrap();
        wait_for("合併 tracker", 10, || (trackers(&backend).len() == 2).then_some(()));
        assert_eq!(
            backend.shared.lock().meta.get(&hash).and_then(|m| m.trackers.clone()).map(|t| t.len()),
            Some(2),
            "合併後的清單記進資料庫"
        );
        assert!(
            crate::log::messages(None)
                .iter()
                .any(|m| m.text.contains("偵測到重複加入的 torrent「一.bin」，結果：已合併新來源的 tracker")),
            "寫進執行紀錄"
        );

        // 匯出 .torrent：檔名是 torrent 名稱，同名就加 (1)；內容有目前的 tracker。
        let out = root.0.join("匯出");
        std::fs::create_dir_all(&out).unwrap();
        for _ in 0..2 {
            backend
                .execute(Command::ExportTorrents { ids: vec![id.clone()], folder: out.display().to_string() })
                .unwrap();
        }
        let bytes = std::fs::read(out.join("一.bin.torrent")).unwrap();
        assert!(out.join("一.bin (1).torrent").exists());
        let parsed = librqbit::torrent_from_bytes(&bytes).unwrap();
        assert_eq!(parsed.info_hash.as_string(), hash);
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("http://a.invalid/announce") && text.contains("http://b.invalid/announce"));
        assert!(
            backend
                .execute(Command::ExportTorrents {
                    ids: vec![id.clone()],
                    folder: root.0.join("沒有").display().to_string()
                })
                .is_err(),
            "資料夾不存在"
        );
    }

    /// .torrent 檔大小上限（qBittorrent「進階 → .torrent 檔大小上限」）：本機檔案與讀進來的內容。
    #[test]
    fn torrent_file_size_limit() {
        let root = TempDir::new("engine-size-limit");
        let path = root.0.join("大.torrent");
        std::fs::write(&path, vec![b'd'; 2048]).unwrap();
        let file = AddSource::File(path.display().to_string());
        let error = add_torrent_source(&file, 1024).err().expect("超過上限");
        assert!(error.what.contains("太大") && error.how.contains("設定 → 進階"), "{error:?}");
        assert!(add_torrent_source(&file, 2048).is_ok(), "剛好等於上限可以");
        let bytes = AddSource::Bytes { name: "監視".into(), data: vec![0; 2049] };
        assert!(add_torrent_source(&bytes, 2048).is_err());
        assert!(
            add_torrent_source(&AddSource::Url("https://example.com/a.torrent".into()), 1).is_ok(),
            "網址由引擎下載時檢查"
        );
        assert!(is_torrent_too_large("error downloading: the torrent file from x is over the size limit of 5 bytes"));
        let d = DownloadSettings { torrent_file_size_limit_mib: 0, ..DownloadSettings::with_save_path("/") };
        assert_eq!(d.torrent_file_size_limit(), 1024 * 1024, "至少 1 MiB");
    }

    #[test]
    fn valid_file_names() {
        assert_eq!(valid_file_name("  a/b//c  "), "a_b_c");
        assert_eq!(valid_file_name(".."), "_");
        assert_eq!(valid_file_name("一\u{7}二"), "一_二");
    }

    /// 統計：歷來的量從資料庫讀回來（上次存的）再加上這次的。
    #[test]
    fn statistics_continue_all_time_totals() {
        let root = TempDir::new("engine-stats");
        let data_dir = root.0.join("資料");
        {
            let mut store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
            store.set_setting("alltime_ul", 5_000_000u64).unwrap();
            store.set_setting("alltime_dl", 9_000_000u64).unwrap();
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("下載"),
            data_dir,
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let s = backend.statistics().unwrap();
        assert_eq!((s.all_time_upload, s.all_time_download), (5_000_000, 9_000_000), "這次還沒有傳輸");
        assert_eq!((s.session_waste, s.connected_peers, s.queued_tracker_announces), (0, 0, 0));
    }

    /// 內容配置與停止條件（qBittorrent 的同名選項）：不建立子資料夾的多檔案 torrent 直接放在儲存路徑；
    /// 「檔案檢查完成時」檢查完就停止；「收到 metadata 時」對 .torrent 檔等於加入後不要開始。不連網路。
    #[test]
    fn content_layout_and_stop_conditions() {
        use crate::backend::{ContentLayout, StopCondition};
        let root = TempDir::new("engine-layout");
        let save = root.0.join("下載");
        let source = root.0.join("來源").join("合集");
        std::fs::create_dir_all(&source).unwrap();
        let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(source.join("一.bin"), &content).unwrap();
        std::fs::write(source.join("二.bin"), &content).unwrap();
        // 不建立子資料夾：檔案直接放在儲存路徑，事先放好讓檢查直接通過。
        std::fs::create_dir_all(&save).unwrap();
        std::fs::write(save.join("一.bin"), &content).unwrap();
        std::fs::write(save.join("二.bin"), &content).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent_bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合集.torrent");
        std::fs::write(&torrent_path, &torrent_bytes).unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: save.clone(),
            data_dir: root.0.join("資料"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let add = |layout, stop| {
            backend.execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: Some(layout),
                stop_condition: Some(stop),
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
        };
        let current = || backend.shared.lock().snapshots.values().next().map(|(t, _)| t.clone());

        add(ContentLayout::NoSubfolder, StopCondition::FilesChecked).unwrap();
        let t = wait_for("檢查完就停止", 30, || {
            backend.poll(0);
            current().filter(|t| t.stopped && t.progress >= 1.0)
        });
        assert_eq!(t.save_path, save.display().to_string());
        assert!(!save.join("合集").exists(), "不建立子資料夾");
        assert!(crate::log::messages(None).iter().any(|m| m.text.contains("依停止條件停止")), "寫進執行紀錄");
        backend.execute(Command::Remove { ids: vec![t.id], delete_files: false }).unwrap();
        wait_for("移除", 10, || {
            backend.poll(0);
            current().is_none().then_some(())
        });

        // 「收到 metadata 時」：.torrent 檔已經有 metadata，加入後就是停止的。
        add(ContentLayout::NoSubfolder, StopCondition::MetadataReceived).unwrap();
        let t = wait_for("加入就停止", 30, || {
            backend.poll(0);
            current()
        });
        assert!(t.stopped);
        // Torrent 選項：停用 DHT、PeX（交給引擎、記進資料庫、顯示在快照）。
        backend
            .execute(Command::SetPeerDiscovery {
                ids: vec![t.id],
                dht_disabled: Some(true),
                pex_disabled: Some(true),
                lsd_disabled: None,
            })
            .unwrap();
        let t = wait_for("快照顯示停用", 10, || {
            backend.poll(0);
            current().filter(|t| t.dht_disabled && t.pex_disabled && !t.lsd_disabled)
        });
        // 位置：已經下載完的，「另一個路徑」不用，直接搬到儲存路徑。
        wait_for("檢查完成", 30, || {
            backend.poll(0);
            current().filter(|t| !t.state.is_checking() && t.progress >= 1.0)
        });
        let other = root.0.join("其他");
        backend
            .execute(Command::SetLocation {
                ids: vec![t.id.clone()],
                save_path: other.display().to_string(),
                download_path: Some(root.0.join("暫存").display().to_string()),
            })
            .unwrap();
        wait_for("搬到新的儲存路徑", 30, || {
            backend.poll(0);
            current().filter(|t| t.save_path == other.display().to_string() && t.download_path.is_empty())
        });
        assert!(other.join("一.bin").exists());
        assert!(backend
            .execute(Command::SetLocation { ids: vec![t.id], save_path: "相對".into(), download_path: None })
            .is_err());
    }

    /// 不連網路：用本機檔案做一個 torrent，加進引擎，確認它會檢查現有的檔案並開始做種，
    /// 再走過重新命名、停止／開始、分類與標籤、移除，以及資料庫的保存。
    #[test]
    fn seeds_a_local_torrent_without_network() {
        let root = TempDir::new("engine");
        let download_dir = root.0.join("下載");
        let data_dir = root.0.join("資料");
        std::fs::create_dir_all(&download_dir).unwrap();

        // 3 MiB 的假資料（每個位元組都不一樣，分塊雜湊才不會全部相同）。
        let content: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let file = download_dir.join("範例.bin");
        std::fs::write(&file, &content).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent_bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(256 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("範例.torrent");
        std::fs::write(&torrent_path, &torrent_bytes).unwrap();

        let _guard = rt.enter();
        let config = EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: data_dir.clone(),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        };
        let backend = LibrqbitBackend::start(config);
        wait_ready(&backend);
        assert!(backend.listen_port().is_some(), "一定要有監聽埠，否則不能做種");

        // 錯誤的輸入要馬上回報，而且說明怎麼處理。
        let bad = backend.execute(Command::Add(AddRequest {
            source: AddSource::Url("不是連結".into()),
            save_path: String::new(),
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }));
        assert!(bad.unwrap_err().message().contains('請'));

        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: download_dir.display().to_string(),
                category: "測試/引擎".into(),
                tags: vec!["整合測試".into()],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();

        // 檔案已經在下載資料夾裡：檢查完應該直接變成做種（沒有其他 peer，所以是「停滯（上傳）」）。
        let seeding = wait_for("檢查完成並開始做種", 30, || {
            let delta = backend.poll(0);
            assert!(delta.errors.is_empty(), "不應該有錯誤：{:?}", delta.errors);
            delta.changed.into_iter().find(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
        });
        let id = seeding.id.clone();
        assert_eq!(seeding.name, "範例.bin");
        assert_eq!(seeding.total_size, content.len() as u64);
        assert_eq!(seeding.category, "測試/引擎");
        assert!(seeding.tags.contains("整合測試"));
        assert!(seeding.added_on.is_some() && seeding.completed_on.is_some());
        assert!(backend.categories().contains(&"測試".to_string()), "父分類也要建立");

        let files = backend.files(&id);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "範例.bin");
        assert_eq!(files[0].progress, 1.0);
        let details = backend.details(&id).unwrap();
        assert_eq!(details.piece_count, 12, "3 MiB ÷ 256 KiB");
        assert_eq!(details.pieces_have, 12);
        assert!(details.pieces.iter().all(|p| *p));

        // 單一檔案也可以設優先度（fork 補上的功能）。
        backend
            .execute(Command::SetFilePriority { id: id.clone(), files: vec![0], priority: DownloadPriority::High })
            .unwrap();
        wait_for("優先度生效", 10, || (backend.files(&id)[0].priority == DownloadPriority::High).then_some(()));

        // 強制重新檢查（fork 補上的功能）：在引擎不知情的情況下弄壞第一個分塊，重新檢查要發現。
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
            f.write_all(&[0u8; 1024]).unwrap();
            f.sync_all().unwrap();
        }
        backend.execute(Command::Recheck(vec![id.clone()])).unwrap();
        let damaged = wait_for("重新檢查後發現少了一個分塊", 30, || {
            snapshot(&backend, &id)
                .filter(|t| t.completed_size == (content.len() - 256 * 1024) as u64 && !t.state.is_checking())
        });
        assert_eq!(damaged.state, TorrentState::StalledDownloading, "少了一塊又沒有其他 peer：停滯（下載）");
        // 修好檔案再檢查一次，回到做種。
        std::fs::write(&file, &content).unwrap();
        backend.execute(Command::Recheck(vec![id.clone()])).unwrap();
        wait_for("修好後重新檢查回到做種", 30, || {
            snapshot(&backend, &id).filter(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
        });

        // 重新命名只改顯示名稱。
        backend.execute(Command::Rename { id: id.clone(), name: "改過的名字".into() }).unwrap();
        assert_eq!(snapshot(&backend, &id).unwrap().name, "改過的名字");

        // 停止／開始。
        backend.execute(Command::Stop(vec![id.clone()])).unwrap();
        wait_for("停止", 10, || snapshot(&backend, &id).filter(|t| t.state == TorrentState::StoppedUploading));
        backend.execute(Command::Start(vec![id.clone()])).unwrap();
        wait_for("重新開始做種", 20, || {
            snapshot(&backend, &id).filter(|t| t.state == TorrentState::StalledUploading)
        });

        // 全域限速與替代速率。
        backend.execute(Command::SetGlobalDownloadLimit(512 * 1024)).unwrap();
        backend.execute(Command::SetAltSpeed(true)).unwrap();
        let session = backend.poll(0).session;
        assert!(session.alt_speed_enabled);
        assert_eq!(session.download_limit, DEFAULT_ALT_LIMIT, "開著替代速率時顯示替代那一組");

        // 資料庫裡要有分類、標籤、重新命名與設定。
        {
            let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
            let meta = &store.load_all().unwrap()[id.as_str()];
            assert_eq!(meta.name_override.as_deref(), Some("改過的名字"));
            assert_eq!(meta.category, "測試/引擎");
            assert_eq!(store.setting::<u64>("download_limit"), Some(512 * 1024));
            assert_eq!(store.setting::<u8>("alt_speed_enabled"), Some(1));
        }

        // 移除（不刪檔案）：清單與資料庫都要清掉，檔案留著。
        let before = backend.poll(0).revision;
        backend.execute(Command::Remove { ids: vec![id.clone()], delete_files: false }).unwrap();
        wait_for("移除", 10, || backend.poll(before).removed.contains(&id).then_some(()));
        assert!(file.exists(), "沒有勾選刪除檔案時，檔案要留著");
        wait_for("資料庫移除", 5, || {
            let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
            (!store.load_all().unwrap().contains_key(id.as_str())).then_some(())
        });

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 回歸測試：同時新增兩個不同的 torrent，兩個都要加進去。
    /// librqbit 9.1 原本在開啟續傳保存時會給兩個新增配到同一個編號，第二個被誤判成「已經在清單裡」；
    /// 已在 rqbit fork 修正（crates/librqbit/src/session.rs 的 add_torrent）。
    #[test]
    fn concurrent_adds_get_distinct_ids() {
        let root = TempDir::new("engine-concurrent");
        let download_dir = root.0.join("dl");
        std::fs::create_dir_all(&download_dir).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

        let mut torrents = Vec::new();
        for (index, name) in ["一.bin", "二.bin"].iter().enumerate() {
            let file = download_dir.join(name);
            let content: Vec<u8> = (0..512 * 1024u32).map(|i| (i.wrapping_mul(97 + index as u32) >> 3) as u8).collect();
            std::fs::write(&file, &content).unwrap();
            let bytes = rt.block_on(async {
                let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
                let options =
                    librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
                librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
            });
            let path = root.0.join(format!("{index}.torrent"));
            std::fs::write(&path, &bytes).unwrap();
            torrents.push(path);
        }

        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir,
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        // 引擎還沒啟動完成就送出：兩個都會先排隊，啟動後同時加入（最容易撞號的情況）。
        for path in &torrents {
            backend
                .execute(Command::Add(AddRequest {
                    source: AddSource::File(path.display().to_string()),
                    save_path: String::new(),
                    category: String::new(),
                    tags: vec![],
                    stopped: false,
                    only_files: None,
                    share_limits: Default::default(),
                    content_layout: None,
                    stop_condition: None,
                    merge_trackers: crate::backend::MergeTrackers::Auto,
                }))
                .unwrap();
        }
        let names = wait_for("兩個都加入並完成檢查", 30, || {
            let delta = backend.poll(0);
            assert!(delta.errors.is_empty(), "不應該有錯誤：{:?}", delta.errors);
            let mut names: Vec<String> =
                delta.changed.iter().filter(|t| t.progress >= 1.0).map(|t| t.name.clone()).collect();
            names.sort();
            (names.len() == 2).then_some(names)
        });
        assert_eq!(names, vec!["一.bin", "二.bin"]);

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 佇列（App 層實作）：上限 1 個下載時只有排在最前面的在跑，其餘「佇列中」；
    /// 調整順序、強制開始、停止都會即時重新分配名額，設定也會存進資料庫。
    #[test]
    fn queue_limits_which_torrents_run() {
        let root = TempDir::new("engine-queue");
        let source_dir = root.0.join("source");
        let download_dir = root.0.join("dl");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::create_dir_all(&download_dir).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

        // 三個 torrent 的檔案都不在下載資料夾裡：檢查完會是「下載中」，但沒有 peer，所以停滯。
        let mut paths = Vec::new();
        for (index, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
            let file = source_dir.join(name);
            let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(31 + index as u32) >> 2) as u8).collect();
            std::fs::write(&file, &content).unwrap();
            let bytes = rt.block_on(async {
                let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
                let options =
                    librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(32 * 1024) };
                librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
            });
            let path = root.0.join(format!("{index}.torrent"));
            std::fs::write(&path, &bytes).unwrap();
            paths.push(path);
        }

        let _guard = rt.enter();
        let data_dir = root.0.join("data");
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir,
            data_dir: data_dir.clone(),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        assert_eq!(backend.queue_settings(), Some(QueueSettings::default()), "預設同 qBittorrent：佇列關閉");
        backend
            .execute(Command::SetQueueSettings(QueueSettings {
                enabled: true,
                max_downloads: Some(1),
                max_uploads: Some(1),
                max_active: Some(5),
            }))
            .unwrap();

        // 依序加入（等前一個出現再加下一個，佇列位置才是固定的順序）。
        let mut ids = Vec::new();
        for path in &paths {
            backend
                .execute(Command::Add(AddRequest {
                    source: AddSource::File(path.display().to_string()),
                    save_path: String::new(),
                    category: String::new(),
                    tags: vec![],
                    stopped: false,
                    only_files: None,
                    share_limits: Default::default(),
                    content_layout: None,
                    stop_condition: None,
                    merge_trackers: crate::backend::MergeTrackers::Auto,
                }))
                .unwrap();
            let id = wait_for("加入", 20, || {
                backend.poll(0).changed.into_iter().map(|t| t.id).find(|id| !ids.contains(id))
            });
            ids.push(id);
        }
        let state_of = |id: &TorrentId| snapshot(&backend, id).map(|t| (t.state, t.queue_position));
        let expect = |what: &str, wanted: [(TorrentState, Option<u32>); 3]| {
            wait_for(what, 20, || {
                let now: Vec<_> = ids.iter().map(&state_of).collect();
                (now == wanted.iter().map(|w| Some(*w)).collect::<Vec<_>>()).then_some(())
            })
        };
        use TorrentState::{
            ForcedDownloading as F, QueuedDownloading as Q, StalledDownloading as R, StoppedDownloading as S,
        };

        expect("只有第一個在跑", [(R, Some(0)), (Q, Some(1)), (Q, Some(2))]);

        // 把第三個移到最上面：它拿到名額，第一個改排隊。
        backend.execute(Command::QueueTop(vec![ids[2].clone()])).unwrap();
        expect("移到頂端", [(Q, Some(1)), (Q, Some(2)), (R, Some(0))]);

        // 強制開始不受限制、也不佔名額。
        backend.execute(Command::ForceStart(vec![ids[1].clone()])).unwrap();
        expect("強制開始", [(Q, Some(1)), (F, Some(2)), (R, Some(0))]);

        // 停止正在跑的那個：名額讓給下一個。
        backend.execute(Command::Stop(vec![ids[2].clone()])).unwrap();
        expect("停止後讓出名額", [(R, Some(1)), (F, Some(2)), (S, Some(0))]);

        // 關掉佇列：沒停止的都跑。
        backend
            .execute(Command::SetQueueSettings(QueueSettings { enabled: false, ..QueueSettings::default() }))
            .unwrap();
        wait_for("關閉佇列", 20, || {
            let now: Vec<_> = ids.iter().filter_map(&state_of).map(|s| s.0).collect();
            (now == vec![R, F, S]).then_some(())
        });

        // 設定與使用者的意圖都要存進資料庫。
        {
            let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
            assert_eq!(store.setting::<u8>("queue_enabled"), Some(0));
            assert_eq!(store.setting::<i64>("max_active_downloads"), Some(3));
            let all = store.load_all().unwrap();
            assert_eq!(all[ids[2].as_str()].user_stopped, Some(true));
            assert!(all[ids[1].as_str()].forced);
            assert_eq!(all[ids[2].as_str()].queue_position, Some(0));
        }

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 檔案優先度：一般／最高／不下載。要真的設進引擎（fork 的 update_file_priorities 與 only_files），
    /// 而且 librqbit 不保存優先度，重新啟動後要從資料庫讀回來再設定一次。
    #[test]
    fn listens_on_ipv4_without_ipv6() {
        assert_eq!(listen_addr(false, 6881), SocketAddr::from(([0, 0, 0, 0], 6881)));
        assert_eq!(listen_addr(true, 6881), SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 0], 6881)));
    }

    #[test]
    fn file_priorities_reach_the_engine_and_survive_restart() {
        let root = TempDir::new("engine-priority");
        let source = root.0.join("source").join("合集");
        let download_dir = root.0.join("dl");
        let data_dir = root.0.join("data");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::create_dir_all(&download_dir).unwrap();
        for (index, name) in ["一.bin", "二.bin", "三.bin"].iter().enumerate() {
            let content: Vec<u8> = (0..96 * 1024u32).map(|i| (i.wrapping_mul(13 + index as u32) >> 3) as u8).collect();
            std::fs::write(source.join(name), content).unwrap();
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(32 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合集.torrent");
        std::fs::write(&torrent_path, &bytes).unwrap();

        let config = |port| EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: data_dir.clone(),
            listen_port: Some(port),
            upnp: false,
            dht: false,
            lsd: false,
        };

        let guard = rt.enter();
        let backend = LibrqbitBackend::start(config(free_port()));
        wait_ready(&backend);
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let id = wait_for("加入", 20, || backend.poll(0).changed.into_iter().next().map(|t| t.id));
        let files = wait_for("檔案清單", 20, || Some(backend.files(&id)).filter(|f| f.len() == 3));

        // 新增前預覽：本機 .torrent 檔不用等網路。已經在清單裡的要說明，不能重複加入。
        drop(guard);
        let preview = rt.block_on(backend.preview(AddSource::File(torrent_path.display().to_string())));
        let guard = rt.enter();
        let error = preview.unwrap_err();
        assert!(error.what.contains("已經在清單裡"), "{error:?}");
        let index = |name: &str| files.iter().find(|f| f.path.ends_with(name)).unwrap().index;
        let (one, two, three) = (index("一.bin"), index("二.bin"), index("三.bin"));

        backend
            .execute(Command::SetFilePriority { id: id.clone(), files: vec![two], priority: DownloadPriority::Maximum })
            .unwrap();
        backend
            .execute(Command::SetFilePriority {
                id: id.clone(),
                files: vec![three],
                priority: DownloadPriority::Ignored,
            })
            .unwrap();

        let mut expected = vec![1u8; 3];
        expected[two] = 7;
        expected[three] = 0;
        let check = |backend: &LibrqbitBackend, what: &str| {
            wait_for(what, 20, || {
                // GUI 每秒輪詢一次；資料庫裡的優先度是在輪詢時補設定給引擎的。
                let _ = backend.poll(0);
                let (_, handle) = backend.handle(&id).ok()?;
                let only: HashSet<usize> = handle.only_files()?.into_iter().collect();
                let shown: Vec<DownloadPriority> = {
                    let mut f = backend.files(&id);
                    f.sort_by_key(|f| f.index);
                    f.into_iter().map(|f| f.priority).collect()
                };
                let mut want = vec![DownloadPriority::Normal; 3];
                want[two] = DownloadPriority::Maximum;
                want[three] = DownloadPriority::Ignored;
                (handle.file_priorities() == Some(expected.clone())
                    && only == HashSet::from([one, two])
                    && shown == want)
                    .then_some(())
            })
        };
        check(&backend, "優先度設進引擎");

        // 依順序下載、先下載首尾 piece：馬上設進引擎，列表的快照也看得到。
        backend.execute(Command::SetSequential { ids: vec![id.clone()], enabled: true }).unwrap();
        backend.execute(Command::SetFirstLastPiece { ids: vec![id.clone()], enabled: true }).unwrap();
        let piece_order = |backend: &LibrqbitBackend, what: &str| {
            wait_for(what, 20, || {
                let t = snapshot(backend, &id)?;
                let (_, handle) = backend.handle(&id).ok()?;
                (t.sequential
                    && t.first_last_piece
                    && handle.sequential_download()
                    && handle.first_last_piece_priority())
                .then_some(())
            })
        };
        piece_order(&backend, "依順序下載設進引擎");

        // 連線協定：預設只用 TCP；改成 TCP 和 μTP，下次啟動才生效（下面重新啟動時檢查）。
        assert_eq!(backend.peer_protocol(), Some(PeerProtocol::TcpOnly));
        backend.execute(Command::SetPeerProtocol(PeerProtocol::TcpAndUtp)).unwrap();
        assert_eq!(backend.encryption(), Some(EncryptionMode::Allow), "預設同 qBittorrent：允許加密");
        backend.execute(Command::SetEncryption(EncryptionMode::Require)).unwrap();

        // 「至少要下載一個檔案」。
        assert!(backend
            .execute(Command::SetFilePriority {
                id: id.clone(),
                files: vec![one, two],
                priority: DownloadPriority::Ignored
            })
            .is_err());

        // Tracker 分頁的編輯：新增、編輯、移除，馬上交給引擎（重新啟動後檢查還在）。
        let a = "udp://a.example.invalid:6969/announce".to_string();
        let b = "http://b.example.invalid/announce".to_string();
        let c = "https://c.example.invalid/announce".to_string();
        backend.execute(Command::AddTrackers { id: id.clone(), urls: vec![a.clone(), b.clone()] }).unwrap();
        assert!(backend
            .execute(Command::AddTrackers { id: id.clone(), urls: vec!["ftp://x/announce".into()] })
            .is_err());
        assert!(
            backend
                .execute(Command::EditTracker { id: id.clone(), old: b.clone(), new: a.clone() })
                .unwrap_err()
                .message()
                .contains("已經在清單裡"),
            "改成已經有的網址"
        );
        backend.execute(Command::EditTracker { id: id.clone(), old: b, new: c.clone() }).unwrap();
        backend.execute(Command::RemoveTrackers { id: id.clone(), urls: vec![a] }).unwrap();
        let engine_trackers = |backend: &LibrqbitBackend| -> Vec<String> {
            backend
                .handle(&id)
                .map(|(_, h)| h.trackers().iter().map(std::string::ToString::to_string).collect())
                .unwrap_or_default()
        };
        assert_eq!(engine_trackers(&backend), vec![c.clone()]);
        wait_for("Tracker 分頁顯示新的清單", 10, || {
            snapshot(&backend, &id)
                .filter(|t| t.trackers.iter().map(|e| e.url.clone()).collect::<Vec<_>>() == vec![c.clone()])
        });
        backend.execute(Command::ReannounceTrackers { id: id.clone(), urls: vec![c.clone()] }).unwrap();

        // 關掉引擎（同結束程式：backend.shutdown）、重新啟動：librqbit 從續傳狀態恢復 torrent，
        // 優先度由資料庫補回去。
        let was_stopped = snapshot(&backend, &id).unwrap().stopped;
        drop(guard);
        rt.block_on(backend.shutdown());
        let _ = backend.poll(0);
        let _ = backend.poll(0);
        assert!(
            backend
                .shared
                .engine
                .get()
                .unwrap()
                .session
                .with_torrents(|it| it.map(|(_, h)| h.is_paused()).collect::<Vec<_>>())
                .into_iter()
                .all(|p| p),
            "結束中不再排程：佇列不會把 stop() 暫停的 torrent 又開始"
        );
        drop(backend);
        let guard = rt.enter();
        let backend = LibrqbitBackend::start(config(free_port()));
        wait_ready(&backend);
        check(&backend, "重新啟動後優先度還在");
        wait_for(
            "重新啟動後「停止」的狀態跟結束前一樣（stop() 的暫停不算使用者停止）",
            20,
            || snapshot(&backend, &id).filter(|t| t.stopped == was_stopped),
        );
        wait_for("重新啟動後 tracker 清單是改過的", 20, || {
            (engine_trackers(&backend) == vec![c.clone()]).then_some(())
        });
        piece_order(&backend, "重新啟動後依順序下載還在");
        assert_eq!(backend.peer_protocol(), Some(PeerProtocol::TcpAndUtp), "連線協定的設定也要保存");
        assert_eq!(backend.encryption(), Some(EncryptionMode::Require), "加密模式的設定也要保存");

        drop(backend);
        drop(guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 分享限制（App 層，規則同 qBittorrent）：全域的分享率上限達到後開啟超級做種；個別設定的
    /// 動作優先於全域（停止、移除但保留檔案）；全域設定重新啟動後還在。不連網路。
    #[test]
    fn share_limits_act_like_qbittorrent() {
        let root = TempDir::new("share-limits");
        let download_dir = root.0.join("下載");
        let data_dir = root.0.join("資料");
        std::fs::create_dir_all(&download_dir).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let mut torrents = Vec::new();
        for (i, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
            let content: Vec<u8> =
                (0..512 * 1024u32).map(|n| (n.wrapping_mul(2_654_435_761 + i as u32) >> 11) as u8).collect();
            let file = download_dir.join(name);
            std::fs::write(&file, &content).unwrap();
            let bytes = rt.block_on(async {
                let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
                let options =
                    librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
                librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
            });
            let path = root.0.join(format!("{i}.torrent"));
            std::fs::write(&path, &bytes).unwrap();
            torrents.push((name.to_string(), path, file));
        }
        let config = |port| EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: data_dir.clone(),
            listen_port: Some(port),
            upnp: false,
            dht: false,
            lsd: false,
        };
        let guard = rt.enter();
        let backend = LibrqbitBackend::start(config(free_port()));
        wait_ready(&backend);
        assert_eq!(backend.global_share_limits(), Some(ShareLimits::GLOBAL_DEFAULT));
        for (_, path, _) in &torrents {
            backend
                .execute(Command::Add(AddRequest {
                    source: AddSource::File(path.display().to_string()),
                    save_path: download_dir.display().to_string(),
                    category: String::new(),
                    tags: vec![],
                    stopped: false,
                    only_files: None,
                    share_limits: Default::default(),
                    content_layout: None,
                    stop_condition: None,
                    merge_trackers: crate::backend::MergeTrackers::Auto,
                }))
                .unwrap();
        }
        let ids: Vec<TorrentId> = torrents
            .iter()
            .map(|(name, _, _)| {
                wait_for("檢查完成並開始做種", 30, || {
                    backend.poll(0).changed.into_iter().find(|t| &t.name == name && t.progress >= 1.0).map(|t| t.id)
                })
            })
            .collect();
        let (a, b, c) = (&ids[0], &ids[1], &ids[2]);
        // 沒有限制時什麼都不做；新的 torrent 每一項都是「預設」。
        let t = snapshot(&backend, a).unwrap();
        assert_eq!((t.share_limits, t.ratio_limit, t.super_seeding), (ShareLimits::default(), None, false));

        // 乙：自己的動作是停止；丙：移除（保留檔案）。分享率上限還是用全域的（目前不限制）。
        let own = |action| ShareLimits { action, ..ShareLimits::default() };
        backend.execute(Command::SetShareLimits { ids: vec![b.clone()], limits: own(ShareLimitAction::Stop) }).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!snapshot(&backend, b).unwrap().stopped, "全域不限制時，個別的動作不會觸發");

        let before = backend.poll(0).revision;
        let global = ShareLimits {
            ratio: Limit::Set(0.0),
            action: ShareLimitAction::EnableSuperSeeding,
            ..ShareLimits::GLOBAL_DEFAULT
        };
        backend
            .execute(Command::SetShareLimits { ids: vec![c.clone()], limits: own(ShareLimitAction::Remove) })
            .unwrap();
        backend.execute(Command::SetGlobalShareLimits(global)).unwrap();
        // 分享率 0 ≥ 上限 0：都達到了。
        let t = wait_for("甲開啟超級做種", 10, || snapshot(&backend, a).filter(|t| t.super_seeding));
        assert_eq!(t.ratio_limit, Some(0.0), "分享率上限欄顯示生效的值");
        assert!(!t.stopped);
        assert!(backend.handle(a).unwrap().1.super_seeding(), "引擎也要開啟");
        wait_for("乙停止", 10, || {
            snapshot(&backend, b).filter(|t| t.stopped && t.state == TorrentState::StoppedUploading)
        });
        wait_for("丙移除", 10, || backend.poll(before).removed.contains(c).then_some(()));
        assert!(torrents[2].2.exists(), "「移除 torrent」不刪除檔案");

        // 手動關掉超級做種：限制仍然達到，下一次檢查又會開啟（qBittorrent 每 10 秒檢查一次，也一樣）。
        backend.execute(Command::SetSuperSeeding { ids: vec![a.clone()], enabled: false }).unwrap();
        wait_for("又開啟超級做種", 10, || snapshot(&backend, a).filter(|t| t.super_seeding));

        // 分類的分享限制：甲在「影片/電影」，「影片」的動作是停止，其他（分享率上限 0）沿用全域。
        // 甲自己每一項都是「預設」，所以用分類的，分類沒設定的再往上找（同 qBittorrent）。
        backend.execute(Command::SetCategory { ids: vec![a.clone()], category: "影片/電影".into() }).unwrap();
        let movies = ShareLimits { action: ShareLimitAction::Stop, ..ShareLimits::default() };
        backend.execute(Command::SetCategoryShareLimits { category: "影片".into(), limits: movies }).unwrap();
        wait_for("甲依分類的設定停止", 10, || snapshot(&backend, a).filter(|t| t.stopped));
        assert!(backend.categories().contains(&"影片".to_string()));

        // 上傳名額交給 fork 的 choker（預設同 qBittorrent 20／4；0 等於不限制）。
        let engine_slots = |backend: &LibrqbitBackend| backend.shared.engine.get().unwrap().session.upload_slots();
        assert_eq!(engine_slots(&backend), (Some(20), Some(4)));
        backend.execute(Command::SetUploadSlots(UploadSlots { global: Some(8), per_torrent: Some(0) })).unwrap();
        assert_eq!(engine_slots(&backend), (Some(8), None));
        // 連線數上限（預設同 qBittorrent 500／100），馬上交給 fork。
        let engine_connections =
            |backend: &LibrqbitBackend| backend.shared.engine.get().unwrap().session.connection_limits();
        assert_eq!(engine_connections(&backend), (Some(500), Some(100)));
        backend
            .execute(Command::SetConnectionLimits(ConnectionLimits { global: Some(50), per_torrent: None }))
            .unwrap();
        assert_eq!(engine_connections(&backend), (Some(50), None));

        // 重新啟動：全域設定和個別設定都還在。
        let session = Arc::clone(&backend.shared.engine.get().unwrap().session);
        drop(guard);
        rt.block_on(session.stop());
        drop(session);
        drop(backend);
        let guard = rt.enter();
        let backend = LibrqbitBackend::start(config(free_port()));
        wait_ready(&backend);
        assert_eq!(backend.global_share_limits(), Some(global));
        assert_eq!(backend.upload_slots(), Some(UploadSlots { global: Some(8), per_torrent: None }));
        assert_eq!(backend.category_share_limits().unwrap().get("影片"), Some(&movies), "分類的設定也要保存");
        assert_eq!(engine_connections(&backend), (Some(50), None), "連線數上限也要保存");
        assert_eq!(engine_slots(&backend), (Some(8), None));
        let t = wait_for("重新啟動後的乙", 30, || snapshot(&backend, b));
        assert_eq!(t.share_limits, own(ShareLimitAction::Stop));
        assert!(t.stopped);
        let t = wait_for("重新啟動後的甲", 30, || snapshot(&backend, a).filter(|t| t.super_seeding));
        assert!(t.time_since_activity_secs.is_none(), "沒有 peer，從來沒有傳輸過");

        drop(backend);
        drop(guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// IP 過濾：過濾檔（.p2p）加上手動封鎖的 IP 交給引擎；狀態說明封鎖了幾個範圍。不連網路。
    #[test]
    fn ip_filter_reaches_the_engine() {
        let root = TempDir::new("ip-filter");
        let filter = root.0.join("過濾.p2p");
        std::fs::write(&filter, "# 註解\nSome:Org:10.0.0.0-10.0.0.255\n壞掉的一行\n").unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("下載"),
            data_dir: root.0.join("資料"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        assert_eq!(backend.ip_filter(), Some(IpFilterSettings::default()), "預設關閉");
        let blocked = |ip: &str| backend.shared.engine.get().unwrap().session.blocklist.load().has(ip.parse().unwrap());

        let bad = IpFilterSettings { enabled: false, path: String::new(), banned: vec!["不是位址".into()] };
        assert!(backend.execute(Command::SetIpFilter(bad)).unwrap_err().message().contains("不是正確的 IP"));

        // 手動封鎖的 IP 不受開關影響（同 qBittorrent）。
        let settings =
            IpFilterSettings { enabled: false, path: filter.display().to_string(), banned: vec!["203.0.113.7".into()] };
        backend.execute(Command::SetIpFilter(settings.clone())).unwrap();
        wait_for("手動封鎖", 10, || blocked("203.0.113.7").then_some(()));
        assert!(!blocked("10.0.0.5"), "過濾檔沒有啟用");

        backend.execute(Command::SetIpFilter(IpFilterSettings { enabled: true, ..settings })).unwrap();
        wait_for("過濾檔生效", 10, || blocked("10.0.0.5").then_some(()));
        assert!(blocked("::ffff:10.0.0.9"), "IPv4 對應的 IPv6 位址也擋");
        assert!(blocked("203.0.113.7"));
        assert_eq!(backend.ip_filter_status().as_deref(), Some("已封鎖 1 個範圍，1 行格式不對而略過"));

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 自動加到新下載的 tracker（qBittorrent「選項 → BitTorrent」）：設定裡的清單，加上從網址
    /// （本機的 HTTP 伺服器）下載的清單，都加到之後新增的 torrent。不連外部網路。
    #[test]
    fn auto_trackers_are_added_to_new_downloads() {
        use std::io::{Read, Write};
        let root = TempDir::new("auto-trackers");
        let download_dir = root.0.join("下載");
        let data_dir = root.0.join("資料");
        std::fs::create_dir_all(&download_dir).unwrap();
        // 本機的 tracker 清單網址。
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let list_url = format!("http://{}/trackers.txt", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = "udp://from-url.example:6969/announce\n\nhttp://a.example/announce\n";
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });

        let content: Vec<u8> = (0..256 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as u8).collect();
        let file = download_dir.join("清單測試.bin");
        std::fs::write(&file, &content).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("清單測試.torrent");
        std::fs::write(&torrent_path, &bytes).unwrap();

        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: data_dir.clone(),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        assert_eq!(backend.auto_trackers(), Some(AutoTrackers::default()), "預設關閉（同 qBittorrent）");
        let auto = AutoTrackers {
            enabled: true,
            list: "http://a.example/announce\n\n  udp://b.example:1337/announce  \n".into(),
            from_url_enabled: true,
            url: list_url,
        };
        backend.execute(Command::SetAutoTrackers(auto.clone())).unwrap();
        wait_for("下載 tracker 清單", 15, || data_dir.join(TRACKERS_FROM_URL_FILE).exists().then_some(()));
        wait_for("清單生效", 5, || (!backend.shared.lock().trackers_from_url.is_empty()).then_some(()));
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: download_dir.display().to_string(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let t = wait_for("新增", 30, || backend.poll(0).changed.into_iter().find(|t| t.name == "清單測試.bin"));
        let mut urls: Vec<String> = t.trackers.iter().map(|e| e.url.clone()).collect();
        urls.sort();
        assert_eq!(
            urls,
            vec!["http://a.example/announce", "udp://b.example:1337/announce", "udp://from-url.example:6969/announce"],
            "設定的清單與網址下載的清單都加上，重複的只加一次"
        );
        assert_eq!(backend.auto_trackers(), Some(auto));

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 搬移儲存位置（fork 的 move_storage），以及新增時的「儲存到」：
    /// GUI 的新增對話框一定會填下載資料夾，多檔案的 torrent 仍要放在自己的子資料夾裡，不能散開。
    #[test]
    fn add_with_save_path_and_move_storage() {
        let root = TempDir::new("engine-move");
        let download_dir = root.0.join("下載");
        let other_dir = root.0.join("另一個硬碟");
        let content = download_dir.join("合集");
        std::fs::create_dir_all(content.join("子資料夾")).unwrap();
        std::fs::write(content.join("一.bin"), vec![7u8; 70 * 1024]).unwrap();
        std::fs::write(content.join("子資料夾").join("二.bin"), vec![9u8; 50 * 1024]).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
            librqbit::create_torrent(&content, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合集.torrent");
        std::fs::write(&torrent_path, &bytes).unwrap();

        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);

        // 和新增對話框一樣，「儲存到」填的是下載資料夾。
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: download_dir.display().to_string(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let seeding = wait_for("找到現有的檔案並做種", 30, || {
            backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
        });
        let id = seeding.id.clone();
        assert_eq!(seeding.save_path, download_dir.display().to_string(), "儲存路徑不含內容資料夾");
        assert!(!download_dir.join("一.bin").exists(), "多檔案的 torrent 不能散在下載資料夾裡");

        // 相對路徑直接拒絕。
        let error =
            backend.execute(Command::Move { ids: vec![id.clone()], save_path: "相對/路徑".into() }).unwrap_err();
        assert!(error.message().contains('請'));

        backend.execute(Command::Move { ids: vec![id.clone()], save_path: other_dir.display().to_string() }).unwrap();
        let moved = wait_for("搬移完成並繼續做種", 30, || {
            snapshot(&backend, &id)
                .filter(|t| t.save_path == other_dir.display().to_string() && t.state == TorrentState::StalledUploading)
        });
        assert!(moved.error_message.is_empty());
        assert!(other_dir.join("合集").join("一.bin").exists());
        assert!(other_dir.join("合集").join("子資料夾").join("二.bin").exists());
        assert!(!content.exists(), "原本的內容資料夾搬空後要刪掉");
        assert!(download_dir.exists(), "下載資料夾本身要留著");

        // 目的地已經有同名檔案：不搬，並說明原因。
        let third = root.0.join("第三個");
        std::fs::create_dir_all(third.join("合集")).unwrap();
        std::fs::write(third.join("合集").join("一.bin"), b"user").unwrap();
        backend.execute(Command::Move { ids: vec![id.clone()], save_path: third.display().to_string() }).unwrap();
        let error = wait_for("搬移失敗的訊息", 30, || backend.poll(0).errors.into_iter().next());
        assert!(error.what.contains("同名"), "{error:?}");
        wait_for("失敗後原地繼續做種", 30, || {
            snapshot(&backend, &id)
                .filter(|t| t.save_path == other_dir.display().to_string() && t.state == TorrentState::StalledUploading)
        });
        assert_eq!(std::fs::read(third.join("合集").join("一.bin")).unwrap(), b"user", "不能覆蓋使用者的檔案");

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 連網測試：從真的 swarm 下載公開 torrent 的一部分（預設略過）。
    /// `QBT_ONLINE_TORRENT=/路徑/x.torrent cargo test --release online_public_torrent -- --ignored --nocapture`
    /// 可以再加 `QBT_GEOIP_GZ=/路徑/dbip-country-lite.mmdb.gz` 一起查 peer 的國家。
    /// UPnP 關閉（不動路由器）；DHT 開啟，跟一般使用一樣找 peer。下載到 50 MiB 就停並刪除檔案。
    #[test]
    #[ignore = "需要網路，用 QBT_ONLINE_TORRENT 指定 .torrent"]
    fn online_public_torrent() {
        let Ok(torrent) = std::env::var("QBT_ONLINE_TORRENT") else {
            panic!("請用 QBT_ONLINE_TORRENT 指定 .torrent")
        };
        let geoip = std::env::var("QBT_GEOIP_GZ").ok().map(|p| {
            let raw = crate::geoip::gunzip(&std::fs::read(p).unwrap()).unwrap();
            crate::geoip::GeoIpDatabase::load(raw).unwrap()
        });
        let root = TempDir::new("engine-online");
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("dl"),
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: true,
            lsd: false,
        });
        wait_ready(&backend);
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let started = Instant::now();
        let target = 50 * 1024 * 1024;
        let mut last_print = Instant::now();
        let t = wait_for("下載到 50 MiB", 600, || {
            let delta = backend.poll(0);
            if let Some(error) = delta.errors.first() {
                panic!("{error:?}");
            }
            let t = delta.changed.into_iter().next()?;
            if last_print.elapsed() > Duration::from_secs(5) {
                last_print = Instant::now();
                println!(
                    "{:>5.1}s {:?} {:.1} MiB 下載 {:.1} KiB/s 種子 {} ({:?}) 下載者 {} ({:?})",
                    started.elapsed().as_secs_f64(),
                    t.state,
                    t.completed_size as f64 / 1048576.0,
                    t.download_rate as f64 / 1024.0,
                    t.seeds_connected,
                    t.seeds_total,
                    t.leechers_connected,
                    t.leechers_total
                );
            }
            (t.completed_size >= target).then_some(t)
        });
        let elapsed = started.elapsed();
        println!(
            "名稱 {}，{:.1} MiB／{:?}，平均 {:.1} MiB/s",
            t.name,
            t.completed_size as f64 / 1048576.0,
            elapsed,
            t.completed_size as f64 / 1048576.0 / elapsed.as_secs_f64()
        );
        for tr in &t.trackers {
            println!(
                "tracker {} {:?} 種子 {:?} 下載者 {:?} 完成 {:?} 訊息「{}」",
                tr.url, tr.state, tr.num_seeds, tr.num_leeches, tr.num_downloaded, tr.message
            );
        }
        let peers = backend.peers(&t.id);
        println!("peer {} 個", peers.len());
        for p in peers.iter().take(12) {
            let country = geoip.as_ref().and_then(|db| db.lookup(p.ip.parse().ok()?)).unwrap_or_default();
            println!(
                "  {:<40} {:<4} {:<6} {:<12} {:<24} 進度 {:?} 相關性 {:?} ↓{} 國家 {}",
                p.ip,
                p.connection,
                p.flags,
                p.flags_description.lines().next().unwrap_or(""),
                p.client,
                p.progress,
                p.relevance,
                p.download_rate,
                country
            );
        }
        assert!(!peers.is_empty());
        assert!(peers.iter().any(|p| p.progress.is_some_and(|v| v > 0.99)), "應該有完整的種子");
        assert!(peers.iter().all(|p| !p.flags.is_empty()));
        if let Some(db) = &geoip {
            let resolved = peers.iter().filter(|p| p.ip.parse().ok().and_then(|ip| db.lookup(ip)).is_some()).count();
            println!("查得到國家的 peer：{resolved}／{}", peers.len());
        }
        let session = backend.poll(0).session;
        println!("外部 IP {:?}，可用空間 {:?}", session.external_ip, session.free_space);
        assert!(session.free_space.is_some());

        // 個別限速：設 512 KiB/s，量 15 秒的平均。
        backend.execute(Command::SetDownloadLimit { ids: vec![t.id.clone()], limit: 512 * 1024 }).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        // 用實際收到的位元組數量（不是驗證完成的 piece：限速時頻寬分散到很多 peer，各自的 piece
        // 都只完成一部分，完成量會落後）。
        let before = snapshot(&backend, &t.id).unwrap().total_downloaded;
        std::thread::sleep(Duration::from_secs(15));
        let after = snapshot(&backend, &t.id).unwrap().total_downloaded;
        let rate = (after - before) as f64 / 15.0 / 1024.0;
        println!("限速 512 KiB/s 時的平均：{rate:.1} KiB/s");
        assert!(rate < 512.0 * 1.25, "限速沒有生效：{rate:.1} KiB/s");
        assert!(rate > 512.0 * 0.6, "限速太嚴：{rate:.1} KiB/s");

        // 強制重新宣告：tracker 的下次宣告時間要重新開始算。
        backend.execute(Command::Reannounce(vec![t.id.clone()])).unwrap();
        std::thread::sleep(Duration::from_secs(5));
        let again = snapshot(&backend, &t.id).unwrap();
        for tr in &again.trackers {
            println!(
                "重新宣告後 tracker {} {:?} 種子 {:?} 下載者 {:?} 下次 {:?} 秒 訊息「{}」",
                tr.url, tr.state, tr.num_seeds, tr.num_leeches, tr.next_announce_secs, tr.message
            );
        }

        let before = backend.poll(0).revision;
        backend.execute(Command::Remove { ids: vec![t.id.clone()], delete_files: true }).unwrap();
        wait_for("移除", 30, || backend.poll(before).removed.contains(&t.id).then_some(()));
        wait_for("刪除下載的檔案", 30, || {
            (!root.0.join("dl").join("debian-13.8.0-amd64-netinst.iso").exists() || !t.name.starts_with("debian"))
                .then_some(())
        });
        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(5));
    }

    /// 指定的埠被占用：引擎不啟動，說明原因（不換埠，使用者指定的就照用）。
    #[test]
    fn occupied_port_reports_why() {
        let root = TempDir::new("engine-occupied");
        let blocker = std::net::TcpListener::bind("[::]:0").unwrap();
        let port = blocker.local_addr().unwrap().port();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("dl"),
            data_dir: root.0.join("data"),
            listen_port: Some(port),
            upnp: false,
            dht: false,
            lsd: false,
        });
        let error = wait_for("啟動失敗的訊息", 20, || backend.poll(0).errors.into_iter().next());
        assert_eq!(error.what, "BT 引擎無法啟動");
        assert!(error.how.contains(&port.to_string()), "{error:?}");
        assert!(!backend.is_ready());
        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 隨機挑的埠被占用時換一個再試。
    #[test]
    fn random_port_retries_when_taken() {
        let root = TempDir::new("engine-retry");
        let blocker = std::net::TcpListener::bind("[::]:0").unwrap();
        let taken = blocker.local_addr().unwrap().port();
        let free = free_port();
        let config = EngineConfig {
            download_dir: root.0.join("dl"),
            data_dir: root.0.join("data"),
            listen_port: None,
            upnp: false,
            dht: false,
            lsd: false,
        };
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let mut picked = 0;
        let net = effective_connection(&config, &ConnectionSettings::default());
        let result = rt.block_on(create_session_retrying(
            &config,
            &net,
            Default::default(),
            taken,
            RANDOM_PORT_ATTEMPTS,
            || {
                picked += 1;
                free
            },
            PeerProtocol::default(),
            EncryptionMode::default(),
        ));
        let (session, port) = result.expect("第二個埠可以用");
        assert_eq!((port, picked), (free, 1));
        assert_eq!(session.listen_addr().map(|a| a.port()), Some(free));
        rt.block_on(session.stop());
        // 只試一次（使用者指定的埠）：直接失敗。
        let once = rt.block_on(create_session_retrying(
            &config,
            &net,
            Default::default(),
            taken,
            1,
            || unreachable!(),
            PeerProtocol::default(),
            EncryptionMode::default(),
        ));
        assert!(once.is_err());
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// Tracker 狀態與 scrape（fork 補上的）：本機假的 HTTP tracker，一個正常、一個拒絕。
    /// Tracker 分頁要顯示狀態與訊息，列表括號裡的 swarm 數量來自 scrape。
    #[test]
    fn tracker_status_comes_from_announce_and_scrape() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let root = TempDir::new("engine-tracker");
        let download_dir = root.0.join("dl");
        std::fs::create_dir_all(&download_dir).unwrap();
        let file = download_dir.join("資料.bin");
        std::fs::write(&file, vec![5u8; 48 * 1024]).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let port = listener.local_addr().unwrap().port();
        let ok = format!("http://127.0.0.1:{port}/announce");
        let fail = format!("http://127.0.0.1:{port}/fail/announce");

        let torrent = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options = librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec![ok.clone(), fail.clone()],
                piece_length: Some(16 * 1024),
            };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap()
        });
        let info_hash = torrent.info_hash().0;
        let torrent_path = root.0.join("資料.torrent");
        std::fs::write(&torrent_path, torrent.as_bytes().unwrap()).unwrap();

        // 假 tracker：/announce 成功（5 種子 3 下載者），/scrape 回 6／42／4，/fail/announce 拒絕。
        rt.spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).to_string();
                    let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let body: Vec<u8> = if path.starts_with("/fail/") {
                        b"d14:failure reason11:not allowede".to_vec()
                    } else if path.starts_with("/scrape") {
                        let mut b = b"d5:filesd20:".to_vec();
                        b.extend_from_slice(&info_hash);
                        b.extend_from_slice(b"d8:completei6e10:downloadedi42e10:incompletei4eeee");
                        b
                    } else {
                        b"d8:completei5e10:incompletei3e8:intervali1800e5:peers0:e".to_vec()
                    };
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });

        let _guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir,
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();

        let t = wait_for("tracker 回報完成", 30, || {
            backend.poll(0).changed.into_iter().find(|t| {
                t.trackers.len() == 2
                    && t.trackers.iter().any(|e| e.url == ok && e.num_downloaded == Some(42))
                    && t.trackers.iter().any(|e| e.url == fail && e.state == TrackerState::TrackerError)
            })
        });
        let ok_entry = t.trackers.iter().find(|e| e.url == ok).unwrap();
        assert_eq!(ok_entry.state, TrackerState::Working);
        assert_eq!((ok_entry.num_seeds, ok_entry.num_leeches, ok_entry.num_peers), (Some(6), Some(4), Some(0)));
        assert!(ok_entry.next_announce_secs.is_some_and(|s| s > 0));
        let fail_entry = t.trackers.iter().find(|e| e.url == fail).unwrap();
        assert_eq!(fail_entry.message, "not allowed");
        assert_eq!((t.seeds_total, t.leechers_total), (Some(6), Some(4)), "swarm 數量取最大值");
        assert_eq!(t.current_tracker, ok);
        // qBittorrent 的宣告狀態旗標（AnnounceStatus）也要看得出有 tracker 回報錯誤。
        use crate::model::torrent::AnnounceStatus;
        assert!(AnnounceStatus::from_trackers(&t.trackers).contains(AnnounceStatus::HAS_TRACKER_ERROR));

        drop(backend);
        drop(_guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 協定加密（fork 補上的 MSE/PE）：qbt-rs 設成「要求加密」，從一個也要求加密的 librqbit 做種端下載。
    /// 雙方都不接受明文，下載得完就表示設定真的傳進了引擎，資料也真的走加密連線。
    /// 做種端的位址由本機的假 tracker 提供（不連外部網路）。
    #[test]
    fn required_encryption_downloads_from_encrypted_seeder() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let root = TempDir::new("engine-encryption");
        let seed_dir = root.0.join("seed");
        let download_dir = root.0.join("dl");
        let data_dir = root.0.join("data");
        std::fs::create_dir_all(&seed_dir).unwrap();
        std::fs::create_dir_all(&download_dir).unwrap();
        let file = seed_dir.join("加密.bin");
        let content: Vec<u8> = (0..200 * 1024u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 9) as u8).collect();
        std::fs::write(&file, &content).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let tracker = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let tracker_url = format!("http://127.0.0.1:{}/announce", tracker.local_addr().unwrap().port());

        let (torrent_bytes, seeder) = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options = librqbit::CreateTorrentOptions {
                name: None,
                trackers: vec![tracker_url.clone()],
                piece_length: Some(16 * 1024),
            };
            let bytes = librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap();
            let seeder = Session::new_with_opts(
                seed_dir.clone(),
                SessionOptions {
                    dht: None,
                    persistence: None,
                    listen: Some(ListenerOptions {
                        mode: ListenerMode::TcpOnly,
                        listen_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
                        ..ListenerOptions::default()
                    }),
                    connect: Some(librqbit::ConnectionOptions {
                        encryption: librqbit::EncryptionPolicy::Required,
                        ..librqbit::ConnectionOptions::default()
                    }),
                    disable_local_service_discovery: true,
                    disable_trackers: true,
                    ..SessionOptions::default()
                },
            )
            .await
            .unwrap();
            let handle = seeder
                .add_torrent(
                    AddTorrent::from_bytes(bytes.clone()),
                    Some(AddTorrentOptions { overwrite: true, disable_trackers: true, ..AddTorrentOptions::default() }),
                )
                .await
                .unwrap()
                .into_handle()
                .unwrap();
            handle.wait_until_completed().await.unwrap();
            (bytes, seeder)
        });
        let seeder_port = seeder.listen_addr().unwrap().port();

        // 假 tracker：回傳做種端的位址（compact 格式：4 bytes IP + 2 bytes 埠）。間隔 30 分鐘，
        // 所以宣告次數會增加只可能是「強制重新宣告」。
        let announces = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&announces);
        rt.spawn(async move {
            loop {
                let Ok((mut stream, _)) = tracker.accept().await else { return };
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let _ = stream.read(&mut buf).await;
                    let mut body = b"d8:intervali1800e5:peers6:".to_vec();
                    body.extend_from_slice(&[127, 0, 0, 1]);
                    body.extend_from_slice(&seeder_port.to_be_bytes());
                    body.push(b'e');
                    let head =
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });

        // 和使用者在設定頁選「要求加密」一樣：先寫進資料庫，啟動時讀取。
        MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap().set_setting("encryption", "require").unwrap();
        let torrent_path = root.0.join("加密.torrent");
        std::fs::write(&torrent_path, &torrent_bytes).unwrap();

        let guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: download_dir.clone(),
            data_dir,
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        assert_eq!(backend.encryption(), Some(EncryptionMode::Require));
        // 順便測「完成時重新檢查」（qBittorrent 進階設定）：下載完先檢查一次才算完成。
        let downloads = backend.download_settings().unwrap();
        assert!(!downloads.recheck_on_completion, "同 qBittorrent 預設關閉");
        backend
            .execute(Command::SetDownloadSettings(DownloadSettings { recheck_on_completion: true, ..downloads }))
            .unwrap();
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: true,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        // 個別下載限速（小於一個 16 KiB 區塊也要能下載，fork 的 Limits 分次取得額度）。
        let id = wait_for("torrent 出現", 20, || backend.poll(0).changed.into_iter().next()).id;
        backend.execute(Command::SetDownloadLimit { ids: vec![id.clone()], limit: 12 * 1024 }).unwrap();
        backend.execute(Command::Start(vec![id.clone()])).unwrap();
        // 下載中的 peer：加密（E）、我方感興趣（D 或 d）、對方是做種者（進度 100%、相關性 > 0）。
        let peer = wait_for("peer 的旗標與進度", 30, || {
            backend.peers(&id).into_iter().find(|p| p.flags.contains('E') && p.progress.is_some())
        });
        assert_eq!(peer.progress, Some(1.0), "{peer:?}");
        assert!(peer.flags.split(' ').any(|f| f == "D" || f == "d"), "{peer:?}");
        assert!(peer.flags_description.contains("E = "), "{peer:?}");
        assert!(peer.relevance.is_some_and(|r| r > 0.0), "{peer:?}");
        let limited = wait_for("限速生效", 10, || {
            backend.poll(0).changed.into_iter().find(|t| t.download_limit == 12 * 1024)
        });
        assert!(limited.progress < 1.0, "200 KiB 在 12 KiB/s 下不可能這麼快下載完");
        backend.execute(Command::SetDownloadLimit { ids: vec![id.clone()], limit: 0 }).unwrap();
        wait_for("經由加密連線下載完成", 60, || {
            backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.total_downloaded > 0)
        });
        assert_eq!(std::fs::read(download_dir.join("加密.bin")).unwrap(), content, "下載的內容要完全一樣");
        wait_for("完成時重新檢查", 20, || {
            crate::log::messages(None).into_iter().find(|m| m.text.contains("依設定重新檢查「加密.bin」"))
        });
        let done = wait_for("檢查完才記完成時間", 30, || {
            backend.poll(0);
            let t = backend.shared.lock().snapshots.get(&id.0).map(|(t, _)| t.clone())?;
            (t.completed_on.is_some() && !t.state.is_checking()).then_some(t)
        });
        assert_eq!(done.progress, 1.0, "檢查後仍然是完整的");
        assert!(backend.shared.lock().runtime.values().all(|r| !r.unchecked), "只檢查一次");
        backend.execute(Command::SetUploadLimit { ids: vec![id.clone()], limit: 50 * 1024 }).unwrap();

        // 強制重新宣告：tracker 立刻又收到一次宣告。
        let before = announces.load(std::sync::atomic::Ordering::SeqCst);
        assert!(before >= 1);
        backend.execute(Command::Reannounce(vec![id.clone()])).unwrap();
        wait_for("重新宣告", 20, || (announces.load(std::sync::atomic::Ordering::SeqCst) > before).then_some(()));

        drop(backend);
        // 累計下載量與個別限速存在資料庫裡（librqbit 每次開始都從 0 算，也不保存限速）。
        let saved = MetadataStore::open(&root.0.join("data").join("qbt-rs.sqlite")).unwrap().load_all().unwrap();
        let meta = &saved[id.as_str()];
        assert!(meta.total_downloaded >= content.len() as u64, "{meta:?}");
        assert_eq!((meta.download_limit, meta.upload_limit), (0, 50 * 1024));
        drop(guard);
        rt.block_on(seeder.stop());
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 一個純 BitTorrent v2（BEP 52）torrent：單一檔案、小於一個 piece，所以不需要 piece layers，
    /// 檔案的 pieces root 就是唯一一個 piece 的雜湊值。`broken` 時把 piece 改小，檔案就比 piece
    /// 大，卻沒有 piece layers（不完整的 torrent）。
    fn v2_torrent(name: &str, data: &[u8], broken: bool) -> Vec<u8> {
        use librqbit::merkle::{merkle_root, num_leafs, sha256, BLOCK_SIZE, ZERO};
        let leaves: Vec<_> = data.chunks(BLOCK_SIZE as usize).map(sha256).collect();
        let root = merkle_root(&leaves, num_leafs(leaves.len() as u64), ZERO);
        let piece_length = if broken { 16 * 1024 } else { 64 * 1024 };
        let bstr = |b: &[u8]| {
            let mut v = format!("{}:", b.len()).into_bytes();
            v.extend_from_slice(b);
            v
        };
        let mut info = b"d9:file treed".to_vec();
        info.extend_from_slice(&bstr(name.as_bytes()));
        info.extend_from_slice(format!("d0:d6:lengthi{}e11:pieces root", data.len()).as_bytes());
        info.extend_from_slice(&bstr(&root));
        info.extend_from_slice(b"eee12:meta versioni2e4:name");
        info.extend_from_slice(&bstr(name.as_bytes()));
        info.extend_from_slice(format!("12:piece lengthi{piece_length}ee").as_bytes());
        let mut torrent = b"d4:info".to_vec();
        torrent.extend_from_slice(&info);
        torrent.push(b'e');
        torrent
    }

    /// 純 v2 torrent：已經在磁碟上的檔案通過 v2（SHA-256 merkle）檢查，直接是完成狀態；
    /// 一般分頁只有 v2 雜湊值。缺少 piece layers 的 torrent 要有看得懂的錯誤。
    #[test]
    fn v2_only_torrent_is_checked_and_shows_its_hash() {
        let root = TempDir::new("engine-v2");
        let download_dir = root.0.join("dl");
        std::fs::create_dir_all(&download_dir).unwrap();
        let content: Vec<u8> = (0..40_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::write(download_dir.join("v2 測試.bin"), &content).unwrap();
        let torrent = v2_torrent("v2 測試.bin", &content, false);
        let parsed = librqbit::torrent_from_bytes(&torrent).unwrap();
        let v2_hash = parsed.info_hash_v2.unwrap().as_string();
        let torrent_path = root.0.join("v2.torrent");
        std::fs::write(&torrent_path, &torrent).unwrap();
        let broken_path = root.0.join("v2-broken.torrent");
        std::fs::write(&broken_path, v2_torrent("大檔.bin", &content, true)).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir,
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let add = |path: &std::path::Path| {
            backend.execute(Command::Add(AddRequest {
                source: AddSource::File(path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
        };
        add(&torrent_path).unwrap();
        let done = wait_for("v2 檢查完成", 30, || backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0));
        assert_eq!(done.info_hash_v2.as_deref(), Some(v2_hash.as_str()));
        assert_eq!(done.info_hash_v1, None, "純 v2 torrent 沒有 v1 雜湊值");
        assert_eq!(done.total_downloaded, 0, "檔案本來就在，不必下載");

        // 錯誤從背景工作回報，用 poll 的錯誤清單看。
        add(&broken_path).unwrap();
        let error = wait_for("缺少 piece layers 的錯誤", 20, || backend.poll(0).errors.into_iter().next());
        assert!(error.what.contains("piece layers"), "{error:?}");
        assert!(error.how.contains(".torrent"), "{error:?}");

        drop(backend);
        drop(guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    #[test]
    fn v2_add_errors_are_explained() {
        let magnet = v2_add_error("magnet link didn't contain a BTv1 infohash").unwrap();
        assert!(magnet.what.contains("v2"));
        let layers =
            v2_add_error(&format!("{}: v2 piece_layers missing entry", librqbit::V2_PIECE_LAYERS_MISSING)).unwrap();
        assert!(layers.what.contains("piece layers"));
        assert!(v2_add_error("connection refused").is_none());
    }

    #[test]
    fn peer_flags_follow_qbittorrent() {
        let flags = librqbit::PeerFlags {
            interesting: true,
            remote_choked: false,
            remote_interested: true,
            choked: false,
            incoming: true,
            rc4_encrypted: true,
            from_pex: true,
            ..Default::default()
        };
        let (text, description) = peer_flags(&flags, true);
        assert_eq!(text, "D U I X E P");
        assert_eq!(description.lines().count(), 6);
        assert!(description.starts_with("D = "));
        // 對方 choke 我方、雙方都不感興趣。
        let idle = librqbit::PeerFlags { remote_choked: true, ..Default::default() };
        assert_eq!(peer_flags(&idle, false).0, "?");
        let waiting = librqbit::PeerFlags {
            interesting: true,
            remote_choked: true,
            plaintext_encrypted: true,
            from_dht: true,
            ..Default::default()
        };
        assert_eq!(peer_flags(&waiting, false).0, "d ? H e");
        // 對方想下載、我方用 optimistic slot 傳給它；被 choke 的顯示 u。
        let optimistic = librqbit::PeerFlags {
            remote_interested: true,
            optimistic: true,
            remote_choked: true,
            ..Default::default()
        };
        assert_eq!(peer_flags(&optimistic, false).0, "U O");
        let choked =
            librqbit::PeerFlags { remote_interested: true, choked: true, remote_choked: true, ..Default::default() };
        assert_eq!(peer_flags(&choked, false).0, "u");
    }

    #[test]
    fn web_seed_errors_are_explained() {
        assert!(friendly_web_seed_error("HTTP 404 Not Found").contains("HTTP 404"));
        assert!(friendly_web_seed_error("HTTP 503 Service Unavailable").contains("暫時無法使用"));
        assert!(friendly_web_seed_error("HTTP 403 Forbidden").contains("拒絕"));
        assert!(friendly_web_seed_error("the server does not support range requests").contains("不支援分段下載"));
        assert!(friendly_web_seed_error("piece 3: i am probably a bogus peer. dying.").contains("不符"));
        assert!(friendly_web_seed_error("the server did not respond in time").contains("沒有回應"));
        assert!(friendly_web_seed_error("request failed: error sending request").contains("連不上"));
        // 不會把英文原文直接給使用者看。
        assert!(!friendly_web_seed_error("something else entirely").is_ascii());
    }

    /// HTTP 來源（BEP 19）：沒有任何使用者，只從本機的 HTTP 伺服器下載。
    #[test]
    fn downloads_from_web_seed() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let root = TempDir::new("engine-web-seed");
        let www = root.0.join("www");
        let download_dir = root.0.join("dl");
        std::fs::create_dir_all(&www).unwrap();
        std::fs::create_dir_all(&download_dir).unwrap();
        let file = www.join("網頁種子.bin");
        let content: Vec<u8> = (0..150 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        std::fs::write(&file, &content).unwrap();

        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let server = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let base = format!("http://127.0.0.1:{}/", server.local_addr().unwrap().port());
        // 只支援 Range 的迷你 HTTP 伺服器（一個連線一個請求）。
        let served = content.clone();
        rt.spawn(async move {
            loop {
                let Ok((mut stream, _)) = server.accept().await else { return };
                let data = served.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut buf = [0u8; 1024];
                    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&buf[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&head).to_lowercase();
                    let expected = "get /%e7%b6%b2%e9%a0%81%e7%a8%ae%e5%ad%90.bin ";
                    let range = head.lines().find_map(|l| {
                        let (a, b) = l.strip_prefix("range: bytes=")?.split_once('-')?;
                        Some((a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?))
                    });
                    let response = match range {
                        Some((a, b)) if head.starts_with(expected) && b < data.len() => {
                            let mut r = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                b - a + 1
                            )
                            .into_bytes();
                            r.extend_from_slice(&data[a..=b]);
                            r
                        }
                        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    };
                    let _ = stream.write_all(&response).await;
                });
            }
        });

        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        // 在最外層字典加上 "url-list"（指向資料夾，引擎會補上檔名）。
        let mut torrent = format!("d8:url-list{}:{base}", base.len()).into_bytes();
        torrent.extend_from_slice(&bytes[1..]);
        let torrent_path = root.0.join("網頁種子.torrent");
        std::fs::write(&torrent_path, &torrent).unwrap();

        let guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: download_dir.clone(),
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let done = wait_for("從 HTTP 來源下載完成", 60, || {
            backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.total_downloaded > 0)
        });
        assert_eq!(std::fs::read(download_dir.join("網頁種子.bin")).unwrap(), content, "下載的內容要完全一樣");

        let seeds = backend.web_seeds(&done.id);
        assert_eq!(seeds.len(), 1);
        assert_eq!(seeds[0].url, base);
        assert!(seeds[0].downloaded >= content.len() as u64, "{seeds:?}");
        assert_ne!(seeds[0].state, WebSeedState::Error, "{seeds:?}");
        assert!(seeds[0].message.is_empty());

        // 手動移除與新增（torrent 執行中新增的來源馬上開始工作：連不上就顯示錯誤）。
        let dead = "http://127.0.0.1:1/沒有這台/".to_string();
        let dead = crate::backend::parse_web_seed_url(&dead).unwrap();
        backend.execute(Command::RemoveWebSeeds { id: done.id.clone(), urls: vec![base] }).unwrap();
        backend.execute(Command::AddWebSeeds { id: done.id.clone(), urls: vec![dead.clone()] }).unwrap();
        let seeds = backend.web_seeds(&done.id);
        assert_eq!(seeds.iter().map(|s| s.url.clone()).collect::<Vec<_>>(), vec![dead.clone()]);
        drop(backend);

        // 重新啟動：torrent 檔裡的 url-list 又會出現，要換回使用者改過的清單。
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir,
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_for("重新啟動後套用 HTTP 來源清單", 30, || {
            backend.poll(0);
            let urls: Vec<String> = backend.web_seeds(&done.id).into_iter().map(|s| s.url).collect();
            (urls == vec![dead.clone()]).then_some(())
        });

        drop(backend);
        drop(guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }

    /// 新增前選檔案：預覽 .torrent 的檔案清單（不會加入），再只勾兩個檔案新增。
    #[test]
    fn preview_and_add_only_selected_files() {
        let root = TempDir::new("engine-preview");
        let source = root.0.join("source").join("合輯");
        std::fs::create_dir_all(&source).unwrap();
        for (i, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
            std::fs::write(source.join(name), vec![i as u8 + 1; 40 * 1024]).unwrap();
        }
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let torrent_path = root.0.join("合輯.torrent");
        std::fs::write(&torrent_path, &bytes).unwrap();

        let guard = rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join("dl"),
            data_dir: root.0.join("data"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        drop(guard);
        let preview = rt.block_on(backend.preview(AddSource::File(torrent_path.display().to_string()))).unwrap();
        let guard = rt.enter();
        assert_eq!(preview.name, "合輯");
        assert_eq!(preview.files.len(), 3);
        assert_eq!(preview.total_size(), 3 * 40 * 1024);
        assert!(backend.poll(0).changed.is_empty(), "預覽不能把 torrent 加進清單");

        let index = |name: &str| preview.files.iter().find(|f| f.path.ends_with(name)).unwrap().index;
        let keep = vec![index("甲.bin"), index("丙.bin")];
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(torrent_path.display().to_string()),
                save_path: String::new(),
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: Some(keep.clone()),
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            }))
            .unwrap();
        let id = wait_for("加入", 20, || backend.poll(0).changed.into_iter().next().map(|t| t.id));
        let (_, handle) = wait_for("引擎有這個 torrent", 20, || backend.handle(&id).ok());
        let only: HashSet<usize> = wait_for("only_files", 20, || handle.only_files()).into_iter().collect();
        assert_eq!(only, keep.iter().copied().collect());
        let files = wait_for("檔案清單", 20, || Some(backend.files(&id)).filter(|f| f.len() == 3));
        let skipped = files.iter().find(|f| f.path.ends_with("乙.bin")).unwrap();
        assert_eq!(skipped.priority, DownloadPriority::Ignored);

        drop(backend);
        drop(guard);
        rt.shutdown_timeout(Duration::from_secs(2));
    }
}
