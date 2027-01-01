/*
 * qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * `TorrentBackend`：GUI 存取引擎的唯一介面。
 * 方法取自 qBittorrent 兩個抽象介面中 GUI 實際用到的子集：
 *   src/base/bittorrent/torrent.h  （Torrent：start/stop/forceRecheck/setCategory/addTag…）
 *   src/base/bittorrent/session.h  （Session：addTorrent/removeTorrent/categories/tags/
 *                                    globalDownloadSpeedLimit/increaseTorrentsQueuePos…）
 *
 * 原始檔版權聲明：
 *   Bittorrent Client using Qt and libtorrent.
 *   Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
 *   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
 *   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
 *
 * Rust 介面設計：qbt-rs 作者，2026。
 */

pub mod category_paths;
pub mod disk;
pub mod engine;
pub mod mock;
pub mod queue;
pub mod rate;
pub mod store;
pub mod trackers;

use std::fmt;

use librqbit::TrackerList;

pub use crate::model::share_limits::ShareLimits;
pub use crate::model::speed_schedule::{ScheduleDays, SpeedSchedule};
pub use crate::net::{ProxyKind, ProxySettings};
pub use queue::QueueSettings;

/// 協定加密（MSE/PE），對應 qBittorrent「BitTorrent → 加密模式」，預設同 qBittorrent 的「允許加密」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EncryptionMode {
    /// 連出去先試加密，對方不支援就改用明文；連進來的兩種都接受。
    #[default]
    Allow,
    /// 只接受加密連線。
    Require,
    /// 只用明文。
    Disable,
}

impl EncryptionMode {
    pub const ALL: [EncryptionMode; 3] = [EncryptionMode::Allow, EncryptionMode::Require, EncryptionMode::Disable];

    pub fn label(self) -> &'static str {
        match self {
            EncryptionMode::Allow => "允許加密",
            EncryptionMode::Require => "要求加密",
            EncryptionMode::Disable => "停用加密",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            EncryptionMode::Allow => "allow",
            EncryptionMode::Require => "require",
            EncryptionMode::Disable => "disable",
        }
    }

    pub fn from_key(key: &str) -> Option<EncryptionMode> {
        EncryptionMode::ALL.into_iter().find(|m| m.key() == key)
    }
}

/// 和 peer 連線用的協定，對應 qBittorrent「連線 → 對等連線協定」。
///
/// 預設同 qBittorrent（TCP 和 μTP）。2027-01-02 以前只用 TCP：那時 fork 的 μTP 會弄亂資料流，修正與實測見
/// docs/progress.md 的「μTP 實測」。沒有選過的人跟著預設，選過的不變（資料庫只在使用者改設定時才存）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeerProtocol {
    TcpOnly,
    #[default]
    TcpAndUtp,
}

impl PeerProtocol {
    pub fn label(self) -> &'static str {
        match self {
            PeerProtocol::TcpOnly => "只用 TCP",
            PeerProtocol::TcpAndUtp => "TCP 和 μTP",
        }
    }

    /// 存進資料庫的值。
    pub fn key(self) -> &'static str {
        match self {
            PeerProtocol::TcpOnly => "tcp",
            PeerProtocol::TcpAndUtp => "tcp_utp",
        }
    }

    pub fn from_key(key: &str) -> Option<PeerProtocol> {
        match key {
            "tcp" => Some(PeerProtocol::TcpOnly),
            "tcp_utp" => Some(PeerProtocol::TcpAndUtp),
            _ => None,
        }
    }
}

use crate::model::{
    DownloadPriority, FileEntry, PeerInfo, SessionStats, TorrentDetails, TorrentId, TorrentSnapshot, WebSeedEntry,
};

/// 後端的版本號：每次資料有變動就遞增。GUI 記住上次看到的版本，
/// 下一次 [`TorrentBackend::poll`] 只會拿到之後有變動的 torrent（每秒 Tick 只更新有變動的資料）。
pub type Revision = u64;

/// 一次輪詢的結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Delta {
    /// 這次輪詢之後的版本號，下次輪詢帶回來。
    pub revision: Revision,
    /// 新增或內容有變動的 torrent（完整快照）。
    pub changed: Vec<TorrentSnapshot>,
    /// 已移除的 torrent。
    pub removed: Vec<TorrentId>,
    pub session: SessionStats,
    /// 分類或標籤清單是否有變動（有變動時 GUI 再去重新讀取）。
    pub labels_changed: bool,
    /// 上次輪詢之後，非同步執行的指令發生的錯誤（例如新增失敗）。GUI 顯示最後一筆。
    pub errors: Vec<BackendError>,
    /// 手動加入時發現已經在清單裡、要問使用者是否合併 tracker 的 torrent（qBittorrent
    /// `GUIAddTorrentManager` 的「Torrent 已經存在」詢問）。
    pub duplicates: Vec<DuplicateTorrent>,
}

/// 加入重複的 torrent 時，要不要把新來源的 tracker 與 web seed 合併到清單裡的那一個
/// （qBittorrent `MergeTrackersEnabled`、`GUI/ConfirmActions/MergeTrackers`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeTrackers {
    /// 照設定，不問（監視資料夾、RSS 等自動加入）。
    #[default]
    Auto,
    /// 手動加入：設定要詢問時先問使用者，否則照設定。
    Ask,
    /// 合併（使用者回答「是」）。
    Yes,
}

/// 手動加入了已經在清單裡的 torrent，等使用者決定要不要合併 tracker。
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateTorrent {
    /// 清單裡那一個的名稱。
    pub name: String,
    /// 私人 torrent 不能合併，只告知使用者。
    pub private: bool,
    /// 詢問框預設的答案（同 qBittorrent：「合併 tracker」設定開著時預設「是」）。
    pub merge_default: bool,
    /// 原本的新增參數；回答「是」時用 `MergeTrackers::Yes` 再送一次。
    pub request: AddRequest,
}

