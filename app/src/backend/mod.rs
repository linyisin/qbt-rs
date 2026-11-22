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

pub mod disk;
pub mod engine;
pub mod mock;
pub mod queue;
pub mod rate;
pub mod store;

use std::fmt;

pub use queue::QueueSettings;
pub use crate::model::share_limits::ShareLimits;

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
/// 預設只用 TCP，和 qBittorrent 的預設（TCP 和 μTP）不同：librqbit 的 uTP 還是實驗性的，
/// 上游 rqbit 的預設也只開 TCP（listen.rs：「once uTP is stable upgrade default to both」），
/// 而且還沒有 uTP 該用的 LEDBAT 壅塞控制（librqbit-utp 0.7.0 的 TODO）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeerProtocol {
    #[default]
    TcpOnly,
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
    DownloadPriority, FileEntry, PeerInfo, SessionStats, TorrentDetails, TorrentId, TorrentSnapshot,
    WebSeedEntry,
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
}

/// 新增 torrent 的來源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddSource {
    /// 磁力連結或 .torrent 的網址。
    Url(String),
    /// 本機的 .torrent 檔路徑。
    File(String),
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
    /// 儲存路徑；空字串表示用預設路徑。
    pub save_path: String,
    pub category: String,
    pub tags: Vec<String>,
    /// 加入後不要自動開始。
    pub stopped: bool,
    /// 只下載這些檔案（`preview` 回傳的檔案編號）；`None` 表示全部下載。
    pub only_files: Option<Vec<usize>>,
    /// 分享限制（qBittorrent `AddTorrentParams::shareLimits`）；預設每一項都用全域設定。
    pub share_limits: ShareLimits,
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

/// `preview` 的結果：GUI 用 `Task::perform` 在背景執行，不會卡住畫面。
pub type PreviewFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Result<TorrentPreview, BackendError>> + Send>>;

/// GUI 對後端下的指令。
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Start(Vec<TorrentId>),
    Stop(Vec<TorrentId>),
    /// 強制開始（不受佇列限制）。
    ForceStart(Vec<TorrentId>),
    Remove { ids: Vec<TorrentId>, delete_files: bool },
    /// 強制重新檢查。
    Recheck(Vec<TorrentId>),
    /// 強制重新宣告。
    Reannounce(Vec<TorrentId>),
    /// 新增 HTTP 來源（web seed，BEP 19）；網址要先經過 [`parse_web_seed_url`]。
    AddWebSeeds { id: TorrentId, urls: Vec<String> },
    /// 移除 HTTP 來源。
    RemoveWebSeeds { id: TorrentId, urls: Vec<String> },
    Rename { id: TorrentId, name: String },
    /// 設定分類；空字串表示取消分類。
    SetCategory { ids: Vec<TorrentId>, category: String },
    AddTags { ids: Vec<TorrentId>, tags: Vec<String> },
    RemoveTags { ids: Vec<TorrentId>, tags: Vec<String> },
    /// 搬移儲存位置。
    Move { ids: Vec<TorrentId>, save_path: String },
    /// 個別下載限速（bytes/s）；0 表示不限。
    SetDownloadLimit { ids: Vec<TorrentId>, limit: u64 },
    /// 個別上傳限速（bytes/s）；0 表示不限。
    SetUploadLimit { ids: Vec<TorrentId>, limit: u64 },
    /// 依順序下載（qBittorrent `setSequentialDownload`）。
    SetSequential { ids: Vec<TorrentId>, enabled: bool },
    /// 先下載首尾 piece（qBittorrent `setFirstLastPiecePriority`）。
    SetFirstLastPiece { ids: Vec<TorrentId>, enabled: bool },
    /// 超級做種（qBittorrent `setSuperSeeding`）。
    SetSuperSeeding { ids: Vec<TorrentId>, enabled: bool },
    /// 個別分享限制（qBittorrent `Torrent::setShareLimits`）；「預設」的項目用全域設定。
    SetShareLimits { ids: Vec<TorrentId>, limits: ShareLimits },
    SetFilePriority { id: TorrentId, files: Vec<usize>, priority: DownloadPriority },
    QueueTop(Vec<TorrentId>),
    QueueUp(Vec<TorrentId>),
    QueueDown(Vec<TorrentId>),
    QueueBottom(Vec<TorrentId>),
    Add(AddRequest),
    CreateCategory(String),
    RemoveCategory(String),
    CreateTag(String),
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
    SetCategoryShareLimits { category: String, limits: ShareLimits },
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
        BackendError::new(
            format!("目前的引擎還不支援「{feature}」"),
            "這項功能會在之後的版本提供",
        )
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

    /// 取得 `since` 之後有變動的資料。`since` 為 0 時回傳全部 torrent。
    fn poll(&self, since: Revision) -> Delta;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_message_says_what_happened_and_what_to_do() {
        let e = BackendError::new("找不到下載資料夾", "請在設定中重新選擇路徑")
            .with_detail("os error 3");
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