/// 新增 torrent 的來源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddSource {
    /// 磁力連結或 .torrent 的網址。
    Url(String),
    /// 本機的 .torrent 檔路徑。
    File(String),
    /// 已經讀進來的 .torrent 檔內容（監視的資料夾：讀完就刪檔，不能等引擎啟動後再讀）。
    Bytes { name: String, data: Vec<u8> },
}

/// 連線與 BitTorrent 的設定（qBittorrent「選項 → 連線」「BitTorrent」），下次啟動才生效（同
/// qBittorrent：librqbit 的監聽、DHT、LSD 都在建立 session 時決定；qBittorrent 的 PeX 也要重新啟動）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionSettings {
    /// 監聽埠；`None` 是還沒決定（第一次啟動時隨機挑一個並記住，同 qBittorrent 的 -1）。
    pub port: Option<u16>,
    /// 用 UPnP／NAT-PMP 在路由器上轉送連接埠（qBittorrent 預設開啟）。
    pub port_forwarding: bool,
    pub dht: bool,
    /// Peer 交換（PeX）。
    pub pex: bool,
    /// 區域網路的 peer 探索（LSD）。
    pub lsd: bool,
    /// 同時檢查幾個 torrent（qBittorrent `MaxActiveCheckingTorrents`，預設 1）。
    pub max_checking: u32,
    /// 匿名模式（qBittorrent「啟用匿名模式」，預設關閉；同 libtorrent 的 anonymous_mode）。
    pub anonymous: bool,
    /// Proxy 伺服器（BitTorrent 的部分下次啟動生效；RSS 與一般用途馬上生效）。
    pub proxy: ProxySettings,
}

impl Default for ConnectionSettings {
    fn default() -> Self {
        ConnectionSettings {
            port: None,
            port_forwarding: true,
            dht: true,
            pex: true,
            lsd: true,
            max_checking: 1,
            anonymous: false,
            proxy: ProxySettings::default(),
        }
    }
}

/// 最多幾個 peer 連線（`None` 不限制），預設同 qBittorrent：全部 500、每個 torrent 100。馬上生效；
/// 調低時已經連上的不會斷線，新的連線等數量低於上限才建立。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnectionLimits {
    pub global: Option<u32>,
    pub per_torrent: Option<u32>,
}

impl Default for ConnectionLimits {
    fn default() -> Self {
        ConnectionLimits { global: Some(500), per_torrent: Some(100) }
    }
}

/// 自動加到新下載的 tracker（qBittorrent「選項 → BitTorrent」的「自動新增這些 tracker 到新的下載」與
/// 「自動從網址新增 tracker 到新的下載」）。馬上生效，只影響之後新增的 torrent；私人 torrent 不加。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoTrackers {
    pub enabled: bool,
    /// 一行一個網址；空行分隔層級（同 qBittorrent）。
    pub list: String,
    pub from_url_enabled: bool,
    /// tracker 清單的網址，每 24 小時重新下載一次。
    pub url: String,
}

impl AutoTrackers {
    /// 要加的 tracker。`from_url` 是從網址下載到的清單，層級接在設定的清單之後。
    pub fn trackers(&self, from_url: &TrackerList) -> TrackerList {
        let mut out = if self.enabled { trackers::parse(&self.list) } else { TrackerList::default() };
        if self.from_url_enabled {
            out.append(from_url.clone());
        }
        out
    }
}

/// IP 過濾（qBittorrent「選項 → 連線 → IP 過濾」與「手動封鎖的 IP 位址」）。馬上生效，已經連上的
/// 符合的 peer 會斷線。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpFilterSettings {
    pub enabled: bool,
    /// .dat、.p2p 或 .p2b 檔的路徑。
    pub path: String,
    /// 手動封鎖的 IP（不受「啟用」影響，同 qBittorrent）。
    pub banned: Vec<String>,
}

/// 加入後是否刪除 .torrent 檔（qBittorrent `TorrentFileGuard::AutoDeleteMode`，數字是存檔用的值）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TorrentFileDelete {
    #[default]
    Never,
    /// 成功加入後刪除。
    IfAdded,
    /// 取消加入的也刪除。
    Always,
}

impl TorrentFileDelete {
    pub fn to_code(self) -> u8 {
        match self {
            TorrentFileDelete::Never => 0,
            TorrentFileDelete::IfAdded => 1,
            TorrentFileDelete::Always => 2,
        }
    }

    pub fn from_code(code: u8) -> Self {
        match code {
            1 => TorrentFileDelete::IfAdded,
            2 => TorrentFileDelete::Always,
            _ => TorrentFileDelete::Never,
        }
    }
}

/// 統計（qBittorrent「檢視 → 統計」的 StatsDialog）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    /// 歷來的上傳、下載量（跨重新啟動累加；qBittorrent 的 AlltimeUL／AlltimeDL）。
    pub all_time_upload: u64,
    pub all_time_download: u64,
    /// 這次執行浪費的量：重複收到的區塊與沒通過雜湊檢查的分塊（qBittorrent 的 totalWasted）。
    pub session_waste: u64,
    pub connected_peers: u32,
    /// 正在宣告的 tracker 數（qBittorrent 的 queuedTrackerAnnounces）。
    pub queued_tracker_announces: u32,
    pub disk: DiskStatistics,
}

/// 效能統計：磁碟有多忙（qBittorrent 的 `CacheStatus` 與 `diskReadQueue`／`diskWriteQueue`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskStatistics {
    /// 收到、還在記憶體裡的資料，以及其中已經可以寫入的。
    pub buffered_bytes: u64,
    pub queued_bytes: u64,
    /// 正在等磁碟的使用者：等讀出來才能上傳的、等寫進去才能繼續收的。
    pub peers_waiting_to_read: u32,
    pub peers_waiting_to_write: u32,
    /// 還在排隊的讀寫工作。
    pub queued_jobs: u32,
    /// 一個工作平均花多久（微秒），不含排隊與完整檢查。
    pub average_job_micros: u64,
    /// 從要送出區塊到讀好花多久（微秒）。
    pub request_latency_micros: u64,
}

impl DiskStatistics {
    /// 「超載」：連線中的使用者有幾成在等磁碟（qBittorrent `StatsDialog::update`）。
    pub fn overload(waiting: u32, connected: u32) -> f64 {
        if connected == 0 {
            0.0
        } else {
            (f64::from(waiting) * 100.0 / f64::from(connected)).min(100.0)
        }
    }
}

/// 檢查 tracker 網址：要是 http://、https:// 或 udp://（引擎支援的三種，同 libtorrent 一般用的），
/// UDP 要有連接埠。回傳正規化後的網址。
pub fn parse_tracker_url(text: &str) -> Result<reqwest::Url, BackendError> {
    let text = text.trim();
    let bad = || {
        BackendError::new(
            format!("「{text}」不是正確的 tracker 網址"),
            "請輸入 http://、https:// 或 udp:// 開頭的完整網址，例如 udp://tracker.example.org:6969/announce",
        )
    };
    let url = reqwest::Url::parse(text).map_err(|_| bad())?;
    match url.scheme() {
        "http" | "https" if url.host().is_some() => Ok(url),
        "udp" if url.host().is_some() && url.port().is_some() => Ok(url),
        _ => Err(bad()),
    }
}

/// 解析「IP:連接埠」（qBittorrent `PeerAddress::parse`）：IPv6 要加中括號，例如 `[2001:db8::1]:6881`；
/// 連接埠是 1～65535。格式不對時回傳 `None`。
pub fn parse_peer_address(text: &str) -> Option<std::net::SocketAddr> {
    use std::net::{IpAddr, SocketAddr};
    let text = text.trim();
    let (ip, port) = if let Some(rest) = text.strip_prefix('[') {
        let (ip, port) = rest.split_once("]:")?;
        (ip.parse::<std::net::Ipv6Addr>().ok().map(IpAddr::V6)?, port)
    } else {
        let (ip, port) = text.split_once(':')?;
        if port.contains(':') {
            return None;
        }
        (ip.parse::<std::net::Ipv4Addr>().ok().map(IpAddr::V4)?, port)
    };
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    Some(SocketAddr::new(ip, port))
}

/// 下載設定（qBittorrent「選項 → 下載」的一部分）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadSettings {
    /// 預設儲存路徑。
    pub save_path: String,
    /// 未完成的 torrent 放在另一個路徑，完成後搬到儲存路徑（qBittorrent `TempPathEnabled`）。
    pub use_download_path: bool,
    pub download_path: String,
    /// 加入後先不開始（qBittorrent `AddTorrentStopped`）。
    pub add_stopped: bool,
    /// 預設的內容配置與停止條件（qBittorrent `TorrentContentLayout`、`TorrentStopCondition`）。
    pub content_layout: ContentLayout,
    pub stop_condition: StopCondition,
    /// 開啟 .torrent 檔或連結時顯示新增對話框（qBittorrent `AddNewTorrentDialog/Enabled`）。
    pub show_add_dialog: bool,
    pub delete_torrent_file: TorrentFileDelete,
    /// 排除的檔名（萬用字元，一行一個；qBittorrent `ExcludedFileNames`）。
    pub excluded_enabled: bool,
    pub excluded_names: Vec<String>,
    /// 沒有副檔名的檔案也不下載（qBittorrent `ExcludeFilesWithoutExtension`）。
    pub exclude_no_extension: bool,
    /// 加入時、完成時執行的外部程式（qBittorrent `AutoRun`）。
    pub run_on_added_enabled: bool,
    pub run_on_added: String,
    pub run_on_finished_enabled: bool,
    pub run_on_finished: String,
    /// 自動從這些資料夾加入 torrent（qBittorrent `TorrentFilesWatcher`）。
    pub watched_folders: Vec<crate::watch::WatchedFolder>,
    /// 下載完成時寄電子郵件通知（qBittorrent `MailNotification`）。
    pub mail: crate::mail::MailSettings,
    /// 為所有檔案預先配置磁碟空間（qBittorrent `Preallocation`）：開始下載時就占好整個檔案的空間，
    /// 不是收到資料才變大。下次 torrent 開始或選取檔案時生效。
    pub preallocate: bool,
    /// 未完成的檔案加上 .!qB 副檔名（qBittorrent `AddExtensionToIncompleteFiles`），馬上生效。
    pub append_extension: bool,
    /// 不下載的檔案放在 .unwanted 資料夾（qBittorrent `UseUnwantedFolder`），馬上生效。
    pub unwanted_folder: bool,
    /// 合併 tracker 到已存在的 torrent（qBittorrent `MergeTrackersEnabled`，預設關閉）。
    pub merge_trackers: bool,
    /// 手動加入重複的 torrent 時詢問是否合併（qBittorrent `GUI/ConfirmActions/MergeTrackers`，
    /// 預設開啟；只有「顯示新增對話框」開著時才有作用，同 qBittorrent 設定頁）。
    pub confirm_merge_trackers: bool,
    /// 下載完成時重新檢查一次（qBittorrent「進階 → 完成時重新檢查 torrent」，預設關閉）。
    pub recheck_on_completion: bool,
    /// 向同一層的所有 tracker 宣告（qBittorrent「進階 → 總是向同一層的所有 tracker 宣告」，預設關閉）。
    pub announce_all_trackers: bool,
    /// 向每一層宣告（qBittorrent「進階 → 總是向所有層級宣告」，預設開啟）。
    pub announce_all_tiers: bool,
    /// 自動 torrent 管理與分類的路徑。
    pub auto: category_paths::AutoManagement,
    /// .torrent 檔大小上限，MiB（qBittorrent `BitTorrent/TorrentFileSizeLimit`，預設 100 MiB）。
    pub torrent_file_size_limit_mib: u64,
}

/// .torrent 檔大小上限的預設值（qBittorrent `Preferences::getTorrentFileSizeLimit`：100 MiB）。
pub const DEFAULT_TORRENT_FILE_SIZE_LIMIT_MIB: u64 = 100;

impl DownloadSettings {
    /// 預設值；`save_path` 是作業系統的下載資料夾，未完成的路徑同 qBittorrent 是它底下的 temp。
    pub fn with_save_path(save_path: &str) -> Self {
        DownloadSettings {
            save_path: save_path.to_string(),
            use_download_path: false,
            download_path: std::path::Path::new(save_path).join("temp").display().to_string(),
            add_stopped: false,
            content_layout: ContentLayout::Original,
            stop_condition: StopCondition::None,
            show_add_dialog: true,
            delete_torrent_file: TorrentFileDelete::Never,
            excluded_enabled: false,
            excluded_names: Vec::new(),
            exclude_no_extension: false,
            run_on_added_enabled: false,
            run_on_added: String::new(),
            run_on_finished_enabled: false,
            run_on_finished: String::new(),
            watched_folders: Vec::new(),
            mail: crate::mail::MailSettings::default(),
            preallocate: false,
            append_extension: false,
            unwanted_folder: false,
            merge_trackers: false,
            confirm_merge_trackers: true,
            recheck_on_completion: false,
            announce_all_trackers: false,
            announce_all_tiers: true,
            auto: category_paths::AutoManagement::default(),
            torrent_file_size_limit_mib: DEFAULT_TORRENT_FILE_SIZE_LIMIT_MIB,
        }
    }

    /// .torrent 檔大小上限（位元組）。
    pub fn torrent_file_size_limit(&self) -> u64 {
        self.torrent_file_size_limit_mib.max(1).saturating_mul(1024 * 1024)
    }

    /// 給引擎的磁碟選項。
    pub fn announce_rules(&self) -> librqbit::AnnounceRules {
        librqbit::AnnounceRules { all_trackers: self.announce_all_trackers, all_tiers: self.announce_all_tiers }
    }

    pub fn disk_options(&self) -> librqbit::storage::DiskOptions {
        librqbit::storage::DiskOptions {
            append_extension: self.append_extension,
            unwanted_folder: self.unwanted_folder,
            preallocate: self.preallocate,
        }
    }
}

/// 速度設定（qBittorrent「選項 → 速度」）。速率是 bytes/s，0 表示不限制。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeedSettings {
    pub download: u64,
    pub upload: u64,
    pub alt_download: u64,
    pub alt_upload: u64,
    /// 依排程自動切換替代速率限制。
    pub scheduler: bool,
    pub schedule: SpeedSchedule,
    /// 全域速率限制也套用到 μTP 與區域網路的使用者（qBittorrent 預設都開啟）。
    pub limit_utp: bool,
    pub limit_lan: bool,
}

impl Default for SpeedSettings {
    fn default() -> Self {
        SpeedSettings {
            download: 0,
            upload: 0,
            alt_download: 10 * 1024,
            alt_upload: 10 * 1024,
            scheduler: false,
            schedule: SpeedSchedule::default(),
            limit_utp: true,
            limit_lan: true,
        }
    }
}

/// 同時上傳給幾個 peer（`None` 不限制），預設同 qBittorrent：全部 20、每個 torrent 4。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadSlots {
    pub global: Option<u32>,
    pub per_torrent: Option<u32>,
}

impl Default for UploadSlots {
    fn default() -> Self {
        UploadSlots { global: Some(20), per_torrent: Some(4) }
    }
}

/// 新增 torrent 的參數（對應 `AddTorrentParams` 的常用欄位）。
#[derive(Clone, Debug, PartialEq)]
pub struct AddRequest {
    pub source: AddSource,
    /// 儲存路徑；空字串表示用預設路徑，相對路徑接在它後面。
    pub save_path: String,
    /// 自動管理（由分類決定路徑，不看 `save_path`）；`None` 照設定（qBittorrent `useAutoTMM`）。
    pub auto_managed: Option<bool>,
    pub category: String,
    pub tags: Vec<String>,
    /// 加入後不要自動開始。
    pub stopped: bool,
    /// 只下載這些檔案（`preview` 回傳的檔案編號）；`None` 表示全部下載。
    pub only_files: Option<Vec<usize>>,
    /// 分享限制（qBittorrent `AddTorrentParams::shareLimits`）；預設每一項都用全域設定。
    pub share_limits: ShareLimits,
    /// 內容配置與停止條件；`None` 用設定裡的預設值（qBittorrent `AddTorrentParams` 的同名欄位）。
    pub content_layout: Option<ContentLayout>,
    pub stop_condition: Option<StopCondition>,
    /// 已經在清單裡時要不要合併 tracker。
    pub merge_trackers: MergeTrackers,
}

/// 新增時順便設定的其他項目（qBittorrent `AddTorrentParams` 的其餘欄位；介面上沒有，WebUI API 有）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddExtras {
    /// 顯示的名稱；`None` 用 torrent 自己的。
    pub name: Option<String>,
    pub sequential: bool,
    pub first_last_piece: bool,
    /// 強制開始。
    pub forced: bool,
    /// bytes/s；0 是不限。
    pub download_limit: u64,
    pub upload_limit: u64,
}

/// torrent 的內容配置（qBittorrent `TorrentContentLayout`）：檔案要不要放在自己的資料夾裡。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ContentLayout {
    /// 照 torrent 原本的（多檔案的有資料夾）。
    #[default]
    Original,
    /// 一定建立資料夾（單一檔案的用檔名去掉副檔名）。
    Subfolder,
    /// 不建立資料夾（多檔案的直接放在儲存路徑）。
    NoSubfolder,
}

impl ContentLayout {
    pub const ALL: [ContentLayout; 3] = [ContentLayout::Original, ContentLayout::Subfolder, ContentLayout::NoSubfolder];

    pub fn label(self) -> &'static str {
        match self {
            ContentLayout::Original => "原始",
            ContentLayout::Subfolder => "建立子資料夾",
            ContentLayout::NoSubfolder => "不建立子資料夾",
        }
    }

    pub fn to_code(self) -> u8 {
        ContentLayout::ALL.iter().position(|l| *l == self).unwrap_or(0) as u8
    }

    pub fn from_code(code: u8) -> Self {
        ContentLayout::ALL.get(code as usize).copied().unwrap_or_default()
    }
}

impl std::fmt::Display for ContentLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 停止條件（qBittorrent `Torrent::StopCondition`）：加入並開始後，什麼時候自動停止。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StopCondition {
    #[default]
    None,
    /// 收到 metadata（磁力連結）後停止。已經有 metadata 的 torrent 等於加入後不要開始。
    MetadataReceived,
    /// 第一次檢查完檔案後停止。
    FilesChecked,
}

impl StopCondition {
    pub const ALL: [StopCondition; 3] =
        [StopCondition::None, StopCondition::MetadataReceived, StopCondition::FilesChecked];

    pub fn label(self) -> &'static str {
        match self {
            StopCondition::None => "無",
            StopCondition::MetadataReceived => "收到 metadata 時",
            StopCondition::FilesChecked => "檔案檢查完成時",
        }
    }

    pub fn to_code(self) -> u8 {
        StopCondition::ALL.iter().position(|c| *c == self).unwrap_or(0) as u8
    }

    pub fn from_code(code: u8) -> Self {
        StopCondition::ALL.get(code as usize).copied().unwrap_or_default()
    }
}

impl std::fmt::Display for StopCondition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 新增前預覽的一個檔案。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFile {
    /// 檔案編號（新增時 `AddRequest::only_files` 用）。
    pub index: usize,
    /// torrent 內的相對路徑，以 `/` 分隔。
    pub path: String,
    pub size: u64,
}

/// 新增前預覽的 torrent 內容（新增對話框的檔案清單，對應 qBittorrent 的「新增 torrent」對話框）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TorrentPreview {
    pub name: String,
    pub files: Vec<PreviewFile>,
}

impl TorrentPreview {
    pub fn total_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

/// 只等它做完、沒有結果的背景工作（`shutdown`、`flush`）。
pub type DoneFuture = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

/// `preview` 的結果：GUI 用 `Task::perform` 在背景執行，不會卡住畫面。
pub type PreviewFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<TorrentPreview, BackendError>> + Send>>;

/// GUI 對後端下的指令。
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Start(Vec<TorrentId>),
    Stop(Vec<TorrentId>),
    /// 強制開始（不受佇列限制）。
    ForceStart(Vec<TorrentId>),
    Remove {
        ids: Vec<TorrentId>,
        delete_files: bool,
    },
    /// 強制重新檢查。
    Recheck(Vec<TorrentId>),
    /// 強制重新宣告。
    Reannounce(Vec<TorrentId>),
    /// 新增 HTTP 來源（web seed，BEP 19）；網址要先經過 [`parse_web_seed_url`]。
    AddWebSeeds {
        id: TorrentId,
        urls: Vec<String>,
    },
    /// 移除 HTTP 來源。
    RemoveWebSeeds {
        id: TorrentId,
        urls: Vec<String>,
    },
    Rename {
        id: TorrentId,
        name: String,
    },
    /// 設定分類；空字串表示取消分類。
    SetCategory {
        ids: Vec<TorrentId>,
        category: String,
    },
    AddTags {
        ids: Vec<TorrentId>,
        tags: Vec<String>,
    },
    RemoveTags {
        ids: Vec<TorrentId>,
        tags: Vec<String>,
    },
    /// 搬移儲存位置。
    Move {
        ids: Vec<TorrentId>,
        save_path: String,
    },
    /// 匯出 .torrent 檔到資料夾（qBittorrent `TransferListWidget::exportTorrent`）：檔名是 torrent 名稱，
    /// 已經有同名的檔案就加「 (1)」「 (2)」…；內容是目前的 tracker 與 web seed。
    ExportTorrents {
        ids: Vec<TorrentId>,
        folder: String,
    },
    /// 個別下載限速（bytes/s）；0 表示不限。
    SetDownloadLimit {
        ids: Vec<TorrentId>,
        limit: u64,
    },
    /// 個別上傳限速（bytes/s）；0 表示不限。
    SetUploadLimit {
        ids: Vec<TorrentId>,
        limit: u64,
    },
    /// 依順序下載（qBittorrent `setSequentialDownload`）。
    SetSequential {
        ids: Vec<TorrentId>,
        enabled: bool,
    },
    /// 先下載首尾 piece（qBittorrent `setFirstLastPiecePriority`）。
    SetFirstLastPiece {
        ids: Vec<TorrentId>,
        enabled: bool,
    },
    /// 超級做種（qBittorrent `setSuperSeeding`）。
    SetSuperSeeding {
        ids: Vec<TorrentId>,
        enabled: bool,
    },
    /// 個別分享限制（qBittorrent `Torrent::setShareLimits`）；「預設」的項目用全域設定。
    SetShareLimits {
        ids: Vec<TorrentId>,
        limits: ShareLimits,
    },
    SetFilePriority {
        id: TorrentId,
        files: Vec<usize>,
        priority: DownloadPriority,
    },
    QueueTop(Vec<TorrentId>),
    QueueUp(Vec<TorrentId>),
    QueueDown(Vec<TorrentId>),
    QueueBottom(Vec<TorrentId>),
    Add(AddRequest),
    AddWith(AddRequest, AddExtras),
    RemoveCategory(String),
    /// 只建立標籤，不套用到 torrent（側欄標籤選單的「新增標籤…」）。
    CreateTag(String),
    /// 移除標籤，也從所有 torrent 上拿掉。
    RemoveTag(String),
    /// 全域下載限速（bytes/s）；0 表示不限。
    SetGlobalDownloadLimit(u64),
    /// 全域上傳限速（bytes/s）；0 表示不限。
    SetGlobalUploadLimit(u64),
    /// 切換替代速度限制。
    SetAltSpeed(bool),
    /// 佇列設定。
    SetQueueSettings(QueueSettings),
    /// 全域分享限制（qBittorrent「選項 → BitTorrent → 做種限制」）。
    SetGlobalShareLimits(ShareLimits),
    /// 分類的分享限制（qBittorrent「編輯分類」裡的分享限制）；「預設」的項目用父分類或全域的。
    SetCategoryShareLimits {
        category: String,
        limits: ShareLimits,
    },
    /// 分類的儲存路徑與未完成的路徑（qBittorrent「編輯分類」）。
    SetCategoryPaths {
        category: String,
        paths: category_paths::CategoryPaths,
    },
    /// 開關自動 torrent 管理。
    SetAutoManaged {
        ids: Vec<TorrentId>,
        enabled: bool,
    },
    /// 連線與 BitTorrent 的設定（下次啟動生效）。
    SetConnectionSettings(ConnectionSettings),
    /// 自動加到新下載的 tracker。
    SetAutoTrackers(AutoTrackers),
    /// IP 過濾與手動封鎖的 IP。
    SetIpFilter(IpFilterSettings),
    /// 速度設定（全域與替代速率、排程、套用範圍）。
    SetSpeedSettings(SpeedSettings),
    /// 下載設定（路徑、加入時的行為、排除的檔名、外部程式）。
    SetDownloadSettings(DownloadSettings),
    /// 設定儲存位置（qBittorrent「Torrent 選項」的「儲存到」與「未完成的 torrent 放在另一個路徑」）：
    /// 還沒下載完而且有 `download_path` 的放在那裡、完成後搬到 `save_path`；其他的搬到 `save_path`。
    SetLocation {
        ids: Vec<TorrentId>,
        save_path: String,
        download_path: Option<String>,
    },
    /// 這些 torrent 停用（`Some(true)`）或恢復（`Some(false)`）DHT／PeX／LSD；`None` 不變。
    SetPeerDiscovery {
        ids: Vec<TorrentId>,
        dht_disabled: Option<bool>,
        pex_disabled: Option<bool>,
        lsd_disabled: Option<bool>,
    },
    /// 新增 tracker（qBittorrent「新增 tracker…」），層級從現有的最後一層之後算起。
    AddTrackers {
        id: TorrentId,
        trackers: TrackerList,
    },
    /// 編輯 tracker 網址（qBittorrent「編輯 tracker 網址…」）。
    EditTracker {
        id: TorrentId,
        old: String,
        new: String,
    },
    /// 移除 tracker。
    RemoveTrackers {
        id: TorrentId,
        urls: Vec<String>,
    },
    /// 把這些 tracker 往上（先用）或往下移一層。
    MoveTrackers {
        id: TorrentId,
        urls: Vec<String>,
        up: bool,
    },
    /// 只對這些 tracker 強制重新宣告（qBittorrent「對選取的 tracker 強制重新宣告」）。
    ReannounceTrackers {
        id: TorrentId,
        urls: Vec<String>,
    },
    /// 永久封鎖這些 IP（加到手動封鎖的清單；qBittorrent `Session::banIP`）。
    BanPeers(Vec<String>),
    /// 連線到使用者輸入的 peer（qBittorrent「新增使用者…」，`Torrent::connectPeer`）。
    AddPeers {
        id: TorrentId,
        peers: Vec<std::net::SocketAddr>,
    },
    /// 連線數上限（qBittorrent「選項 → 連線 → 連線限制」）。
    SetConnectionLimits(ConnectionLimits),
    /// 上傳名額（qBittorrent「選項 → 連線 → 連線限制」）：同時上傳給幾個 peer；`None` 不限制。
    SetUploadSlots(UploadSlots),
    /// 和 peer 連線用的協定（重新啟動後生效）。
    SetPeerProtocol(PeerProtocol),
    /// 協定加密模式（重新啟動後生效）。
    SetEncryption(EncryptionMode),
}

/// 後端錯誤。訊息一律寫成「發生什麼事＋怎麼處理」，不直接顯示錯誤代碼或 Rust 的錯誤字串
/// （CLAUDE.md §8）；原始錯誤放在 `detail`，只寫進記錄。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendError {
    /// 發生什麼事。
    pub what: String,
    /// 怎麼處理。
    pub how: String,
    /// 原始錯誤（除錯用，不顯示給使用者）。
    pub detail: Option<String>,
}

impl BackendError {
    pub fn new(what: impl Into<String>, how: impl Into<String>) -> Self {
        BackendError { what: what.into(), how: how.into(), detail: None }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// 顯示給使用者的完整訊息。
    pub fn message(&self) -> String {
        format!("{}，{}", self.what, self.how)
    }

    /// 這個後端還不支援某項功能。
    pub fn unsupported(feature: &str) -> Self {
        BackendError::new(format!("目前的引擎還不支援「{feature}」"), "這項功能會在之後的版本提供")
    }
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for BackendError {}

/// 檢查使用者輸入的 HTTP 來源網址，回傳正規化後的網址。同 qBittorrent 的「新增網頁種子」：
/// 只接受 http／https（librqbit 的 web seed 只會用 HTTP 下載）。
pub fn parse_web_seed_url(text: &str) -> Result<String, BackendError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(BackendError::new("沒有輸入網址", "請輸入像「https://example.org/pub/」這樣的網址"));
    }
    match reqwest::Url::parse(text) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host().is_some() => Ok(url.to_string()),
        Ok(_) => Err(BackendError::new(
            format!("「{text}」不是 HTTP 網址"),
            "HTTP 來源只支援 http:// 或 https:// 開頭的網址",
        )),
        Err(_) => Err(BackendError::new(
            format!("「{text}」不是有效的網址"),
            "請輸入完整的網址，例如「https://example.org/pub/」",
        )),
    }
}

/// 後端支援哪些功能。GUI 依此停用不支援的操作，而不是讓使用者按了才看到錯誤。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub force_start: bool,
    pub recheck: bool,
    pub queue: bool,
    pub file_priority: bool,
    pub move_storage: bool,
    pub per_torrent_limits: bool,
    pub reannounce: bool,
    pub alt_speed: bool,
    /// 依順序下載、先下載首尾 piece。
    pub piece_order: bool,
    /// 超級做種。
    pub super_seeding: bool,
    /// 分享限制（全域與個別）。
    pub share_limits: bool,
}

impl Capabilities {
    pub const ALL: Capabilities = Capabilities {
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
    };
}

/// GUI 存取引擎的介面。
///
/// 方法都是同步、不阻塞的：讀取類回傳後端快取好的資料，指令類把工作交給後端自己的
/// 非同步執行環境（真實引擎用 tokio）後立刻返回，結果在之後的 [`poll`](Self::poll) 反映出來。
pub trait TorrentBackend: Send + Sync {
    /// 後端名稱（顯示在「關於」）。
    fn name(&self) -> &'static str;

    fn capabilities(&self) -> Capabilities;

    /// 還在啟動，之前的 torrent 還沒載入。
    fn is_starting(&self) -> bool {
        false
    }

    /// 詳細面板正在看這個 torrent：下次 `poll` 要有它最新的資料，包括只隨時間改變的。
    fn watch(&self, _id: &TorrentId) {}

    /// 上次 `poll` 之後沒有動靜，也沒有正在傳輸的：現在再 `poll` 一次，看得到的東西都一樣。
    fn is_quiet(&self) -> bool {
        false
    }

    /// 取得 `since` 之後有變動的資料。`since` 為 0 時回傳全部 torrent。
    fn poll(&self, since: Revision) -> Delta;

    /// 同 `poll`，但不取走 `errors` 與 `duplicates`：那是給桌面介面的，網頁介面也會讀，不能搶走。
    fn peek(&self, since: Revision) -> Delta {
        Delta { errors: Vec::new(), duplicates: Vec::new(), ..self.poll(since) }
    }

    /// 每個分塊是否已完成（`details` 的是降採樣過的）；沒有 metadata 是空的。
    fn pieces(&self, id: &TorrentId) -> Vec<bool> {
        self.details(id).map(|d| d.pieces).unwrap_or_default()
    }

    /// .torrent 檔的內容與建議的檔名。
    fn torrent_file(&self, _id: &TorrentId) -> Result<(String, Vec<u8>), BackendError> {
        Err(BackendError::unsupported("匯出 .torrent 檔"))
    }

    /// 「一般」分頁的補充資料。
    fn details(&self, id: &TorrentId) -> Option<TorrentDetails>;

    /// 「使用者」分頁。
    fn peers(&self, id: &TorrentId) -> Vec<PeerInfo>;

    /// 「內容」分頁。
    fn files(&self, id: &TorrentId) -> Vec<FileEntry>;

    /// 「HTTP 來源」分頁：torrent 的 web seed（BEP 19）。
    fn web_seeds(&self, id: &TorrentId) -> Vec<WebSeedEntry>;

    /// 所有分類（含沒有任何 torrent 的）。
    fn categories(&self) -> Vec<String>;

    /// 所有標籤（含沒有任何 torrent 的）。
    fn tags(&self) -> Vec<String>;

    /// 預設儲存路徑。
    fn default_save_path(&self) -> String;

    /// 取得 torrent 的檔案清單但不加入（新增對話框讓使用者先選要下載哪些檔案）。
    /// 磁力連結要先從網路取得 metadata，可能要一段時間。
    fn preview(&self, source: AddSource) -> PreviewFuture {
        let _ = source;
        Box::pin(async { Err(BackendError::unsupported("新增前選擇檔案")) })
    }

    /// 佇列設定；後端沒有佇列時回傳 `None`（設定頁就不顯示佇列的區塊）。
    fn queue_settings(&self) -> Option<QueueSettings> {
        None
    }

    /// 每個分類自己的分享限制（沒列出的分類每一項都是「預設」）；後端不支援時回傳 `None`。
    fn category_share_limits(&self) -> Option<std::collections::HashMap<String, ShareLimits>> {
        None
    }

    /// 每個分類自己的路徑（沒列出的分類都是預設）。
    fn category_paths(&self) -> std::collections::HashMap<String, category_paths::CategoryPaths> {
        std::collections::HashMap::new()
    }

    /// 決定儲存路徑的規則；後端沒有下載設定時回傳 `None`。
    fn path_rules(&self) -> Option<category_paths::PathRules> {
        self.download_settings().map(|d| category_paths::PathRules::new(&d, &self.category_paths()))
    }

    /// 這次執行實際在用的監聽埠；還沒啟動或沒有監聽時回傳 `None`。
    fn listen_port(&self) -> Option<u16> {
        None
    }

    /// 連線與 BitTorrent 的設定（儲存的值，下次啟動生效）；後端不支援時回傳 `None`。
    fn connection_settings(&self) -> Option<ConnectionSettings> {
        None
    }

    /// 程式結束前寫入還沒存的資料（例如統計的歷來量、累計時間）。
    fn save_before_exit(&self) {}

    /// 結束程式：停止引擎（暫停每個 torrent、把下載進度寫進磁碟、通知 tracker），做完才真的結束。
    /// 之後不再排程（佇列不會把被暫停的 torrent 又開始）。
    fn shutdown(&self) -> DoneFuture {
        Box::pin(std::future::ready(()))
    }

    /// 電腦要關機、睡眠之前：把下載進度寫進磁碟，但不停止任何 torrent。
    fn flush(&self) -> DoneFuture {
        Box::pin(std::future::ready(()))
    }

    /// 統計；後端不支援時回傳 `None`。
    fn statistics(&self) -> Option<Statistics> {
        None
    }

    /// 下載設定；後端不支援時回傳 `None`。
    fn download_settings(&self) -> Option<DownloadSettings> {
        None
    }

    /// 速度設定；後端不支援時回傳 `None`。
    fn speed_settings(&self) -> Option<SpeedSettings> {
        None
    }

    /// IP 過濾的設定；後端不支援時回傳 `None`。
    fn ip_filter(&self) -> Option<IpFilterSettings> {
        None
    }

    /// IP 過濾目前的狀態（例如「已封鎖 1,234 個範圍」或讀檔失敗的說明）。
    fn ip_filter_status(&self) -> Option<String> {
        None
    }

    /// 自動加到新下載的 tracker；後端不支援時回傳 `None`。
    fn auto_trackers(&self) -> Option<AutoTrackers> {
        None
    }

    /// 連線數上限；後端不支援時回傳 `None`。
    fn connection_limits(&self) -> Option<ConnectionLimits> {
        None
    }

    /// 上傳名額；後端不支援時回傳 `None`。
    fn upload_slots(&self) -> Option<UploadSlots> {
        None
    }

    /// 全域分享限制；後端不支援時回傳 `None`（設定頁就不顯示做種限制的區塊）。
    fn global_share_limits(&self) -> Option<ShareLimits> {
        None
    }

    /// 和 peer 連線用的協定（儲存的設定值）；後端不能選時回傳 `None`。
    fn peer_protocol(&self) -> Option<PeerProtocol> {
        None
    }

    /// 協定加密模式（儲存的設定值）；後端不能選時回傳 `None`。
    fn encryption(&self) -> Option<EncryptionMode> {
        None
    }

    /// 執行指令。
    fn execute(&self, command: Command) -> Result<(), BackendError>;
}

/// 可以當分類名稱（qBittorrent `Session::isValidCategoryName`）；`/` 表示子分類。
pub fn valid_category_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('\\') && !name.starts_with('/') && !name.ends_with('/') && !name.contains("//")
}

/// 能當檔名的名稱（qBittorrent `Utils::Fs::toValidFileName`，pad 是「_」）：連續的保留字元換成一個
/// 「_」；空字串、「.」、「..」換成「_」。Windows 另外去掉結尾的點與空白。
pub fn valid_file_name(name: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_addresses_like_qbittorrent() {
        assert_eq!(parse_peer_address(" 192.0.2.1:6881 "), Some("192.0.2.1:6881".parse().unwrap()));
        assert_eq!(parse_peer_address("[2001:db8::1]:51413"), Some("[2001:db8::1]:51413".parse().unwrap()));
        for bad in [
            "192.0.2.1",
            "192.0.2.1:0",
            "192.0.2.1:70000",
            "2001:db8::1:6881",
            "[2001:db8::1]",
            "a.b.c.d:1",
            "1.2.3.4:5:6",
            "",
        ] {
            assert_eq!(parse_peer_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn error_message_says_what_happened_and_what_to_do() {
        let e = BackendError::new("找不到下載資料夾", "請在設定中重新選擇路徑").with_detail("os error 3");
        assert_eq!(e.message(), "找不到下載資料夾，請在設定中重新選擇路徑");
        assert_eq!(e.to_string(), e.message());
        assert!(!e.message().contains("os error"), "原始錯誤字串不顯示給使用者");
    }

    #[test]
    fn web_seed_urls_are_checked() {
        assert_eq!(parse_web_seed_url(" https://example.org/pub/ ").unwrap(), "https://example.org/pub/");
        assert_eq!(parse_web_seed_url("http://Example.org").unwrap(), "http://example.org/");
        assert!(parse_web_seed_url("").unwrap_err().how.contains("https://"));
        assert!(parse_web_seed_url("ftp://example.org/a").unwrap_err().what.contains("不是 HTTP"));
        assert!(parse_web_seed_url("example.org/a").unwrap_err().what.contains("不是有效"));
    }

    #[test]
    fn unsupported_error_names_the_feature() {
        let e = BackendError::unsupported("搬移儲存位置");
        assert!(e.message().contains("搬移儲存位置"));
    }
}
