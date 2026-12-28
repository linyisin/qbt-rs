// qbt-rs — 應用程式狀態、訊息與更新邏輯（Elm 架構）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 快捷鍵沿用 qBittorrent（查自 ref/qBittorrent/src/gui，2026-11-17 版）：
//   mainwindow.cpp        Ctrl+O 新增檔案、Ctrl+Shift+O 新增連結、Ctrl+Q 結束、Alt+O 設定、
//                         Ctrl+S 開始、Ctrl+P 停止、Ctrl++／Ctrl+- 佇列上／下移、
//                         Ctrl+Shift++／Ctrl+Shift+- 移到佇列頂端／底端、Ctrl+F／Ctrl+E 篩選框
//   transferlistwidget.cpp Delete 移除、Shift+Delete 連同檔案移除、Enter 預設動作、
//                         Ctrl+R 重新檢查、Ctrl+M 強制開始、F2 重新命名
//   properties/proptabbar.cpp Alt+G 一般、Alt+C Tracker、Alt+R 使用者、Alt+B HTTP 來源、Alt+Z 內容、Alt+D 速度
// 本專案另外加上 F6（在側欄／列表／詳細面板之間切換鍵盤焦點，Windows 的慣例），以及列表有焦點時
// 用 Menu 鍵或 Shift+F10 開啟右鍵選單（Windows 與 Qt 的慣例；qBittorrent 靠 Qt 內建處理，原始碼裡沒有另外定義）。

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::keyboard::key::Named;
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::{operation, pane_grid, scrollable, Id};

pub mod creator;
mod log_page;
mod rss_page;
mod rss_rules;
mod search_page;
mod share_limits_form;
mod torrent_options;
pub use creator::{CreatorForm, CreatorMessage, PieceChoice, PIECE_SIZES};
use iced::window;
use iced::{event, mouse, Element, Event, Point, Size, Subscription, Task, Theme};
pub use log_page::{format_time as log_time, LogMessage, LogPageState, LogRow, LogTab};
pub use rss_page::unix_ms;
pub use rss_page::{Page, RssForm, RssMessage, RssPageState, RssSelection, RssSettingChange};
pub use rss_rules::{editor_feeds, RuleEditor, RuleInline, RuleMessage, MAX_IGNORE_DAYS, MAX_PRIORITY};
pub use search_page::{
    JobStatus, PluginDialog, SearchColumn, SearchForm, SearchJob, SearchMessage, SearchPageState, SearchSettingChange,
};
pub use share_limits_form::{
    describe_minutes as share_limits_describe_minutes, describe_ratio as share_limits_describe_ratio,
};
pub use share_limits_form::{LimitChoice, ShareLimitKind, ShareLimitsForm};
pub use torrent_options::{TorrentOptionsChange, TorrentOptionsForm};

use crate::backend::engine::{EngineConfig, LibrqbitBackend};
use crate::backend::mock::MockBackend;
use crate::backend::{
    AddRequest, AddSource, AutoTrackers, BackendError, Capabilities, Command, ConnectionLimits, ConnectionSettings,
    ContentLayout, DownloadSettings, EncryptionMode, IpFilterSettings, PeerProtocol, ProxyKind, ProxySettings,
    QueueSettings, Revision, ScheduleDays, SpeedSettings, StopCondition, TorrentBackend, TorrentFileDelete,
    TorrentPreview, UploadSlots,
};
use crate::format::{self, UnitSystem};
use crate::model::{
    Column, DownloadPriority, FileEntry, PeerInfo, SessionStats, SortSpec, StatusFilter, StatusGroup, TorrentDetails,
    TorrentFilter, TorrentId, TorrentSnapshot, WebSeedEntry,
};
use crate::theme::{self, size, Tokens};
use crate::tray::{self, TrayEvent, TrayHandle, TrayMessage, TrayState};
use crate::ui;
use crate::ui::menu_bar::{self, Entry, MenuId};

pub const TABLE_HEADER_ID: &str = "torrent-table-header";
pub const TABLE_BODY_ID: &str = "torrent-table-body";
pub const SEARCH_ID: &str = "search-input";
/// RSS 分頁的 feed 列表與文章列表（鍵盤開啟右鍵選單時要查它們的位置）。
pub const RSS_FEED_LIST_ID: &str = "rss-feed-list";
pub const RSS_ARTICLE_LIST_ID: &str = "rss-article-list";
/// 搜尋分頁的關鍵字輸入框。
pub const SEARCH_QUERY_ID: &str = "search-query";
pub const DIALOG_INPUT_ID: &str = "dialog-input";
/// 鎖定畫面的密碼輸入框。
pub const UNLOCK_INPUT_ID: &str = "unlock-input";
/// 「HTTP 來源」分頁的網址輸入框。
pub const WEB_SEED_INPUT_ID: &str = "web-seed-input";

/// 可見範圍上下各多畫幾列，捲動時才不會看到空白。
const OVERSCAN_ROWS: usize = 6;

/// 主題偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemePref {
    /// 跟隨系統（預設）。
    System,
    Light,
    Dark,
}

/// 詳細面板的分頁。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DetailTab {
    General,
    Trackers,
    Peers,
    /// HTTP 來源（web seed）。
    HttpSources,
    Content,
    Speed,
}

impl DetailTab {
    /// 順序同 qBittorrent 的 PropTabBar。
    pub const ALL: [DetailTab; 6] = [
        DetailTab::General,
        DetailTab::Trackers,
        DetailTab::Peers,
        DetailTab::HttpSources,
        DetailTab::Content,
        DetailTab::Speed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DetailTab::General => "一般",
            DetailTab::Trackers => "Tracker",
            DetailTab::Peers => "使用者",
            DetailTab::HttpSources => "HTTP 來源",
            DetailTab::Content => "內容",
            DetailTab::Speed => "速度",
        }
    }
}

/// 開著的下拉選單。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuState {
    pub root: MenuId,
    /// 鍵盤（或滑鼠）停在第幾項。
    pub highlight: Option<usize>,
    /// 展開的子選單：（父選單裡的第幾項, 子選單裡停在第幾項）。
    pub sub: Option<(usize, Option<usize>)>,
}

impl MenuState {
    fn new(root: MenuId) -> Self {
        MenuState { root, highlight: None, sub: None }
    }
}

/// 鍵盤焦點所在的區塊（有焦點的區塊會畫 2px 的 accent 焦點框）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusArea {
    Sidebar,
    Table,
    Details,
}

/// pane_grid 的兩個窗格：上面是列表，下面是詳細面板。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKind {
    Table,
    Details,
}

/// 執行個體名稱最多幾個字（避免標題列被撐爆；qBittorrent 沒有限制，這是 qbt-rs 自訂的）。
/// 應用程式 ID：Linux 視窗的 app_id（Wayland）／WM_CLASS（X11）、.desktop 檔與圖示的檔名都用它，
/// 桌面環境才對得上（工作列的圖示、「用 qbt-rs 開啟」）。
pub const APP_ID: &str = "qbt-rs";
pub const MAX_INSTANCE_NAME: usize = 64;

/// 「設定 → 進階」裡 App 自己存的設定（ui.json）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancedPrefs {
    /// 接在視窗標題後面，用來分辨同時開著的多個 qbt-rs（qBittorrent「自訂應用程式執行個體名稱」）。
    pub instance_name: String,
    /// 重新檢查前先確認（qBittorrent `confirmTorrentRecheck`，預設開啟）。
    pub confirm_recheck: bool,
    /// 移除所有標籤前先確認（qBittorrent `confirmRemoveAllTags`，預設開啟）。
    pub confirm_remove_all_tags: bool,
}

impl Default for AdvancedPrefs {
    fn default() -> Self {
        AdvancedPrefs { instance_name: String::new(), confirm_recheck: true, confirm_remove_all_tags: true }
    }
}

/// 「設定 → 進階」的修改。
#[derive(Clone, Debug)]
pub enum AdvancedChange {
    InstanceName(String),
    ConfirmRecheck(bool),
    ConfirmRemoveAllTags(bool),
}

/// 使用者設定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub theme: ThemePref,
    pub units: UnitSystem,
    /// 減少動態效果：所有過場動畫改為立即切換。
    pub reduce_motion: bool,
    pub show_toolbar: bool,
    pub show_sidebar: bool,
    pub show_details: bool,
    pub show_status_bar: bool,
    /// 關閉視窗時縮到通知區域，不結束程式（qBittorrent `CloseToTray`，預設開啟）。
    /// 沒有通知區域可用時，關閉視窗一律結束。
    pub close_to_tray: bool,
    /// 在標題列顯示速度（qBittorrent「檢視 → 在標題列顯示速度」，預設關閉）。
    pub speed_in_title: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::System,
            units: UnitSystem::Binary,
            reduce_motion: false,
            show_toolbar: true,
            show_sidebar: true,
            show_details: true,
            show_status_bar: true,
            close_to_tray: true,
            speed_in_title: false,
        }
    }
}

/// 啟動參數。
#[derive(Clone, Debug)]
pub struct Options {
    /// 用哪個後端。預設（`Options::default()`，單元測試用）是假資料；命令列預設是 librqbit。
    pub backend: BackendChoice,
    pub mock_count: usize,
    pub seed: u64,
    /// 主題；沒有指定時用上次保存的（或跟隨系統）。
    pub theme: Option<ThemePref>,
    /// 除錯用：畫面穩定後存成 PNG 再結束。
    pub screenshot: Option<PathBuf>,
    /// 除錯用：啟動時選取第幾列。
    pub select: Option<usize>,
    /// 詳細面板一開始的分頁與視窗大小；沒有指定時用上次保存的。
    pub tab: Option<DetailTab>,
    pub window_size: Option<Size>,
    /// 啟動後要加入的 .torrent 檔或磁力連結（命令列參數）。
    pub add: Vec<String>,
    /// 除錯用：啟動時開啟這個選單（截圖檢查用）。
    pub menu: Option<MenuId>,
    /// 除錯用：啟動時開啟這個對話框（截圖檢查用）。
    pub dialog: Option<StartDialog>,
    /// 截圖檢查用：設定對話框開在哪一頁。
    pub settings_page: SettingsPage,
    /// 在通知區域（系統匣）顯示圖示。
    pub tray: bool,
    /// 除錯用：啟動時顯示的分頁。
    pub page: Page,
}

/// 要用的後端。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// 假資料（`--backend mock`），介面開發與截圖用。
    Mock,
    /// 真正的 BT 引擎。
    Librqbit(EngineConfig),
}

/// `--dialog` 可以指定的對話框。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartDialog {
    AddLink,
    Remove,
    Settings,
    About,
    RssDownloader,
    SearchPlugins,
    Creator,
    ShareLimits,
    Category,
    TorrentOptions,
    Statistics,
    AutoConfirm,
    /// 設定鎖定密碼的對話框。
    LockPassword,
    /// 鎖定畫面（截圖用：密碼是隨便產生的，mock 模式也不會保存）。
    Locked,
    /// 「Torrent 已經存在」詢問是否合併 tracker。
    MergeTrackers,
    /// 「確認重新檢查」（截圖用）。
    ConfirmRecheck,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            backend: BackendChoice::Mock,
            mock_count: crate::backend::mock::DEFAULT_COUNT,
            seed: 20_261_117,
            theme: None,
            screenshot: None,
            select: None,
            tab: None,
            window_size: None,
            add: Vec::new(),
            menu: None,
            dialog: None,
            settings_page: SettingsPage::Behavior,
            tray: false,
            page: Page::Transfers,
        }
    }
}

/// 單行輸入對話框的用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Rename,
    NewCategory,
    AddTag,
    /// 側欄標籤選單的「新增標籤…」：只建立標籤，不套用到 torrent（qBittorrent `TagFilterWidget::addTag`）。
    CreateTag,
    Move,
    DownloadLimit,
    UploadLimit,
    GlobalDownloadLimit,
    GlobalUploadLimit,
    /// RSS：新增訂閱（輸入網址）。
    RssNewFeed,
    /// RSS：新增資料夾。
    RssNewFolder,
    /// RSS：重新命名 feed 或資料夾。
    RssRename,
    /// RSS：搬到另一個資料夾（輸入資料夾路徑；空白是最上層）。
    RssMove,
    /// 匯出 .torrent 檔（輸入資料夾路徑）。
    ExportTorrent,
}

impl PromptKind {
    pub fn title(self) -> &'static str {
        match self {
            PromptKind::Rename => "重新命名",
            PromptKind::NewCategory => "設定新分類",
            PromptKind::AddTag | PromptKind::CreateTag => "新增標籤",
            PromptKind::Move => "搬移儲存位置",
            PromptKind::DownloadLimit => "下載速率限制",
            PromptKind::UploadLimit => "上傳速率限制",
            PromptKind::GlobalDownloadLimit => "全域下載速率限制",
            PromptKind::GlobalUploadLimit => "全域上傳速率限制",
            PromptKind::RssNewFeed => "新增 RSS 訂閱",
            PromptKind::RssNewFolder => "新增資料夾",
            PromptKind::RssRename => "重新命名",
            PromptKind::RssMove => "移到資料夾",
            PromptKind::ExportTorrent => "匯出 .torrent 檔",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            PromptKind::Rename => "新的名稱",
            PromptKind::NewCategory => "分類名稱，用 / 表示子分類，例如「影片/電影」",
            PromptKind::AddTag => "標籤名稱，多個標籤用逗號分隔",
            PromptKind::CreateTag => "標籤名稱（不能有逗號）",
            PromptKind::Move => "新的資料夾路徑",
            PromptKind::RssNewFeed => "RSS feed 的網址，例如 https://example.com/rss",
            PromptKind::RssNewFolder => "資料夾名稱",
            PromptKind::RssRename => "新的名稱",
            PromptKind::RssMove => "目的資料夾；子資料夾用反斜線（\\）分隔，留空表示最上層",
            PromptKind::ExportTorrent => {
                "存放 .torrent 檔的資料夾（完整路徑）；匯出的內容是目前的 tracker，不一定和原本的檔案相同"
            }
            _ => "單位是 KiB/s，輸入 0 表示不限制",
        }
    }

    fn is_limit(self) -> bool {
        matches!(
            self,
            PromptKind::DownloadLimit
                | PromptKind::UploadLimit
                | PromptKind::GlobalDownloadLimit
                | PromptKind::GlobalUploadLimit
        )
    }
}

/// 新增 torrent 對話框的欄位。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddForm {
    /// 連結或檔案路徑。
    pub source: String,
    pub save_path: String,
    pub category: String,
    pub start: bool,
    /// 內容配置與停止條件（預設是設定裡的值）。
    pub content_layout: ContentLayout,
    pub stop_condition: StopCondition,
    /// 檔案清單（讀取之後才能選要下載哪些檔案；沒讀取就下載全部）。
    pub preview: PreviewState,
    /// 每次讀取加一；結果回來時比對，來源改過之後的舊結果就丟掉。
    pub preview_request: u64,
    /// 從命令列（或檔案管理員）開啟的 .torrent 檔：設定成「取消加入的也刪除」時，取消就刪除它
    /// （qBittorrent `TorrentFileGuard`）。使用者自己輸入的路徑不會刪除。
    pub opened_file: Option<String>,
}

/// 新增對話框裡的檔案清單。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PreviewState {
    /// 還沒讀取：新增時下載全部檔案。
    #[default]
    NotLoaded,
    Loading,
    /// 讀到了；`selected` 是勾選的檔案編號。
    Ready {
        preview: TorrentPreview,
        selected: BTreeSet<usize>,
    },
    /// 讀取失敗的說明（「發生什麼事＋怎麼處理」）。
    Failed(String),
}

/// 設定頁裡佇列區塊的輸入內容（數字先存成文字，送出時才檢查）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueForm {
    pub enabled: bool,
    pub max_downloads: String,
    pub max_uploads: String,
    pub max_active: String,
}

/// 佇列的三個上限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueLimit {
    Downloads,
    Uploads,
    Active,
}

/// 設定對話框的頁面（qBittorrent「選項」左邊的清單，只列出 qbt-rs 有的部分）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    Behavior,
    Downloads,
    Connection,
    Speed,
    BitTorrent,
    Rss,
    Search,
    Advanced,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 8] = [
        SettingsPage::Behavior,
        SettingsPage::Downloads,
        SettingsPage::Connection,
        SettingsPage::Speed,
        SettingsPage::BitTorrent,
        SettingsPage::Rss,
        SettingsPage::Search,
        SettingsPage::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::Behavior => "行為",
            SettingsPage::Downloads => "下載",
            SettingsPage::Connection => "連線",
            SettingsPage::Speed => "速度",
            SettingsPage::BitTorrent => "BitTorrent",
            SettingsPage::Rss => "RSS",
            SettingsPage::Search => "搜尋",
            SettingsPage::Advanced => "進階",
        }
    }

    /// 下一頁／上一頁（循環；Ctrl+Tab／Ctrl+Shift+Tab）。
    pub fn step(self, forward: bool) -> SettingsPage {
        let all = SettingsPage::ALL;
        let i = all.iter().position(|p| *p == self).unwrap_or(0);
        let n = all.len();
        all[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }
}

/// 設定頁裡連線設定的輸入內容（數字先存成文字，送出時才檢查）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionForm {
    pub port: String,
    pub port_forwarding: bool,
    pub dht: bool,
    pub pex: bool,
    pub lsd: bool,
    pub max_checking: String,
    pub anonymous: bool,
    pub proxy: ProxyForm,
}

/// 設定頁「速度」的輸入內容：速率以 KiB/s 為單位存成文字（0 表示不限制），時間是「HH:MM」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeedForm {
    pub download: String,
    pub upload: String,
    pub alt_download: String,
    pub alt_upload: String,
    pub scheduler: bool,
    pub start: String,
    pub end: String,
    pub days: ScheduleDays,
    pub limit_utp: bool,
    pub limit_lan: bool,
}

impl SpeedForm {
    fn from_settings(s: &SpeedSettings) -> Self {
        let kib = |bps: u64| (bps / 1024).to_string();
        use crate::model::speed_schedule::format_time;
        SpeedForm {
            download: kib(s.download),
            upload: kib(s.upload),
            alt_download: kib(s.alt_download),
            alt_upload: kib(s.alt_upload),
            scheduler: s.scheduler,
            start: format_time(s.schedule.start),
            end: format_time(s.schedule.end),
            days: s.schedule.days,
            limit_utp: s.limit_utp,
            limit_lan: s.limit_lan,
        }
    }

    /// 檢查輸入並換成設定；有錯時回傳要顯示的錯誤。
    pub fn to_settings(&self) -> Result<SpeedSettings, BackendError> {
        use crate::model::speed_schedule::{parse_time, SpeedSchedule};
        let rate = |text: &str| -> Result<u64, BackendError> {
            match text.trim() {
                "" | "∞" => Ok(0),
                t => t.parse::<u64>().ok().and_then(|v| v.checked_mul(1024)).ok_or_else(|| {
                    BackendError::new("速率限制必須是整數", "請輸入 0 以上的數字（單位 KiB/s），0 表示不限制")
                }),
            }
        };
        let time = |text: &str| {
            parse_time(text).ok_or_else(|| {
                BackendError::new("排程的時間格式不正確", "請用 24 小時制的「時:分」，例如 08:00 或 22:30")
            })
        };
        Ok(SpeedSettings {
            download: rate(&self.download)?,
            upload: rate(&self.upload)?,
            alt_download: rate(&self.alt_download)?,
            alt_upload: rate(&self.alt_upload)?,
            scheduler: self.scheduler,
            schedule: SpeedSchedule { start: time(&self.start)?, end: time(&self.end)?, days: self.days },
            limit_utp: self.limit_utp,
            limit_lan: self.limit_lan,
        })
    }
}

/// .torrent 檔大小上限的最大值（MiB；qBittorrent 是 `INT_MAX / 1024 / 1024`）。
pub const MAX_TORRENT_FILE_SIZE_LIMIT_MIB: u64 = 2047;

/// 設定頁「下載」的輸入內容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsForm {
    pub save_path: String,
    pub use_download_path: bool,
    pub download_path: String,
    pub add_stopped: bool,
    pub content_layout: ContentLayout,
    pub stop_condition: StopCondition,
    pub show_add_dialog: bool,
    pub delete_torrent_file: TorrentFileDelete,
    pub excluded_enabled: bool,
    /// 排除的檔名，一行一個。
    pub excluded_names: creator::EditorText,
    pub exclude_no_extension: bool,
    pub run_on_added_enabled: bool,
    pub run_on_added: String,
    pub run_on_finished_enabled: bool,
    pub run_on_finished: String,
    /// 監視的資料夾（qBittorrent「自動從這些資料夾加入 torrent」）。
    pub watched_folders: Vec<crate::watch::WatchedFolder>,
    pub mail: crate::mail::MailSettings,
    /// 測試郵件寄送中。
    pub mail_testing: bool,
    /// 密碼欄顯示明文。
    pub mail_show_password: bool,
    pub preallocate: bool,
    pub append_extension: bool,
    pub unwanted_folder: bool,
    pub merge_trackers: bool,
    pub confirm_merge_trackers: bool,
    /// 「進階 → 完成時重新檢查 torrent」。
    pub recheck_on_completion: bool,
    /// 「進階 → .torrent 檔大小上限」（MiB，文字）。
    pub size_limit: String,
}

impl DownloadsForm {
    fn from_settings(d: &DownloadSettings) -> Self {
        DownloadsForm {
            save_path: d.save_path.clone(),
            use_download_path: d.use_download_path,
            download_path: d.download_path.clone(),
            add_stopped: d.add_stopped,
            content_layout: d.content_layout,
            stop_condition: d.stop_condition,
            show_add_dialog: d.show_add_dialog,
            delete_torrent_file: d.delete_torrent_file,
            excluded_enabled: d.excluded_enabled,
            excluded_names: creator::EditorText(iced::widget::text_editor::Content::with_text(
                &d.excluded_names.join("\n"),
            )),
            exclude_no_extension: d.exclude_no_extension,
            run_on_added_enabled: d.run_on_added_enabled,
            run_on_added: d.run_on_added.clone(),
            run_on_finished_enabled: d.run_on_finished_enabled,
            run_on_finished: d.run_on_finished.clone(),
            watched_folders: d.watched_folders.clone(),
            mail: d.mail.clone(),
            mail_testing: false,
            mail_show_password: false,
            preallocate: d.preallocate,
            append_extension: d.append_extension,
            unwanted_folder: d.unwanted_folder,
            merge_trackers: d.merge_trackers,
            confirm_merge_trackers: d.confirm_merge_trackers,
            recheck_on_completion: d.recheck_on_completion,
            size_limit: d.torrent_file_size_limit_mib.to_string(),
        }
    }

    /// .torrent 檔大小上限（MiB）；不是 1 以上的整數時是 `None`。
    pub fn size_limit_mib(&self) -> Option<u64> {
        self.size_limit.trim().parse::<u64>().ok().filter(|&v| (1..=MAX_TORRENT_FILE_SIZE_LIMIT_MIB).contains(&v))
    }

    pub fn to_settings(&self) -> DownloadSettings {
        DownloadSettings {
            save_path: self.save_path.trim().to_string(),
            use_download_path: self.use_download_path,
            download_path: self.download_path.trim().to_string(),
            add_stopped: self.add_stopped,
            content_layout: self.content_layout,
            stop_condition: self.stop_condition,
            show_add_dialog: self.show_add_dialog,
            delete_torrent_file: self.delete_torrent_file,
            excluded_enabled: self.excluded_enabled,
            excluded_names: self
                .excluded_names
                .text()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            exclude_no_extension: self.exclude_no_extension,
            run_on_added_enabled: self.run_on_added_enabled,
            run_on_added: self.run_on_added.trim().to_string(),
            run_on_finished_enabled: self.run_on_finished_enabled,
            run_on_finished: self.run_on_finished.trim().to_string(),
            watched_folders: self
                .watched_folders
                .iter()
                .map(|f| crate::watch::WatchedFolder {
                    path: f.path.trim().to_string(),
                    recursive: f.recursive,
                    save_path: f.save_path.trim().to_string(),
                    category: f.category.trim().to_string(),
                })
                .collect(),
            mail: self.mail_settings(),
            preallocate: self.preallocate,
            append_extension: self.append_extension,
            unwanted_folder: self.unwanted_folder,
            merge_trackers: self.merge_trackers,
            confirm_merge_trackers: self.confirm_merge_trackers,
            recheck_on_completion: self.recheck_on_completion,
            torrent_file_size_limit_mib: self
                .size_limit_mib()
                .unwrap_or(crate::backend::DEFAULT_TORRENT_FILE_SIZE_LIMIT_MIB),
        }
    }

    /// 表單上的郵件設定（去掉前後空白；密碼照原樣）。
    pub fn mail_settings(&self) -> crate::mail::MailSettings {
        let m = &self.mail;
        crate::mail::MailSettings {
            sender: m.sender.trim().to_string(),
            recipients: m.recipients.trim().to_string(),
            server: m.server.trim().to_string(),
            username: m.username.trim().to_string(),
            ..m.clone()
        }
    }
}

/// 設定頁「下載」的變更。
#[derive(Clone, Debug)]
pub enum DownloadsChange {
    SavePath(String),
    UseDownloadPath(bool),
    DownloadPath(String),
    AddStopped(bool),
    ContentLayout(ContentLayout),
    StopCondition(StopCondition),
    ShowAddDialog(bool),
    /// 「加入後刪除 .torrent 檔」。
    DeleteTorrentFile(bool),
    /// 「取消加入的也刪除」。
    DeleteCancelled(bool),
    ExcludedEnabled(bool),
    ExcludedNames(iced::widget::text_editor::Action),
    ExcludeNoExtension(bool),
    RunOnAddedEnabled(bool),
    RunOnAdded(String),
    RunOnFinishedEnabled(bool),
    RunOnFinished(String),
    WatchAdd,
    WatchRemove(usize),
    WatchPath(usize, String),
    WatchRecursive(usize, bool),
    WatchSavePath(usize, String),
    WatchCategory(usize, String),
    MailEnabled(bool),
    MailSender(String),
    MailRecipients(String),
    MailServer(String),
    MailEncryption(crate::mail::SmtpEncryption),
    MailAuth(bool),
    MailUsername(String),
    MailPassword(String),
    MailShowPassword(bool),
    /// 用表單上的設定寄測試郵件（qBittorrent「傳送測試郵件」）。
    MailTest,
    /// 「為所有檔案預先配置磁碟空間」。
    Preallocate(bool),
    /// 「未完成的檔案加上 .!qB 副檔名」。
    AppendExtension(bool),
    /// 「不下載的檔案放在 .unwanted 資料夾」。
    UnwantedFolder(bool),
    /// 「合併 tracker 到已存在的 torrent」。
    MergeTrackers(bool),
    /// 「手動加入的 torrent 詢問是否合併 tracker」。
    ConfirmMergeTrackers(bool),
    /// 「進階 → 完成時重新檢查 torrent」。
    RecheckOnCompletion(bool),
    /// 「進階 → .torrent 檔大小上限」。
    SizeLimit(String),
}

/// 設定頁「行為 → 記錄檔」（qBittorrent「選項 → 行為 → 記錄檔」）。數字是文字，按「完成」時才檢查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogForm {
    pub enabled: bool,
    pub path: String,
    pub backup: bool,
    /// KiB。
    pub max_size: String,
    pub delete_old: bool,
    pub age: String,
    pub age_type: crate::file_logger::AgeType,
}

impl FileLogForm {
    pub fn from_settings(s: &crate::file_logger::FileLogSettings) -> FileLogForm {
        FileLogForm {
            enabled: s.enabled,
            path: s.path.clone(),
            backup: s.backup,
            max_size: (s.max_size / 1024).to_string(),
            delete_old: s.delete_old,
            age: s.age.to_string(),
            age_type: s.age_type,
        }
    }

    /// 檢查並轉成設定。只檢查用得到的欄位（同 qBittorrent，停用的輸入框不影響）；用不到又填錯的
    /// 數字保留 `saved` 的值。
    pub fn parse(
        &self,
        saved: &crate::file_logger::FileLogSettings,
    ) -> Result<crate::file_logger::FileLogSettings, BackendError> {
        use crate::file_logger::{MAX_AGE, MAX_MAX_SIZE, MIN_AGE, MIN_MAX_SIZE};
        let path = self.path.trim().to_string();
        let size = self
            .max_size
            .trim()
            .parse::<u64>()
            .ok()
            .map(|k| k.saturating_mul(1024))
            .filter(|s| (MIN_MAX_SIZE..=MAX_MAX_SIZE).contains(s));
        let age = self.age.trim().parse::<u32>().ok().filter(|a| (MIN_AGE..=MAX_AGE).contains(a));
        if self.enabled {
            if path.is_empty() {
                return Err(BackendError::new(
                    "沒有填記錄檔的資料夾",
                    "請輸入資料夾，或取消勾選「把執行紀錄寫進檔案」",
                ));
            }
            if self.backup && size.is_none() {
                return Err(BackendError::new(
                    "記錄檔的備份大小不正確",
                    format!("請輸入 {} 到 {} 之間的整數（KiB）", MIN_MAX_SIZE / 1024, MAX_MAX_SIZE / 1024),
                ));
            }
            if self.delete_old && age.is_none() {
                return Err(BackendError::new(
                    "備份的保留時間不正確",
                    format!("請輸入 {MIN_AGE} 到 {MAX_AGE} 之間的整數"),
                ));
            }
        }
        Ok(crate::file_logger::FileLogSettings {
            enabled: self.enabled,
            path: if path.is_empty() { saved.path.clone() } else { path },
            backup: self.backup,
            max_size: size.unwrap_or(saved.max_size),
            delete_old: self.delete_old,
            age: age.unwrap_or(saved.age),
            age_type: self.age_type,
        })
    }
}

impl Default for FileLogForm {
    fn default() -> Self {
        FileLogForm::from_settings(&crate::file_logger::FileLogSettings::default())
    }
}

/// 設定頁「行為 → 記錄檔」的變更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLogChange {
    Enabled(bool),
    Path(String),
    Backup(bool),
    MaxSize(String),
    DeleteOld(bool),
    Age(String),
    AgeType(crate::file_logger::AgeType),
}

/// 設定頁「速度」的變更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeedChange {
    Download(String),
    Upload(String),
    AltDownload(String),
    AltUpload(String),
    Scheduler(bool),
    Start(String),
    End(String),
    Days(ScheduleDays),
    LimitUtp(bool),
    LimitLan(bool),
}

/// 設定頁「Proxy 伺服器」的輸入內容（連接埠先存成文字）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyForm {
    pub kind: ProxyKind,
    pub host: String,
    pub port: String,
    pub auth: bool,
    pub username: String,
    pub password: String,
    pub hostname_lookup: bool,
    pub bittorrent: bool,
    pub peers: bool,
    pub rss: bool,
    pub general: bool,
}

impl ProxyForm {
    fn from_settings(p: &ProxySettings) -> Self {
        ProxyForm {
            kind: p.kind,
            host: p.host.clone(),
            port: p.port.to_string(),
            auth: p.auth,
            username: p.username.clone(),
            password: p.password.clone(),
            hostname_lookup: p.hostname_lookup,
            bittorrent: p.bittorrent,
            peers: p.peers,
            rss: p.rss,
            general: p.general,
        }
    }

    /// 轉成設定；不使用 proxy 時不檢查主機與連接埠。
    fn parse(&self, saved: &ProxySettings) -> Result<ProxySettings, BackendError> {
        let port = self.port.trim().parse::<u16>().ok().filter(|&p| p > 0);
        let port = match (self.kind, port) {
            (ProxyKind::None, p) => p.unwrap_or(saved.port),
            (_, Some(p)) => p,
            (_, None) => return Err(BackendError::new("Proxy 的連接埠不正確", "請輸入 1 到 65535 之間的數字")),
        };
        if self.kind != ProxyKind::None && self.host.trim().is_empty() {
            return Err(BackendError::new(
                "沒有填 proxy 伺服器的主機",
                "請輸入主機名稱或 IP 位址，或把類型改成「不使用」",
            ));
        }
        Ok(ProxySettings {
            kind: self.kind,
            host: self.host.trim().to_string(),
            port,
            auth: self.auth,
            username: self.username.clone(),
            password: self.password.clone(),
            hostname_lookup: self.hostname_lookup,
            bittorrent: self.bittorrent,
            peers: self.peers,
            rss: self.rss,
            general: self.general,
        })
    }
}

/// 「Proxy 伺服器」的修改。
#[derive(Clone, Debug)]
pub enum ProxyChange {
    Kind(ProxyKind),
    Host(String),
    Port(String),
    Auth(bool),
    Username(String),
    Password(String),
    HostnameLookup(bool),
    BitTorrent(bool),
    Peers(bool),
    Rss(bool),
    General(bool),
}

/// 設定頁「自動新增 tracker」的輸入內容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoTrackersForm {
    pub enabled: bool,
    pub list: creator::EditorText,
    pub from_url_enabled: bool,
    pub url: String,
}

/// 設定頁「IP 過濾」的輸入內容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpFilterForm {
    pub enabled: bool,
    pub path: String,
    /// 手動封鎖的 IP，一行一個。
    pub banned: creator::EditorText,
}

/// 「IP 過濾」的修改。
#[derive(Clone, Debug)]
pub enum IpFilterChange {
    Enabled(bool),
    Path(String),
    Banned(iced::widget::text_editor::Action),
}

/// 「自動新增 tracker」的修改。
#[derive(Clone, Debug)]
pub enum AutoTrackersChange {
    Enabled(bool),
    List(iced::widget::text_editor::Action),
    FromUrl(bool),
    Url(String),
}

/// 連線設定的修改。
#[derive(Clone, Debug)]
pub enum ConnectionChange {
    Port(String),
    /// qBittorrent 的「隨機」按鈕。
    RandomPort,
    PortForwarding(bool),
    Dht(bool),
    Pex(bool),
    Lsd(bool),
    MaxChecking(String),
    Anonymous(bool),
    Proxy(ProxyChange),
}

/// qBittorrent `OptionsDialog` 的「隨機」：1024～65535 之間的連接埠。
fn random_listen_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    1024 + (h.finish() % (65535 - 1024 + 1)) as u16
}

/// 設定對話框的內容。主題、單位、動態效果按了就套用；佇列要按「完成」才送出。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsForm {
    /// 目前顯示的頁面。
    pub page: SettingsPage,
    /// 連線設定（下次啟動生效）；後端不支援時是 `None`。（下面三個比較大，放在 Box 裡。）
    pub connection: Option<Box<ConnectionForm>>,
    /// 後端沒有佇列時是 `None`（不顯示佇列區塊）。
    pub queue: Option<QueueForm>,
    /// 和 peer 連線用的協定；後端不能選時是 `None`。
    pub peer_protocol: Option<PeerProtocol>,
    /// 加密模式；後端不能選時是 `None`。
    pub encryption: Option<EncryptionMode>,
    pub rss: RssForm,
    pub search: SearchForm,
    /// 解析 peer 的國家／地區（qBittorrent「選項 → 進階 → 解析 peer 的國家」）。
    pub resolve_countries: bool,
    /// 做種限制（全域分享限制）；後端不支援時是 `None`。
    pub share_limits: Option<Box<ShareLimitsForm>>,
    /// 上傳名額（全部、每個 torrent），文字同佇列上限（-1 不限制）；後端不支援時是 `None`。
    pub upload_slots: Option<(String, String)>,
    /// 連線數上限（全部、每個 torrent），同上。
    pub connection_limits: Option<(String, String)>,
    /// 自動新增 tracker；後端不支援時是 `None`。
    pub auto_trackers: Option<Box<AutoTrackersForm>>,
    /// IP 過濾；後端不支援時是 `None`。
    pub ip_filter: Option<Box<IpFilterForm>>,
    /// 速度；後端不支援時是 `None`。
    pub speed: Option<Box<SpeedForm>>,
    /// 下載；後端不支援時是 `None`。
    pub downloads: Option<Box<DownloadsForm>>,
    /// 記錄檔（App 自己的設定，一定有）。
    pub file_log: Box<FileLogForm>,
    /// 「進階」頁的 App 設定。
    pub advanced: AdvancedPrefs,
}

/// 詳細面板表格（使用者、Tracker）的多選：同 qBittorrent 的 ExtendedSelection。鍵是每一列的識別文字。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListSelection {
    pub selected: BTreeSet<String>,
    /// Shift 選取的起點，也是鍵盤目前所在的那一列。
    pub anchor: Option<String>,
}

impl ListSelection {
    /// 點一列：單擊只選它；Ctrl 切換；Shift 從起點選到它。
    pub fn click(&mut self, keys: &[String], key: String, ctrl: bool, shift: bool) {
        let index = |k: &String| keys.iter().position(|x| x == k);
        if shift {
            if let (Some(from), Some(to)) = (self.anchor.as_ref().and_then(index), index(&key)) {
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                self.selected = keys[low..=high].iter().cloned().collect();
                return;
            }
        }
        if ctrl {
            if !self.selected.remove(&key) {
                self.selected.insert(key.clone());
            }
        } else {
            self.selected = BTreeSet::from([key.clone()]);
        }
        self.anchor = Some(key);
    }

    /// 右鍵：在沒選取的列上先只選它（在選取的列上保留多選）。
    pub fn right_press(&mut self, key: String) {
        if !self.selected.contains(&key) {
            self.selected = BTreeSet::from([key.clone()]);
            self.anchor = Some(key);
        }
    }

    /// 鍵盤：↑↓／PageUp／PageDown 移動、Home／End 到頭尾，`extend`（Shift）時延伸選取。
    pub fn navigate(&mut self, keys: &[String], key: Named, extend: bool) {
        if keys.is_empty() {
            return;
        }
        let last = keys.len() - 1;
        let current = self.anchor.as_ref().and_then(|a| keys.iter().position(|k| k == a));
        let target = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => last,
            (_, None) => 0,
            (Named::ArrowUp, Some(i)) => i.saturating_sub(1),
            (Named::PageUp, Some(i)) => i.saturating_sub(10),
            (Named::ArrowDown, Some(i)) => (i + 1).min(last),
            (_, Some(i)) => (i + 10).min(last),
        };
        if extend {
            self.selected.insert(keys[target].clone());
        } else {
            self.selected = BTreeSet::from([keys[target].clone()]);
        }
        self.anchor = Some(keys[target].clone());
    }

    /// 只留還在清單裡的。
    pub fn retain(&mut self, keys: &BTreeSet<String>) {
        self.selected.retain(|k| keys.contains(k));
        if self.anchor.as_ref().is_some_and(|a| !keys.contains(a)) {
            self.anchor = None;
        }
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    /// 照 `keys` 的順序列出選取的。
    pub fn in_order(&self, keys: &[String]) -> Vec<String> {
        keys.iter().filter(|k| self.selected.contains(*k)).cloned().collect()
    }
}

/// 「Tracker」分頁右鍵選單的項目（qBittorrent `TrackerListWidget::showTrackerListMenu`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerCommand {
    Add,
    Edit,
    Remove,
    Copy,
    ReannounceSelected,
    ReannounceAll,
}

/// 「使用者」分頁右鍵選單的項目（qBittorrent `PeerListWidget::showPeerListMenu`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerCommand {
    Add,
    Copy,
    Ban,
}

/// 命令列帶進來的是連結（磁力連結或網址）還是檔案。
fn is_link_source(source: &str) -> bool {
    let lower = source.trim().to_lowercase();
    lower.starts_with("magnet:") || lower.starts_with("http://") || lower.starts_with("https://")
}

/// 副檔名是 .torrent（只刪這種檔案）。
fn is_torrent_path(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
}

/// 第一次啟動時列表佔上下分隔的比例，以及視窗大小。
const DEFAULT_DETAILS_RATIO: f32 = 0.62;
const DEFAULT_WINDOW_SIZE: Size = Size::new(1280.0, 800.0);

/// 上限的文字：不限制寫成 -1（同 qBittorrent）。
fn limit_text(limit: Option<u32>) -> String {
    limit.map(|v| v.to_string()).unwrap_or_else(|| "-1".to_string())
}

/// 解析上限：空白、-1、∞ 表示不限制。
pub fn parse_limit(text: &str) -> Option<Option<u32>> {
    match text.trim() {
        "" | "-1" | "∞" => Some(None),
        other => other.parse::<u32>().ok().map(Some),
    }
}

/// 目前開啟的對話框。
#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    AddLink(AddForm),
    AddFile(AddForm),
    ConfirmRemove {
        ids: Vec<TorrentId>,
        delete_files: bool,
    },
    Prompt {
        kind: PromptKind,
        ids: Vec<TorrentId>,
        value: String,
    },
    /// 刪除 RSS 的 feed 或資料夾前確認。
    ConfirmRssRemove {
        path: String,
    },
    /// 「Torrent 選項」（qBittorrent `TorrentOptionsDialog`）。
    TorrentOptions(Box<TorrentOptionsForm>),
    /// 新增 tracker（qBittorrent `TrackersAdditionDialog`）：一行一個網址，也可以從網址下載清單。
    AddTrackers {
        id: TorrentId,
        text: creator::EditorText,
        list_url: String,
        downloading: bool,
    },
    /// 編輯 tracker 網址（qBittorrent `editSelectedTracker`）。
    EditTracker {
        id: TorrentId,
        old: String,
        value: String,
    },
    /// 永久封鎖使用者前確認（qBittorrent `banSelectedPeers`）。
    ConfirmBanPeers {
        ips: Vec<String>,
    },
    /// 新增使用者（qBittorrent `PeersAdditionDialog`）：一行一個「IP:連接埠」。
    AddPeers {
        id: TorrentId,
        text: creator::EditorText,
    },
    /// RSS 下載器（自動下載規則編輯器）。
    RssDownloader(Box<RuleEditor>),
    /// 搜尋外掛（安裝、啟用、移除）。
    SearchPlugins(PluginDialog),
    /// 製作 torrent。
    Creator(Box<CreatorForm>),
    /// RSS「Feed 選項」：網址與更新間隔（秒，0＝預設）。
    RssFeedOptions {
        path: String,
        url: String,
        interval: String,
    },
    Settings(SettingsForm),
    /// 個別 torrent 的分享限制（qBittorrent「Torrent 選項」裡的分享限制）。
    ShareLimits {
        ids: Vec<TorrentId>,
        form: ShareLimitsForm,
    },
    /// 新增或編輯分類（qBittorrent `TorrentCategoryDialog`）；編輯時名稱不能改。
    Category {
        name: String,
        editing: bool,
        form: ShareLimitsForm,
    },
    About,
    /// 統計（qBittorrent `StatsDialog`）。
    Statistics,
    /// 全部下載完成後的動作，倒數確認（qBittorrent `ShutdownConfirmDialog`）。
    AutoActionConfirm {
        action: crate::power::AutoAction,
        remaining: u32,
        dont_show_again: bool,
        preview: bool,
    },
    /// 設定介面鎖定密碼（qBittorrent `defineUILockPassword`）；`then_lock`：設好就鎖定（從「鎖定」
    /// 打開、還沒有密碼時）。
    LockPassword {
        password: String,
        then_lock: bool,
        show: bool,
    },
    /// 確定要清除鎖定密碼嗎（qBittorrent `clearUILockPassword`，預設按鈕是「取消」）。
    ClearLockPassword,
    /// 手動加入的 torrent 已經在清單裡：要不要合併新來源的 tracker（qBittorrent
    /// `GUIAddTorrentManager`「Torrent 已經存在」）。私人 torrent 只告知不能合併。
    MergeTrackers(crate::backend::DuplicateTorrent),
    /// 重新檢查前確認（qBittorrent `TransferListWidget::recheckSelectedTorrents`「Recheck confirmation」）。
    ConfirmRecheck {
        ids: Vec<TorrentId>,
    },
    /// 移除所有標籤前確認（qBittorrent `confirmRemoveAllTagsForSelection`）。
    ConfirmRemoveAllTags {
        ids: Vec<TorrentId>,
        tags: Vec<String>,
    },
}

/// 側欄標籤的右鍵選單項目（qBittorrent `TagFilterWidget::showMenu`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagCommand {
    Add,
    Remove,
    RemoveUnused,
    /// 對目前列表上看得到的 torrent。
    StartTorrents,
    ForceStartTorrents,
    StopTorrents,
    RemoveTorrents,
}

/// 側欄分類的右鍵選單項目（qBittorrent `CategoryFilterWidget::showMenu`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CategoryCommand {
    Add,
    AddSubcategory,
    Edit,
    Remove,
    RemoveUnused,
    /// 對目前列表上看得到的 torrent。
    StartTorrents,
    ForceStartTorrents,
    StopTorrents,
    RemoveTorrents,
}

/// 對選取的 torrent 做的操作。
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// 「Torrent 選項…」。
    TorrentOptions,
    Start,
    Stop,
    ForceStart,
    /// 預設動作（Enter／雙擊）：執行中就停止，已停止就開始。
    ToggleStartStop,
    Remove,
    RemoveWithFiles,
    Recheck,
    Reannounce,
    QueueTop,
    QueueUp,
    QueueDown,
    QueueBottom,
    SelectAll,
    CopyName,
    CopyHash,
    CopyHashV2,
    CopySavePath,
    Rename,
    NewCategory,
    SetCategory(String),
    AddTag,
    RemoveAllTags,
    Move,
    LimitDownload,
    LimitUpload,
    /// 依順序下載（開／關，套用到全部選取的 torrent）。
    SetSequential(bool),
    /// 先下載首尾 piece（開／關）。
    SetFirstLastPiece(bool),
    /// 超級做種模式（開／關）。
    SetSuperSeeding(bool),
    /// 開啟「分享限制」對話框。
    ShareLimits,
    /// 「匯出 .torrent…」。
    ExportTorrent,
}

#[derive(Clone, Debug)]
pub enum Message {
    /// 每秒一次。
    Tick,
    /// 動畫用的畫面更新（只有淡入淡出進行中才會訂閱）。
    Frame(Instant),
    SystemTheme(iced::theme::Mode),
    Keyboard(keyboard::Event),
    WindowResized(Size),
    PointerMoved(Point),
    PointerReleased,

    StatusFilterSelected(StatusFilter),
    CategorySelected(Option<String>),
    TagSelected(Option<String>),
    TrackerSelected(Option<String>),
    SearchChanged(String),

    Sort(Column),
    RowPressed(TorrentId),
    RowRightPressed(TorrentId),
    /// 「使用者」分頁的一列（鍵是「IP:連接埠」）：左鍵選取（Ctrl 切換、Shift 範圍）、右鍵先選取再開選單。
    PeerPressed(String),
    PeerRightPressed(String),
    Peers(PeerCommand),
    /// 「Tracker」分頁的一列（鍵是網址）。
    TrackerPressed(String),
    TrackerRightPressed(String),
    Trackers(TrackerCommand),
    AddTrackersText(iced::widget::text_editor::Action),
    AddTrackersListUrl(String),
    /// 「下載 tracker 清單」與結果。
    AddTrackersDownload,
    AddTrackersDownloaded(Result<String, String>),
    EditTrackerValue(String),
    AddPeersText(iced::widget::text_editor::Action),
    RowDoubleClicked(TorrentId),
    TableScrolled(scrollable::Viewport),
    ColumnResizeStart(Column),
    ToggleColumn(Column),

    Do(Action),
    TabSelected(DetailTab),
    PaneResized(pane_grid::ResizeEvent),
    FilePriority(usize, DownloadPriority),

    OpenDialog(Box<Dialog>),
    OpenGlobalLimit {
        upload: bool,
    },
    CloseDialog,
    DialogSource(String),
    DialogSavePath(String),
    DialogCategory(String),
    DialogStart(bool),
    DialogContentLayout(ContentLayout),
    DialogStopCondition(StopCondition),
    DialogDeleteFiles(bool),
    DialogValue(String),
    /// 讀取新增對話框裡那個來源的檔案清單。
    AddLoadFiles,
    AddPreviewLoaded(u64, Result<TorrentPreview, BackendError>),
    AddToggleFile(usize),
    /// 全選（true）或全不選（false）。
    AddSelectAll(bool),
    SettingsQueueEnabled(bool),
    SettingsQueueLimit(QueueLimit, String),
    SettingsPeerProtocol(PeerProtocol),
    SettingsEncryption(EncryptionMode),
    SettingsResolveCountries(bool),
    /// 「設定 → 進階」的 App 設定。
    SettingsAdvanced(AdvancedChange),
    SettingsPage(SettingsPage),
    SettingsAutoTrackers(AutoTrackersChange),
    SettingsIpFilter(IpFilterChange),
    SettingsConnection(ConnectionChange),
    SettingsSpeed(SpeedChange),
    SettingsDownloads(DownloadsChange),
    SettingsFileLog(FileLogChange),
    TorrentOptions(TorrentOptionsChange),
    /// 「工具 → 下載完成後」。
    SetAutoAction(crate::power::AutoAction),
    /// 確認對話框的「不要再顯示」（只有「結束」有）。
    AutoActionDontShow(bool),
    /// 確認對話框的「立即…」。
    AutoActionNow,
    /// 測試郵件寄完了（每一組收件人一個結果）。
    TestMailSent(Vec<Result<(), String>>),
    /// 監視的資料夾檢查完了。
    WatchScanned(Box<crate::watch::ScanResult>),
    Log(LogMessage),
    /// 上傳名額：`true` 是每個 torrent，`false` 是全部。
    SettingsUploadSlots(bool, String),
    /// 連線數上限：`true` 是每個 torrent，`false` 是全部。
    SettingsConnectionLimits(bool, String),
    /// 側欄分類的右鍵選單（對象是目前選取的分類）。
    Category(CategoryCommand),
    /// 側欄標籤的右鍵選單（對象是目前選取的標籤）。
    Tag(TagCommand),
    /// 分類對話框的名稱。
    CategoryName(String),
    /// 分享限制表單（設定頁或「分享限制」對話框，看目前開的是哪一個）。
    ShareLimitChoice(ShareLimitKind, LimitChoice),
    ShareLimitValue(ShareLimitKind, String),
    ShareLimitMode(crate::model::share_limits::ShareLimitsMode),
    ShareLimitAction(crate::model::share_limits::ShareLimitAction),
    /// IP 地理位置資料庫下載完成（新的資料庫；沒有比較新時是 `None`）。第二個值：是不是使用者剛開啟設定。
    GeoIpUpdated(Result<Option<Arc<crate::geoip::GeoIpDatabase>>, crate::geoip::UpdateError>, bool),
    DialogSubmit,

    SetTheme(ThemePref),
    SetUnits(UnitSystem),
    SetReduceMotion(bool),
    ToggleToolbar,
    ToggleSidebar,
    ToggleDetails,
    ToggleStatusBar,
    /// 「檢視 → 在標題列顯示速度」。
    ToggleSpeedInTitle,
    /// 「檢視 → 鎖定 qbt-rs」（Ctrl+L）。
    Lock,
    /// 「檢視 → 鎖定密碼 → 設定密碼…」。
    OpenLockPassword,
    LockPasswordInput(String),
    /// 「顯示密碼」（設定密碼的對話框與鎖定畫面）。
    ShowLockPassword(bool),
    /// 「檢視 → 鎖定密碼 → 清除密碼…」。
    OpenClearLockPassword,
    /// 「Torrent 已經存在」詢問框的回答：是否合併 tracker。
    MergeTrackersAnswer(bool),
    /// 確認清除。
    ClearLockPassword,
    /// 鎖定畫面的密碼輸入與「解鎖」。
    UnlockInput(String),
    Unlock,
    ToggleAltSpeed,

    MenuOpen(MenuId),
    /// 滑鼠移到根項目上：開著選單時切換過去。
    MenuHover(MenuId),
    MenuClose,
    MenuHighlight(usize),
    MenuSubOpen(usize),
    MenuSubHighlight(usize),
    /// 選了選單裡的項目：先關閉選單再執行。
    MenuPick(Box<Message>),
    Rss(RssMessage),
    RuleEditor(RuleMessage),
    Search(SearchMessage),
    /// 「HTTP 來源」分頁的新增／編輯／移除。
    WebSeed(WebSeedMessage),
    /// 製作 torrent 對話框。
    Creator(CreatorMessage),
    /// 「Feed 選項」對話框的兩個欄位。
    RssFeedOptionsUrl(String),
    RssFeedOptionsInterval(String),
    SetPage(Page),

    DismissNotice,
    Exit,
    /// 引擎停止了：真的結束。
    ExitNow,
    /// 下載進度寫進磁碟了：執行電腦的動作（關機、睡眠等）。
    RunAutoAction(crate::power::AutoAction),
    /// 使用者按了視窗的關閉鈕。
    /// 另一份 qbt-rs 送來的命令列參數（空的表示只要叫出視窗）。
    Instance(Vec<String>),
    WindowCloseRequested(window::Id),
    WindowClosed(window::Id),
    SetCloseToTray(bool),
    Tray(TrayMessage),
    TakeScreenshot,
    ScreenshotTaken(window::Screenshot),
    Noop,
}

/// 側欄各篩選項目的數量。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counts {
    pub total: usize,
    /// 順序同 `StatusFilter::ALL`。
    pub status: [usize; 14],
    pub categories: Vec<(String, usize)>,
    pub uncategorized: usize,
    pub tags: Vec<(String, usize)>,
    pub untagged: usize,
    pub trackers: Vec<(String, usize)>,
    pub trackerless: usize,
}

/// 一欄的顯示狀態。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnState {
    pub column: Column,
    pub width: f32,
    pub visible: bool,
}

/// 「HTTP 來源」分頁的操作（qBittorrent PropertiesWidget 的 HTTP 來源右鍵選單：新增網頁種子、
/// 複製網址、編輯網址、移除）。
#[derive(Clone, Debug, PartialEq)]
pub enum WebSeedMessage {
    Input(String),
    /// 新增（或編輯中時：換成輸入的網址）。
    Submit,
    /// 把這個網址放進輸入框編輯。
    Edit(String),
    CancelEdit,
    Remove(String),
    Copy(String),
}

/// 「HTTP 來源」分頁的輸入框。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebSeedForm {
    pub input: String,
    /// 正在編輯的網址（送出時先移除它再新增輸入的網址）。
    pub editing: Option<String>,
}

/// 目前選取的 torrent 的詳細資料（只在選取改變或 Tick 時向後端取一次）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailData {
    pub id: Option<TorrentId>,
    pub details: Option<TorrentDetails>,
    pub peers: Vec<PeerInfo>,
    pub files: Vec<FileEntry>,
    pub web_seeds: Vec<WebSeedEntry>,
}

/// 正在拖曳調整寬度的欄位。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Resize {
    column: Column,
    /// 開始拖曳時的游標 x 座標（第一次收到游標位置時才知道）。
    origin_x: Option<f32>,
    origin_width: f32,
}

pub struct App {
    pub backend: Arc<dyn TorrentBackend>,
    pub capabilities: Capabilities,
    revision: Revision,

    pub torrents: HashMap<TorrentId, TorrentSnapshot>,
    /// 套用篩選與排序之後的顯示順序。
    pub order: Vec<TorrentId>,
    pub counts: Counts,
    pub session: SessionStats,
    /// 最近的全域速率（下載, 上傳），每秒一筆，最多保留 `SPEED_HISTORY_SECS` 筆。
    pub speed_history: VecDeque<(u64, u64)>,
    pub categories: Vec<String>,
    pub tags: Vec<String>,

    pub filter: TorrentFilter,
    pub search: String,
    pub sort: SortSpec,
    pub columns: Vec<ColumnState>,

    pub selection: HashSet<TorrentId>,
    /// 鍵盤游標所在的列。
    pub cursor: Option<TorrentId>,
    /// Shift 範圍選取的起點。
    anchor: Option<TorrentId>,
    /// 「使用者」分頁選取的 peer（「IP:連接埠」）與「Tracker」分頁選取的 tracker（網址）。
    pub peer_list: ListSelection,
    pub tracker_list: ListSelection,
    pub focus: FocusArea,
    /// 側欄最後點的是哪一區的右鍵選單（分類或標籤）；Menu 鍵開這一份。狀態、Tracker 沒有右鍵選單。
    sidebar_menu: Option<MenuId>,
    modifiers: Modifiers,

    pub scroll: scrollable::AbsoluteOffset,
    table_viewport_height: Option<f32>,
    /// 列表內容區在視窗裡的位置（捲動時由 iced 回報），用來決定鍵盤開啟的右鍵選單放在哪裡。
    pub table_viewport: Option<iced::Rectangle>,
    pub window_size: Size,
    resizing: Option<Resize>,

    pub panes: pane_grid::State<PaneKind>,
    /// 列表與詳細面板之間的分隔線，以及列表佔的比例（保存用）。
    details_split: Option<pane_grid::Split>,
    details_ratio: f32,
    pub active_tab: DetailTab,
    pub detail: DetailData,

    pub settings: Settings,
    /// 保存介面設定的資料夾（mock 模式是 `None`）與上次寫入的內容（有變才寫）。
    ui_state_dir: Option<PathBuf>,
    saved_ui: Option<crate::ui_state::UiState>,
    system_mode: iced::theme::Mode,
    light_theme: Theme,
    dark_theme: Theme,

    /// 全部下載完成後的動作（qBittorrent「工具 → 下載完成後」）與「結束」不再確認。
    pub auto_action: crate::power::AutoAction,
    pub dont_confirm_auto_exit: bool,
    /// 「設定 → 進階」裡 App 自己存的設定。
    pub advanced: AdvancedPrefs,
    /// 記錄檔的設定（存在 ui.json）。
    pub file_log: crate::file_logger::FileLogSettings,
    /// 介面鎖定密碼（「salt:key」，見 `crate::password`）；沒設定是 `None`。存在 ui.json。
    pub lock_password: Option<String>,
    /// 介面鎖住了（qBittorrent `m_uiLocked`）：整個視窗換成鎖定畫面，快捷鍵與通知區域選單停用。
    pub locked: bool,
    pub unlock_input: String,
    pub unlock_error: Option<String>,
    pub unlock_show: bool,
    /// 設定密碼的對話框送出後要鎖定（從「鎖定」打開、還沒有密碼時）。
    lock_after_submit: bool,
    /// 正在結束：引擎停止後才真的結束（`Message::ExitNow`）。
    exiting: bool,
    /// 這次輪詢剛好全部下載完成（下一次 Tick 處理）。
    all_finished: bool,
    /// 確認對話框出現時原本開著的對話框（取消後放回去）。
    stashed_dialog: Option<Box<Dialog>>,
    /// 監視資料夾：讀不懂的 .torrent 試了幾次（檢查中是 `None`）與距離上次檢查幾秒。
    watch_state: Option<crate::watch::WatchState>,
    watch_ticks: u32,
    /// 執行紀錄分頁。
    pub log_page: LogPageState,
    pub dialog: Option<Dialog>,
    /// 從命令列開啟、還在等新增對話框的 torrent（一次顯示一個，同 qBittorrent 每個檔案一個對話框）。
    pub queued_adds: VecDeque<String>,
    /// 等著詢問是否合併 tracker 的重複 torrent（有其他對話框開著時先排隊）。
    pub queued_duplicates: VecDeque<crate::backend::DuplicateTorrent>,
    pub menu: Option<MenuState>,
    /// 顯示在狀態列上方的訊息（錯誤或提示）。
    pub notice: Option<String>,
    /// 狀態剛改變的 torrent：淡入動畫的開始時間。
    flash: HashMap<TorrentId, Instant>,
    now: Instant,

    screenshot: Option<PathBuf>,
    /// `--select`：真正的引擎啟動需要一點時間，等清單有資料再選取。
    startup_select: Option<usize>,

    /// 主視窗；縮到通知區域時是 `None`。
    pub window: Option<window::Id>,
    /// 要不要啟動通知區域圖示（`--no-tray`、截圖模式時關閉）。
    tray_enabled: bool,
    /// 通知區域圖示；還沒出現或無法使用時是 `None`。
    tray: Option<TrayHandle>,
    /// 上次送給圖示的狀態（有變才再送；`None` 表示還沒送過）。
    tray_state: Option<TrayState>,

    /// RSS（里程碑 6）。
    pub rss: crate::rss::Rss,
    pub rss_page: RssPageState,
    /// 目前顯示的分頁（傳輸／搜尋／RSS）。
    pub page: Page,

    /// 搜尋引擎（里程碑 6）。
    pub search_engine: crate::search::SearchEngine,
    pub search_page: SearchPageState,
    pub web_seed_form: WebSeedForm,
    /// 搜尋設定與搜尋紀錄（qBittorrent 的 SearchUI/）。
    pub search_settings: crate::search::storage::SearchSettings,
    pub search_history: Vec<String>,
    /// 主視窗顯示搜尋分頁（「檢視 → 搜尋引擎」，同 qBittorrent 預設關閉）。
    pub search_widget: bool,
    /// 存「顯示搜尋分頁」設定的資料夾（mock 模式不存）。
    search_data_dir: Option<PathBuf>,

    /// 解析 peer 的國家／地區（預設關閉，同 qBittorrent）；mock 模式開啟，顯示範例國家。
    pub resolve_countries: bool,
    /// IP 地理位置資料庫；還沒載入或關閉時是 `None`。
    geoip: Option<Arc<crate::geoip::GeoIpDatabase>>,
    /// 資料庫與設定放的資料夾（mock 模式是 `None`，不讀檔也不下載）。
    geoip_dir: Option<PathBuf>,
    /// 正在下載資料庫。
    geoip_updating: bool,
    /// 設定對話框剛改了「解析 peer 的國家」：送出後要載入或下載資料庫。
    geoip_changed: bool,
}

impl App {
    pub fn boot(options: Options) -> (App, Task<Message>) {
        let backend: Arc<dyn TorrentBackend> = match &options.backend {
            BackendChoice::Mock => Arc::new(MockBackend::new(options.seed, options.mock_count)),
            BackendChoice::Librqbit(config) => Arc::new(LibrqbitBackend::start(config.clone())),
        };
        // 搜尋引擎：nova3 放在資料資料夾；mock 模式不執行 Python，用範例結果。
        let (search, search_error, search_widget) = match &options.backend {
            BackendChoice::Mock => (crate::search::SearchEngine::new(None).0, None, true),
            BackendChoice::Librqbit(config) => {
                let (engine, error) = crate::search::SearchEngine::new(Some(&config.data_dir));
                let widget = std::fs::read_to_string(config.data_dir.join("search_widget.txt"))
                    .is_ok_and(|t| t.trim() == "true");
                (engine, error, widget)
            }
        };
        let search_data_dir = match &options.backend {
            BackendChoice::Librqbit(config) => Some(config.data_dir.clone()),
            BackendChoice::Mock => None,
        };
        // RSS 和引擎無關，存在資料資料夾的 rss.sqlite；mock 模式用範例資料、不存檔。
        let (rss, rss_error) = match &options.backend {
            BackendChoice::Mock => (crate::rss::Rss::demo(rss_page::unix_ms()), None),
            BackendChoice::Librqbit(config) => crate::rss::Rss::load(Some(&config.data_dir)),
        };

        let (mut panes, table_pane) = pane_grid::State::new(PaneKind::Table);
        let details_split =
            panes.split(pane_grid::Axis::Horizontal, table_pane, PaneKind::Details).map(|(_, split)| split);
        if let Some(split) = details_split {
            panes.resize(split, DEFAULT_DETAILS_RATIO);
        }
        // 上次保存的介面設定（mock 模式不讀也不存）。
        let ui_state_dir = match &options.backend {
            BackendChoice::Librqbit(config) => Some(config.data_dir.clone()),
            BackendChoice::Mock => None,
        };

        let mut app = App {
            capabilities: backend.capabilities(),
            backend,
            revision: 0,
            torrents: HashMap::new(),
            order: Vec::new(),
            counts: Counts::default(),
            session: SessionStats::default(),
            speed_history: VecDeque::with_capacity(size::SPEED_HISTORY_SECS),
            categories: Vec::new(),
            tags: Vec::new(),
            filter: TorrentFilter::default(),
            search: String::new(),
            sort: SortSpec { column: Column::QueuePosition, ..SortSpec::default() },
            columns: Column::ALL
                .iter()
                .map(|c| ColumnState { column: *c, width: theme::column_width(*c), visible: c.default_visible() })
                .collect(),
            selection: HashSet::new(),
            cursor: None,
            anchor: None,
            peer_list: ListSelection::default(),
            tracker_list: ListSelection::default(),
            focus: FocusArea::Table,
            sidebar_menu: None,
            modifiers: Modifiers::default(),
            scroll: scrollable::AbsoluteOffset::default(),
            table_viewport_height: None,
            table_viewport: None,
            window_size: options.window_size.unwrap_or(DEFAULT_WINDOW_SIZE),
            resizing: None,
            panes,
            details_split,
            details_ratio: DEFAULT_DETAILS_RATIO,
            active_tab: options.tab.unwrap_or(DetailTab::General),
            detail: DetailData::default(),
            settings: Settings { theme: options.theme.unwrap_or(ThemePref::System), ..Settings::default() },
            ui_state_dir,
            saved_ui: None,
            system_mode: iced::theme::Mode::None,
            light_theme: theme::LIGHT.to_iced_theme(),
            dark_theme: theme::DARK.to_iced_theme(),
            log_page: LogPageState::default(),
            auto_action: crate::power::AutoAction::Disabled,
            dont_confirm_auto_exit: false,
            advanced: AdvancedPrefs::default(),
            file_log: crate::file_logger::FileLogSettings::default(),
            lock_password: None,
            locked: false,
            unlock_input: String::new(),
            unlock_error: None,
            unlock_show: false,
            lock_after_submit: false,
            exiting: false,
            all_finished: false,
            stashed_dialog: None,
            watch_state: Some(Default::default()),
            watch_ticks: 0,
            dialog: None,
            queued_adds: VecDeque::new(),
            queued_duplicates: VecDeque::new(),
            menu: None,
            notice: None,
            flash: HashMap::new(),
            now: Instant::now(),
            tray_enabled: options.tray && options.screenshot.is_none(),
            screenshot: options.screenshot,
            startup_select: options.select,
            window: None,
            tray: None,
            tray_state: None,
            rss,
            rss_page: RssPageState::default(),
            page: Page::Transfers,
            search_engine: search,
            search_page: SearchPageState::default(),
            web_seed_form: WebSeedForm::default(),
            search_settings: Default::default(),
            search_history: Vec::new(),
            search_widget,
            search_data_dir: None,
            resolve_countries: false,
            geoip: None,
            geoip_dir: None,
            geoip_updating: false,
            geoip_changed: false,
        };
        if let Some(error) = search_error {
            app.notice = Some(error);
        }
        if matches!(options.backend, BackendChoice::Mock) {
            app.search_demo();
        }
        if let Some(error) = rss_error {
            app.report(&error);
        }
        // 同 qBittorrent `AutoDownloader::startProcessing`：啟動時處理還沒讀過的文章。
        app.rss_process_unread();
        // 截圖模式不下載資料庫（只讀現有的檔案）。
        let geoip_download = app.screenshot.is_none();
        match &options.backend {
            BackendChoice::Mock => app.resolve_countries = true,
            BackendChoice::Librqbit(config) => {
                app.geoip_dir = Some(config.data_dir.clone());
                app.resolve_countries = crate::geoip::load_setting(&config.data_dir);
            }
        }
        let geoip_task = app.geoip_configure(false, geoip_download);
        app.search_data_dir = search_data_dir;
        app.load_search_state();
        app.restore_ui_state(options.theme, options.tab, options.window_size);
        // 截圖檢查用：--page log 時打開執行紀錄。
        if options.page == Page::Log {
            app.log_page.enabled = true;
            app.log_page.sync();
        }
        let page_available = match options.page {
            Page::Transfers => true,
            Page::Search => app.search_widget,
            Page::Rss => app.rss.settings.show_widget,
            Page::Log => app.log_page.enabled,
        };
        if page_available {
            app.page = options.page;
            // 截圖檢查用：RSS 分頁時 `--select` 選「全部」裡的第幾篇文章。
            if let (Page::Rss, Some(index)) = (app.page, options.select) {
                app.rss_page.selection = RssSelection::All;
                let picked = app.rss_visible_articles().get(index).map(|(f, a)| (f.uid.clone(), a.id.clone()));
                app.rss_page.article = picked;
            }
        }

        app.add_from_command_line(&options.add);

        app.refresh();
        app.push_speed_sample();

        let mut startup_menu = None;
        if let Some(root) = options.menu {
            match root {
                // RSS 的右鍵選單要先查列表的位置（在視窗開啟、版面排好之後）。
                MenuId::RssFeed => {
                    app.rss_page.focus_feeds = true;
                    startup_menu = Some(root);
                }
                MenuId::RssArticle => startup_menu = Some(root),
                MenuId::Trackers => {
                    // 截圖檢查用（搭配 --select 與 --tab trackers）：選前兩個 tracker，再開選單。
                    app.focus = FocusArea::Details;
                    let keys = app.tracker_keys();
                    app.tracker_list.selected = keys.iter().take(2).cloned().collect();
                    app.tracker_list.anchor = keys.get(1).cloned();
                    app.open_menu_with_keyboard(root);
                }
                MenuId::Peers => {
                    // 截圖檢查用（搭配 --select 與 --tab peers）：選前兩個使用者，再開選單。
                    app.focus = FocusArea::Details;
                    app.peer_list.selected = app.detail.peers.iter().take(2).map(PeerInfo::address).collect();
                    app.peer_list.anchor = app.detail.peers.first().map(PeerInfo::address);
                    app.open_menu_with_keyboard(root);
                }
                MenuId::Category => {
                    // 截圖檢查用：先選第一個子分類。
                    app.filter.category = app.categories.iter().find(|c| c.contains('/')).cloned();
                    app.open_menu_with_keyboard(root);
                }
                _ => app.open_menu_with_keyboard(root),
            }
        }
        if let Some(start) = options.dialog {
            let dialog = match start {
                StartDialog::AddLink => {
                    // 截圖檢查用：填一個範例磁力連結，開啟後自動讀取檔案清單。
                    let mut dialog = app.new_add_dialog(true);
                    if let Dialog::AddLink(form) = &mut dialog {
                        form.source = "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=範例影集".into();
                    }
                    Some(dialog)
                }
                StartDialog::Remove => {
                    let ids = app.selected_ids();
                    (!ids.is_empty()).then_some(Dialog::ConfirmRemove { ids, delete_files: true })
                }
                StartDialog::Settings => {
                    let mut dialog = app.new_settings_dialog();
                    if let Dialog::Settings(form) = &mut dialog {
                        form.page = options.settings_page;
                    }
                    Some(dialog)
                }
                StartDialog::About => Some(Dialog::About),
                StartDialog::RssDownloader => Some(Dialog::RssDownloader(Box::new(RuleEditor::new(&app.rss)))),
                StartDialog::SearchPlugins => Some(Dialog::SearchPlugins(PluginDialog::default())),
                StartDialog::Creator => Some(Dialog::Creator(Box::default())),
                StartDialog::Category => {
                    // 截圖檢查用：編輯第一個子分類（「預設」說明用父分類的設定）。
                    app.filter.category = app.categories.iter().find(|c| c.contains('/')).cloned();
                    let _ = app.category_command(CategoryCommand::Edit);
                    app.dialog.take()
                }
                StartDialog::Statistics => Some(Dialog::Statistics),
                // 截圖檢查用：只是預覽，不會倒數，也不會真的關機。
                StartDialog::AutoConfirm => Some(Dialog::AutoActionConfirm {
                    action: crate::power::AutoAction::Shutdown,
                    remaining: crate::power::CONFIRM_SECONDS,
                    dont_show_again: false,
                    preview: true,
                }),
                StartDialog::TorrentOptions => {
                    let ids = app.selected_ids();
                    let _ = app.open_torrent_options(ids);
                    app.dialog.take()
                }
                StartDialog::LockPassword => {
                    Some(Dialog::LockPassword { password: "密".into(), then_lock: true, show: false })
                }
                StartDialog::ConfirmRecheck => {
                    Some(Dialog::ConfirmRecheck { ids: app.order.iter().take(3).cloned().collect() })
                }
                StartDialog::MergeTrackers => Some(Dialog::MergeTrackers(crate::backend::DuplicateTorrent {
                    name: app.order.first().and_then(|id| app.torrent(id)).map(|t| t.name.clone()).unwrap_or_default(),
                    private: false,
                    merge_default: false,
                    request: AddRequest {
                        source: AddSource::Url("magnet:?xt=urn:btih:0000000000000000000000000000000000000000".into()),
                        save_path: String::new(),
                        category: String::new(),
                        tags: Vec::new(),
                        stopped: false,
                        only_files: None,
                        share_limits: Default::default(),
                        content_layout: None,
                        stop_condition: None,
                        merge_trackers: crate::backend::MergeTrackers::Ask,
                    },
                })),
                StartDialog::Locked => {
                    app.lock_password = crate::password::generate("screenshot");
                    app.locked = app.lock_password.is_some();
                    app.unlock_input = "錯的".into();
                    app.unlock_error = Some("密碼不正確，請再輸入一次".to_string());
                    None
                }
                StartDialog::ShareLimits => {
                    let ids = app.selected_ids();
                    let form = ShareLimitsForm::from_limits(
                        &ids.first().and_then(|id| app.torrent(id)).map(|t| t.share_limits).unwrap_or_default(),
                    );
                    (!ids.is_empty()).then_some(Dialog::ShareLimits { ids, form })
                }
            };
            app.dialog = dialog;
        }

        // daemon 不會自己開視窗：先開主視窗，後面的工作（焦點、截圖）才有對象。
        let mut tasks = vec![app.open_window(), iced::system::theme().map(Message::SystemTheme), geoip_task];
        if options.dialog == Some(StartDialog::AddLink) {
            tasks.push(app.update(Message::AddLoadFiles));
        }
        tasks.push(app.next_queued_add());
        if !matches!(options.backend, BackendChoice::Mock) {
            tasks.push(app.load_search_plugins());
        }
        if startup_menu.is_some() {
            tasks.push(Task::perform(async { tokio::time::sleep(Duration::from_millis(800)).await }, |_| {
                Message::Rss(RssMessage::OpenContextMenu)
            }));
        }
        if app.screenshot.is_some() {
            tasks.push(Task::perform(async { tokio::time::sleep(Duration::from_millis(2500)).await }, |_| {
                Message::TakeScreenshot
            }));
        }
        (app, Task::batch(tasks))
    }

    pub fn title(&self, _window: window::Id) -> String {
        // qBittorrent「自訂應用程式執行個體名稱」：接在視窗標題後面。
        let name = match self.advanced.instance_name.trim() {
            "" => format!("qbt-rs {}", env!("CARGO_PKG_VERSION")),
            instance => format!("qbt-rs {} - {instance}", env!("CARGO_PKG_VERSION")),
        };
        if self.settings.speed_in_title {
            // qBittorrent `refreshWindowTitle`：「[D: 下載速率, U: 上傳速率] 標題」。
            let units = self.settings.units;
            format!(
                "[下載 {}，上傳 {}] {name}",
                format::format_speed(Some(self.session.download_rate), units),
                format::format_speed(Some(self.session.upload_rate), units)
            )
        } else {
            name
        }
    }

    /// 每秒：每 10 秒在背景執行緒看一次監視的資料夾（qBittorrent `TorrentFilesWatcher` 的 `WATCH_INTERVAL`）。
    fn watch_tick(&mut self) -> Task<Message> {
        self.watch_ticks += 1;
        if u64::from(self.watch_ticks) < crate::watch::WATCH_INTERVAL.as_secs() {
            return Task::none();
        }
        let Some(downloads) = self.backend.download_settings().filter(|d| !d.watched_folders.is_empty()) else {
            return Task::none();
        };
        let Some(mut state) = self.watch_state.take() else { return Task::none() };
        self.watch_ticks = 0;
        Task::perform(
            async move {
                let scan = move || {
                    let (found, log) = crate::watch::scan(&downloads.watched_folders, &downloads.save_path, &mut state);
                    crate::watch::ScanResult { state, found, log }
                };
                tokio::task::spawn_blocking(scan).await.unwrap_or_default()
            },
            |result| Message::WatchScanned(Box::new(result)),
        )
    }

    /// 把監視的資料夾裡找到的 torrent 直接加入（不顯示新增對話框，同 qBittorrent）。
    pub(super) fn watch_scanned(&mut self, result: crate::watch::ScanResult) {
        use crate::log::{log_msg, MsgType};
        use crate::watch::Found;
        self.watch_state = Some(result.state);
        for line in result.log {
            log_msg(line, MsgType::Warning);
        }
        let stopped = self.backend.download_settings().is_some_and(|d| d.add_stopped);
        let mut added = false;
        for found in result.found {
            let (source, save_path, category, shown) = match found {
                Found::Torrent { name, data, save_path, category } => {
                    (AddSource::Bytes { name: name.clone(), data }, save_path, category, name)
                }
                Found::Magnet { link, save_path, category } => {
                    (AddSource::Url(link.clone()), save_path, category, link)
                }
            };
            let request = AddRequest {
                source,
                save_path,
                category,
                tags: Vec::new(),
                stopped,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                // 同 qBittorrent：自動加入的不問，照設定。
                merge_trackers: crate::backend::MergeTrackers::Auto,
            };
            match self.backend.execute(Command::Add(request)) {
                Ok(()) => {
                    added = true;
                    log_msg(format!("從監視的資料夾加入「{shown}」"), MsgType::Normal);
                }
                Err(e) => log_msg(format!("無法從監視的資料夾加入「{shown}」：{}", e.message()), MsgType::Warning),
            }
        }
        if added {
            self.refresh();
        }
    }

    /// 每秒：全部下載完成時開始確認，確認對話框倒數，時間到就執行（qBittorrent `allTorrentsFinished`、
    /// `ShutdownConfirmDialog::updateSeconds`）。
    fn auto_action_tick(&mut self) -> Task<Message> {
        use crate::power::{AutoAction, CONFIRM_SECONDS};
        if std::mem::take(&mut self.all_finished) && self.auto_action != AutoAction::Disabled {
            crate::log::log_msg("全部下載完成", crate::log::MsgType::Normal);
            if self.auto_action == AutoAction::Exit && self.dont_confirm_auto_exit {
                return self.perform_auto_action(AutoAction::Exit);
            }
            if !matches!(self.dialog, Some(Dialog::AutoActionConfirm { .. })) {
                self.stashed_dialog = self.dialog.take().map(Box::new);
                self.menu = None;
                self.dialog = Some(Dialog::AutoActionConfirm {
                    action: self.auto_action,
                    remaining: CONFIRM_SECONDS,
                    dont_show_again: false,
                    preview: false,
                });
            }
            // 縮到通知區域時也要看得到確認（qBittorrent 的確認是獨立、置頂的視窗）。
            if self.window.is_none() {
                return self.open_window();
            }
            return Task::none();
        }
        if let Some(Dialog::AutoActionConfirm { action, remaining, preview: false, .. }) = &mut self.dialog {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                let action = *action;
                return self.accept_auto_action(action);
            }
        }
        Task::none()
    }

    /// 確認（按下按鈕或倒數結束）。
    fn accept_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if let Some(Dialog::AutoActionConfirm { dont_show_again, .. }) = &self.dialog {
            // 同 qBittorrent `ShutdownConfirmDialog::accept`：記下「不要再顯示」。
            self.dont_confirm_auto_exit = *dont_show_again;
        }
        self.dialog = None;
        self.stashed_dialog = None;
        self.perform_auto_action(action)
    }

    fn perform_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if action.is_system() {
            // 同 qBittorrent：電腦的動作做完一次就關掉，下次不會自動再做。
            self.auto_action = crate::power::AutoAction::Disabled;
            self.save_ui_state();
            self.backend.save_before_exit();
            crate::file_logger::flush();
            // 關機時系統會直接結束程式：先把下載進度寫進磁碟（不停止，動作失敗時還能繼續下載）。
            return Task::perform(self.backend.flush(), move |()| Message::RunAutoAction(action));
        }
        self.exit()
    }

    fn run_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if let Err(why) = crate::power::run(action) {
            let text = format!("無法{}：{why}。請手動操作，或確認系統允許這個帳號{}。", action.label(), action.label());
            crate::log::log_msg(text.clone(), crate::log::MsgType::Critical);
            self.notice = Some(text);
            return Task::none();
        }
        self.exit()
    }

    /// 鎖住介面（qBittorrent `on_actionLock_triggered`）：關掉選單，有通知區域就縮進去；視窗再打開時
    /// 是鎖定畫面。開著的對話框留著，解鎖後還在。
    fn lock(&mut self) -> Task<Message> {
        if self.lock_password.is_none() {
            return Task::none();
        }
        self.locked = true;
        self.menu = None;
        self.unlock_input.clear();
        self.unlock_error = None;
        self.unlock_show = false;
        self.save_ui_state();
        let hide = if self.tray.is_some() && self.window.is_some() { self.hide_window() } else { Task::none() };
        Task::batch([hide, operation::focus(Id::new(UNLOCK_INPUT_ID)), self.sync_tray()])
    }

    /// 鎖定畫面按「解鎖」（qBittorrent `unlockUI`）。
    fn unlock(&mut self) -> Task<Message> {
        if !self.locked {
            return Task::none();
        }
        let input = std::mem::take(&mut self.unlock_input);
        if self.lock_password.as_deref().is_some_and(|secret| crate::password::verify(secret, &input)) {
            self.locked = false;
            self.unlock_error = None;
            self.save_ui_state();
            let next = self.next_queued_add();
            return Task::batch([self.sync_tray(), next]);
        }
        self.unlock_error = Some("密碼不正確，請再輸入一次".to_string());
        operation::focus(Id::new(UNLOCK_INPUT_ID))
    }

    /// 送出對話框之後的事：設定頁可能要下載 GeoIP；設好鎖定密碼可能要接著鎖。
    fn after_submit(&mut self) -> Task<Message> {
        let lock = if std::mem::take(&mut self.lock_after_submit) { self.lock() } else { Task::none() };
        Task::batch([self.geoip_after_settings(), lock])
    }

    /// 結束程式前先保存介面設定，關掉視窗，停止引擎（暫停每個 torrent、把下載進度寫進磁碟），
    /// 停好才真的結束（`Message::ExitNow`）。
    fn exit(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.exiting, true) {
            return Task::none();
        }
        self.save_ui_state();
        self.backend.save_before_exit();
        crate::file_logger::flush();
        self.menu = None;
        let close = self.window.take().map_or_else(Task::none, window::close);
        Task::batch([close, Task::perform(self.backend.shutdown(), |()| Message::ExitNow)])
    }

    /// 目前要保存的介面狀態。
    fn ui_state(&self) -> crate::ui_state::UiState {
        crate::ui_state::UiState {
            settings: self.settings,
            log_enabled: self.log_page.enabled,
            log_types: self.log_page.types,
            columns: self.columns.clone(),
            sort: self.sort,
            details_ratio: self.details_ratio,
            detail_tab: self.active_tab,
            window_size: self.window_size,
            auto_action: self.auto_action,
            dont_confirm_auto_exit: self.dont_confirm_auto_exit,
            advanced: self.advanced.clone(),
            file_log: self.file_log.clone(),
            lock_password: self.lock_password.clone(),
            locked: self.locked,
        }
    }

    /// 套用上次保存的介面設定；命令列指定的主題、分頁、視窗大小優先。
    fn restore_ui_state(&mut self, theme: Option<ThemePref>, tab: Option<DetailTab>, window_size: Option<Size>) {
        let Some(dir) = self.ui_state_dir.clone() else { return };
        let current = self.ui_state();
        if let Some(value) = crate::ui_state::load(&dir) {
            let s = crate::ui_state::UiState::from_json(&value, &current);
            self.settings = Settings { theme: theme.unwrap_or(s.settings.theme), ..s.settings };
            self.log_page.enabled = s.log_enabled;
            self.log_page.types = s.log_types;
            self.columns = s.columns;
            self.sort = s.sort;
            self.auto_action = s.auto_action;
            self.dont_confirm_auto_exit = s.dont_confirm_auto_exit;
            self.advanced = s.advanced;
            self.file_log = s.file_log;
            self.lock_password = s.lock_password;
            // 沒有密碼就沒辦法解鎖：不鎖。
            self.locked = s.locked && self.lock_password.is_some();
            self.details_ratio = s.details_ratio;
            if let Some(split) = self.details_split {
                self.panes.resize(split, s.details_ratio);
            }
            if tab.is_none() {
                self.active_tab = s.detail_tab;
            }
            if window_size.is_none() {
                self.window_size = s.window_size;
            }
        }
        self.saved_ui = Some(self.ui_state());
        // 同 qBittorrent：啟動時就開始寫記錄檔（預設開啟）。
        self.apply_file_log();
    }

    /// 資料目錄（mock 模式沒有）。
    pub fn data_dir(&self) -> Option<&std::path::Path> {
        self.ui_state_dir.as_deref()
    }

    /// 照 `self.file_log` 開關記錄檔。mock 模式沒有資料目錄，不寫；測試時也不動全域的記錄檔
    /// （其他測試同時在寫紀錄，記錄檔本身在 `file_logger` 的測試裡測）。
    fn apply_file_log(&self) {
        if let Some(dir) = &self.ui_state_dir {
            if !cfg!(test) {
                crate::file_logger::apply(&self.file_log, dir);
            }
        }
    }

    /// 介面設定有變就寫入（每秒檢查一次，以及結束前）。
    fn save_ui_state(&mut self) {
        let Some(dir) = self.ui_state_dir.clone() else { return };
        let state = self.ui_state();
        if self.saved_ui.as_ref() == Some(&state) {
            return;
        }
        match crate::ui_state::save(&dir, &state) {
            Ok(()) => self.saved_ui = Some(state),
            Err(e) => {
                // 下一秒還會再試；只記一次，免得每秒都寫一則。
                if self.saved_ui.is_some() {
                    crate::log::log_msg(format!("無法保存介面設定（{e}）"), crate::log::MsgType::Warning);
                }
                self.saved_ui = None;
            }
        }
    }

    /// 目前生效的主題：設定為「跟隨系統」時用偵測到的系統明暗；
    /// 偵測不到（`Mode::None`）時預設深色。
    pub fn theme(&self, _window: window::Id) -> Option<Theme> {
        Some(if self.is_dark() { self.dark_theme.clone() } else { self.light_theme.clone() })
    }

    pub fn is_dark(&self) -> bool {
        match self.settings.theme {
            ThemePref::Light => false,
            ThemePref::Dark => true,
            ThemePref::System => self.system_mode != iced::theme::Mode::Light,
        }
    }

    /// 通知區域圖示是否已經出現。
    pub fn tray_available(&self) -> bool {
        self.tray.is_some()
    }

    /// 目前按著的修飾鍵（畫面依此決定按一下是單選還是多選）。
    pub fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    pub fn tokens(&self) -> &'static Tokens {
        Tokens::for_dark(self.is_dark())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subscriptions = vec![
            iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick),
            keyboard::listen().map(Message::Keyboard),
            iced::system::theme_changes().map(Message::SystemTheme),
            window::resize_events().map(|(_, size)| Message::WindowResized(size)),
            window::close_requests().map(Message::WindowCloseRequested),
            window::close_events().map(Message::WindowClosed),
        ];
        if self.tray_enabled {
            subscriptions.push(tray::subscription().map(Message::Tray));
        }
        if crate::instance::listening() {
            subscriptions.push(crate::instance::subscription().map(Message::Instance));
        }
        if self.dialog.is_some() && !self.locked {
            // 輸入框有焦點時會把 Esc 吃掉（只拿來取消焦點），`keyboard::listen` 收不到；
            // 對話框開著的時候另外監聽「所有」Esc，按一次就能關閉對話框。
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                Event::Keyboard(keyboard::Event::KeyPressed { key: Key::Named(Named::Escape), .. }) => {
                    Some(Message::CloseDialog)
                }
                _ => None,
            }));
        }
        if self.resizing.is_some() {
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::PointerMoved(position)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::PointerReleased),
                _ => None,
            }));
        }
        if !self.flash.is_empty() && !self.settings.reduce_motion {
            subscriptions.push(window::frames().map(Message::Frame));
        }
        Subscription::batch(subscriptions)
    }

    pub fn view(&self, _window: window::Id) -> Element<'_, Message> {
        ui::root::view(self)
    }

    // ───────────────────────────── 查詢 ─────────────────────────────

    pub fn torrent(&self, id: &TorrentId) -> Option<&TorrentSnapshot> {
        self.torrents.get(id)
    }

    /// 選取的 torrent，依顯示順序。
    pub fn selected_ids(&self) -> Vec<TorrentId> {
        self.order.iter().filter(|id| self.selection.contains(*id)).cloned().collect()
    }

    /// 詳細面板顯示的 torrent：游標所在列（若有選取），否則第一筆選取的。
    pub fn current(&self) -> Option<&TorrentSnapshot> {
        let id = match &self.cursor {
            Some(cursor) if self.selection.contains(cursor) => Some(cursor.clone()),
            _ => self.order.iter().find(|id| self.selection.contains(*id)).cloned(),
        }?;
        self.torrents.get(&id)
    }

    pub fn visible_columns(&self) -> impl Iterator<Item = &ColumnState> {
        self.columns.iter().filter(|c| c.visible)
    }

    /// 目前要畫的列範圍（只畫看得見的列，上下各多畫幾列）。
    pub fn visible_rows(&self) -> std::ops::Range<usize> {
        visible_range(self.scroll.y, self.window_size.height, self.order.len())
    }

    /// 狀態文字淡入的不透明度（0.0–1.0）；沒有動畫時是 1.0。
    pub fn fade(&self, id: &TorrentId) -> f32 {
        if self.settings.reduce_motion {
            return 1.0;
        }
        match self.flash.get(id) {
            Some(start) => {
                let elapsed = self.now.saturating_duration_since(*start).as_millis() as f32;
                (elapsed / theme::FADE_MS as f32).clamp(0.15, 1.0)
            }
            None => 1.0,
        }
    }

    /// 選取的 torrent 是否有任何一筆符合條件（決定工具列按鈕是否可用）。
    pub fn selection_any(&self, predicate: impl Fn(&TorrentSnapshot) -> bool) -> bool {
        self.selection.iter().filter_map(|id| self.torrents.get(id)).any(predicate)
    }

    /// 選取的 torrent 裡還沒下載完的（同 qBittorrent 右鍵選單的 `oneNotFinished`）。
    pub fn selection_unfinished(&self) -> impl Iterator<Item = &TorrentSnapshot> {
        self.selection.iter().filter_map(|id| self.torrents.get(id)).filter(|t| t.progress < 1.0)
    }

    // ───────────────────────────── 更新 ─────────────────────────────

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.refresh();
                self.push_speed_sample();
                self.save_ui_state();
                crate::file_logger::flush();
                let auto = self.auto_action_tick();
                return Task::batch([self.sync_tray(), self.rss_tick(), auto, self.watch_tick()]);
            }
            Message::WatchScanned(result) => self.watch_scanned(*result),
            Message::TestMailSent(results) => {
                crate::mail::log_results("測試郵件", &results);
                if let Some(Dialog::Settings(SettingsForm { downloads: Some(form), .. })) = &mut self.dialog {
                    form.mail_testing = false;
                }
                self.notice = Some(match results.iter().find_map(|r| r.as_ref().err()) {
                    None => "已寄出測試郵件，請到收件匣確認（也看看垃圾郵件）".into(),
                    Some(e) => format!("測試郵件沒有寄出：{e}"),
                });
            }
            Message::SetAutoAction(action) => self.auto_action = action,
            Message::AutoActionNow => {
                match &self.dialog {
                    // 預覽（--dialog auto-confirm）只關掉對話框。
                    Some(Dialog::AutoActionConfirm { preview: true, .. }) => self.dialog = None,
                    Some(Dialog::AutoActionConfirm { action, .. }) => {
                        let action = *action;
                        return self.accept_auto_action(action);
                    }
                    _ => {}
                }
            }
            Message::AutoActionDontShow(v) => {
                if let Some(Dialog::AutoActionConfirm { dont_show_again, .. }) = &mut self.dialog {
                    *dont_show_again = v;
                }
            }
            Message::Frame(now) => {
                self.now = now;
                let fade = Duration::from_millis(theme::FADE_MS);
                self.flash.retain(|_, start| now.saturating_duration_since(*start) < fade);
            }
            Message::SystemTheme(mode) => self.system_mode = mode,
            Message::Keyboard(event) => return self.on_keyboard(event),
            Message::WindowResized(size) => self.window_size = size,
            Message::PointerMoved(position) => self.on_resize_drag(position.x),
            Message::PointerReleased => self.resizing = None,

            Message::StatusFilterSelected(status) => {
                self.filter.status = status;
                self.focus = FocusArea::Sidebar;
                self.sidebar_menu = None;
                return self.filter_changed();
            }
            Message::CategorySelected(category) => {
                self.filter.category = category;
                self.focus = FocusArea::Sidebar;
                self.sidebar_menu = Some(MenuId::Category);
                return self.filter_changed();
            }
            Message::TagSelected(tag) => {
                self.filter.tag = tag;
                self.focus = FocusArea::Sidebar;
                self.sidebar_menu = Some(MenuId::Tag);
                return self.filter_changed();
            }
            Message::TrackerSelected(host) => {
                self.filter.tracker_host = host;
                self.focus = FocusArea::Sidebar;
                self.sidebar_menu = None;
                return self.filter_changed();
            }
            Message::SearchChanged(text) => {
                self.search = text;
                return self.filter_changed();
            }

            Message::Sort(column) => {
                self.sort = self.sort.toggled(column);
                self.rebuild_order();
            }
            Message::RowPressed(id) => {
                self.focus = FocusArea::Table;
                self.click_row(id);
            }
            Message::PeerPressed(key) => {
                self.focus = FocusArea::Details;
                self.click_peer(key);
            }
            Message::PeerRightPressed(key) => {
                self.focus = FocusArea::Details;
                self.peer_list.right_press(key);
            }
            Message::TrackerPressed(key) => {
                self.focus = FocusArea::Details;
                let keys = self.tracker_keys();
                let (ctrl, shift) = (self.modifiers.command(), self.modifiers.shift());
                self.tracker_list.click(&keys, key, ctrl, shift);
            }
            Message::TrackerRightPressed(key) => {
                self.focus = FocusArea::Details;
                self.tracker_list.right_press(key);
            }
            Message::Trackers(command) => {
                self.menu = None;
                return self.tracker_command(command);
            }
            Message::AddTrackersText(action) => {
                if let Some(Dialog::AddTrackers { text, .. }) = &mut self.dialog {
                    text.0.perform(action);
                }
            }
            Message::AddTrackersListUrl(value) => {
                if let Some(Dialog::AddTrackers { list_url, .. }) = &mut self.dialog {
                    *list_url = value;
                }
            }
            Message::AddTrackersDownload => {
                if let Some(Dialog::AddTrackers { list_url, downloading, .. }) = &mut self.dialog {
                    let url = list_url.trim().to_string();
                    if url.is_empty() {
                        self.notice = Some("請先輸入 tracker 清單的網址".to_string());
                        return Task::none();
                    }
                    *downloading = true;
                    // 同 qBittorrent：用「一般用途」的 proxy 設定下載。
                    return Task::perform(crate::rss::fetch::fetch_for(crate::net::Purpose::General, url), |r| {
                        Message::AddTrackersDownloaded(
                            r.map(|b| String::from_utf8_lossy(&b).into_owned())
                                .map_err(|e| format!("{}（{}）", e.message, e.detail)),
                        )
                    });
                }
            }
            Message::AddTrackersDownloaded(result) => {
                if let Some(Dialog::AddTrackers { text, downloading, .. }) = &mut self.dialog {
                    *downloading = false;
                    match result {
                        Ok(list) => {
                            // 同 qBittorrent：接在目前的內容後面，原樣加入。
                            let mut current = text.text();
                            if !current.is_empty() && !current.ends_with('\n') {
                                current.push('\n');
                            }
                            current.push_str(list.trim());
                            *text = creator::EditorText(iced::widget::text_editor::Content::with_text(&current));
                        }
                        Err(why) => {
                            self.notice = Some(format!("無法下載 tracker 清單，請確認網址正確、網路連線正常：{why}"))
                        }
                    }
                }
            }
            Message::EditTrackerValue(value) => {
                if let Some(Dialog::EditTracker { value: v, .. }) = &mut self.dialog {
                    *v = value;
                }
            }
            Message::Peers(command) => {
                self.menu = None;
                return self.peer_command(command);
            }
            Message::AddPeersText(action) => {
                if let Some(Dialog::AddPeers { text, .. }) = &mut self.dialog {
                    text.0.perform(action);
                }
            }
            Message::RowRightPressed(id) => {
                self.focus = FocusArea::Table;
                // 在未選取的列上按右鍵：改成只選這一列；在已選取的列上按右鍵：保留多選。
                if !self.selection.contains(&id) {
                    self.select_only(id);
                } else {
                    self.cursor = Some(id);
                    self.refresh_details();
                }
            }
            Message::RowDoubleClicked(id) => {
                self.select_only(id);
                return self.perform(Action::ToggleStartStop);
            }
            Message::TableScrolled(viewport) => {
                let offset = viewport.absolute_offset();
                let x_changed = (offset.x - self.scroll.x).abs() > 0.5;
                self.scroll = offset;
                self.table_viewport_height = Some(viewport.bounds().height);
                self.table_viewport = Some(viewport.bounds());
                if x_changed {
                    // 表頭跟著內容水平捲動。
                    return operation::scroll_to(
                        Id::new(TABLE_HEADER_ID),
                        scrollable::AbsoluteOffset { x: Some(offset.x), y: None },
                    );
                }
            }
            Message::ColumnResizeStart(column) => {
                if let Some(state) = self.columns.iter().find(|c| c.column == column) {
                    self.resizing = Some(Resize { column, origin_x: None, origin_width: state.width });
                }
            }
            Message::ToggleColumn(column) => {
                if column.can_hide() {
                    if let Some(state) = self.columns.iter_mut().find(|c| c.column == column) {
                        state.visible = !state.visible;
                    }
                }
            }

            Message::Do(action) => return self.perform(action),
            Message::TabSelected(tab) => {
                self.active_tab = tab;
                self.focus = FocusArea::Details;
                self.refresh_details();
            }
            Message::PaneResized(event) => {
                self.panes.resize(event.split, event.ratio);
                if Some(event.split) == self.details_split {
                    self.details_ratio = event.ratio;
                }
            }
            Message::FilePriority(index, priority) => {
                if let Some(id) = self.detail.id.clone() {
                    self.run(Command::SetFilePriority { id, files: vec![index], priority });
                }
            }

            Message::OpenDialog(dialog) => return self.open_dialog(*dialog),
            Message::OpenGlobalLimit { upload } => {
                let (kind, current) = if upload {
                    (PromptKind::GlobalUploadLimit, self.session.upload_limit)
                } else {
                    (PromptKind::GlobalDownloadLimit, self.session.download_limit)
                };
                return self.open_dialog(Dialog::Prompt { kind, ids: Vec::new(), value: (current / 1024).to_string() });
            }
            Message::CloseDialog => {
                // 製作 torrent 中關閉對話框＝取消製作（不留下做到一半的結果）。
                if let Some(Dialog::Creator(form)) = &self.dialog {
                    if let Some(job) = &form.job {
                        job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                // RSS 下載器關閉時要先存檔（同 qBittorrent：只有「關閉」按鈕，改過的規則已經存好）。
                if matches!(self.dialog, Some(Dialog::RssDownloader(_))) {
                    return self.update_rule_editor(RuleMessage::Close);
                }
                // 取消加入開啟的 .torrent 檔：設定成「取消加入的也刪除」時刪除（qBittorrent `TorrentFileGuard`）。
                if let Some(Dialog::AddFile(form)) = &self.dialog {
                    let delete = self
                        .backend
                        .download_settings()
                        .is_some_and(|d| d.delete_torrent_file == TorrentFileDelete::Always);
                    if let Some(file) =
                        form.opened_file.as_ref().filter(|f| delete && **f == form.source && is_torrent_path(f))
                    {
                        if let Err(e) = std::fs::remove_file(file) {
                            eprintln!("無法刪除取消加入的 .torrent 檔 {file}：{e}");
                        }
                    }
                }
                let was_add = matches!(self.dialog, Some(Dialog::AddLink(_) | Dialog::AddFile(_)));
                // 取消「下載完成後」的動作：放回原本開著的對話框。
                if matches!(self.dialog, Some(Dialog::AutoActionConfirm { .. })) {
                    crate::log::log_msg("已取消下載完成後的動作", crate::log::MsgType::Info);
                    self.dialog = self.stashed_dialog.take().map(|d| *d);
                    return Task::none();
                }
                self.dialog = None;
                if was_add {
                    return self.next_queued_add();
                }
            }
            Message::DialogSource(text) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    if form.source != text {
                        // 來源改了，之前讀到的檔案清單不再適用。
                        form.preview = PreviewState::NotLoaded;
                        form.preview_request += 1;
                    }
                    form.source = text;
                }
            }
            Message::AddLoadFiles => {
                if let Some(dialog @ (Dialog::AddLink(_) | Dialog::AddFile(_))) = &mut self.dialog {
                    let link = matches!(dialog, Dialog::AddLink(_));
                    let (Dialog::AddLink(form) | Dialog::AddFile(form)) = dialog else { unreachable!() };
                    let source = form.source.trim().to_string();
                    if source.is_empty() || form.preview == PreviewState::Loading {
                        return Task::none();
                    }
                    form.preview = PreviewState::Loading;
                    form.preview_request += 1;
                    let request = form.preview_request;
                    let source = if link { AddSource::Url(source) } else { AddSource::File(source) };
                    return Task::perform(self.backend.preview(source), move |result| {
                        Message::AddPreviewLoaded(request, result)
                    });
                }
            }
            Message::AddPreviewLoaded(request, result) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    if form.preview_request == request {
                        form.preview = match result {
                            Ok(preview) => {
                                let selected = preview.files.iter().map(|f| f.index).collect();
                                PreviewState::Ready { preview, selected }
                            }
                            Err(error) => PreviewState::Failed(error.message()),
                        };
                    }
                }
            }
            Message::AddToggleFile(index) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    if let PreviewState::Ready { selected, .. } = &mut form.preview {
                        if !selected.remove(&index) {
                            selected.insert(index);
                        }
                    }
                }
            }
            Message::AddSelectAll(all) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    if let PreviewState::Ready { preview, selected } = &mut form.preview {
                        *selected = if all { preview.files.iter().map(|f| f.index).collect() } else { BTreeSet::new() };
                    }
                }
            }
            Message::DialogSavePath(text) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    form.save_path = text;
                }
            }
            Message::DialogCategory(text) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    form.category = text;
                }
            }
            Message::DialogStart(start) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    form.start = start;
                }
            }
            Message::DialogContentLayout(layout) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    form.content_layout = layout;
                }
            }
            Message::DialogStopCondition(condition) => {
                if let Some(Dialog::AddLink(form) | Dialog::AddFile(form)) = &mut self.dialog {
                    form.stop_condition = condition;
                }
            }
            Message::DialogDeleteFiles(delete) => {
                if let Some(Dialog::ConfirmRemove { delete_files, .. }) = &mut self.dialog {
                    *delete_files = delete;
                }
            }
            Message::DialogValue(text) => {
                if let Some(Dialog::Prompt { value, .. }) = &mut self.dialog {
                    *value = text;
                }
            }
            Message::SettingsQueueEnabled(enabled) => {
                if let Some(Dialog::Settings(SettingsForm { queue: Some(form), .. })) = &mut self.dialog {
                    form.enabled = enabled;
                }
            }
            Message::SettingsQueueLimit(which, text) => {
                if let Some(Dialog::Settings(SettingsForm { queue: Some(form), .. })) = &mut self.dialog {
                    let slot = match which {
                        QueueLimit::Downloads => &mut form.max_downloads,
                        QueueLimit::Uploads => &mut form.max_uploads,
                        QueueLimit::Active => &mut form.max_active,
                    };
                    *slot = text;
                }
            }
            Message::SettingsPeerProtocol(protocol) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    form.peer_protocol = Some(protocol);
                }
            }
            Message::SettingsEncryption(mode) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    form.encryption = Some(mode);
                }
            }
            Message::SettingsResolveCountries(enabled) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    form.resolve_countries = enabled;
                }
            }
            Message::SettingsAdvanced(change) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    let a = &mut form.advanced;
                    match change {
                        AdvancedChange::InstanceName(name) => {
                            a.instance_name = name.chars().take(MAX_INSTANCE_NAME).collect()
                        }
                        AdvancedChange::ConfirmRecheck(v) => a.confirm_recheck = v,
                        AdvancedChange::ConfirmRemoveAllTags(v) => a.confirm_remove_all_tags = v,
                    }
                }
            }
            Message::SettingsUploadSlots(per_torrent, text) => {
                if let Some(Dialog::Settings(SettingsForm { upload_slots: Some(slots), .. })) = &mut self.dialog {
                    if per_torrent {
                        slots.1 = text;
                    } else {
                        slots.0 = text;
                    }
                }
            }
            Message::SettingsConnectionLimits(per_torrent, text) => {
                if let Some(Dialog::Settings(SettingsForm { connection_limits: Some(limits), .. })) = &mut self.dialog {
                    if per_torrent {
                        limits.1 = text;
                    } else {
                        limits.0 = text;
                    }
                }
            }
            Message::SettingsIpFilter(change) => {
                if let Some(Dialog::Settings(SettingsForm { ip_filter: Some(form), .. })) = &mut self.dialog {
                    match change {
                        IpFilterChange::Enabled(v) => form.enabled = v,
                        IpFilterChange::Path(v) => form.path = v,
                        IpFilterChange::Banned(action) => form.banned.0.perform(action),
                    }
                }
            }
            Message::SettingsAutoTrackers(change) => {
                if let Some(Dialog::Settings(SettingsForm { auto_trackers: Some(form), .. })) = &mut self.dialog {
                    match change {
                        AutoTrackersChange::Enabled(v) => form.enabled = v,
                        AutoTrackersChange::List(action) => form.list.0.perform(action),
                        AutoTrackersChange::FromUrl(v) => form.from_url_enabled = v,
                        AutoTrackersChange::Url(text) => form.url = text,
                    }
                }
            }
            Message::SettingsPage(page) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    form.page = page;
                }
            }
            Message::SettingsFileLog(change) => {
                if let Some(Dialog::Settings(SettingsForm { file_log: form, .. })) = &mut self.dialog {
                    match change {
                        FileLogChange::Enabled(v) => form.enabled = v,
                        FileLogChange::Path(v) => form.path = v,
                        FileLogChange::Backup(v) => form.backup = v,
                        FileLogChange::MaxSize(v) => form.max_size = v,
                        FileLogChange::DeleteOld(v) => form.delete_old = v,
                        FileLogChange::Age(v) => form.age = v,
                        FileLogChange::AgeType(v) => form.age_type = v,
                    }
                }
            }
            Message::Log(message) => return self.update_log(message),
            Message::TorrentOptions(change) => self.change_torrent_options(change),
            Message::SettingsDownloads(change) => {
                if let Some(Dialog::Settings(SettingsForm { downloads: Some(form), .. })) = &mut self.dialog {
                    match change {
                        DownloadsChange::SavePath(v) => form.save_path = v,
                        DownloadsChange::UseDownloadPath(v) => form.use_download_path = v,
                        DownloadsChange::DownloadPath(v) => form.download_path = v,
                        DownloadsChange::AddStopped(v) => form.add_stopped = v,
                        DownloadsChange::Preallocate(v) => form.preallocate = v,
                        DownloadsChange::AppendExtension(v) => form.append_extension = v,
                        DownloadsChange::UnwantedFolder(v) => form.unwanted_folder = v,
                        DownloadsChange::MergeTrackers(v) => form.merge_trackers = v,
                        DownloadsChange::ConfirmMergeTrackers(v) => form.confirm_merge_trackers = v,
                        DownloadsChange::RecheckOnCompletion(v) => form.recheck_on_completion = v,
                        DownloadsChange::SizeLimit(v) => form.size_limit = v,
                        DownloadsChange::ContentLayout(v) => form.content_layout = v,
                        DownloadsChange::StopCondition(v) => form.stop_condition = v,
                        DownloadsChange::ShowAddDialog(v) => form.show_add_dialog = v,
                        DownloadsChange::DeleteTorrentFile(v) => {
                            form.delete_torrent_file =
                                if v { TorrentFileDelete::IfAdded } else { TorrentFileDelete::Never }
                        }
                        DownloadsChange::DeleteCancelled(v) => {
                            if form.delete_torrent_file != TorrentFileDelete::Never {
                                form.delete_torrent_file =
                                    if v { TorrentFileDelete::Always } else { TorrentFileDelete::IfAdded };
                            }
                        }
                        DownloadsChange::ExcludedEnabled(v) => form.excluded_enabled = v,
                        DownloadsChange::ExcludedNames(action) => form.excluded_names.0.perform(action),
                        DownloadsChange::ExcludeNoExtension(v) => form.exclude_no_extension = v,
                        DownloadsChange::RunOnAddedEnabled(v) => form.run_on_added_enabled = v,
                        DownloadsChange::RunOnAdded(v) => form.run_on_added = v,
                        DownloadsChange::RunOnFinishedEnabled(v) => form.run_on_finished_enabled = v,
                        DownloadsChange::RunOnFinished(v) => form.run_on_finished = v,
                        DownloadsChange::MailEnabled(v) => form.mail.enabled = v,
                        DownloadsChange::MailSender(v) => form.mail.sender = v,
                        DownloadsChange::MailRecipients(v) => form.mail.recipients = v,
                        DownloadsChange::MailServer(v) => form.mail.server = v,
                        DownloadsChange::MailEncryption(v) => form.mail.encryption = v,
                        DownloadsChange::MailAuth(v) => form.mail.auth = v,
                        DownloadsChange::MailUsername(v) => form.mail.username = v,
                        DownloadsChange::MailPassword(v) => form.mail.password = v,
                        DownloadsChange::MailShowPassword(v) => form.mail_show_password = v,
                        DownloadsChange::MailTest => {
                            let settings = form.mail_settings();
                            if let Err(e) = settings.check() {
                                self.notice = Some(e);
                                return Task::none();
                            }
                            form.mail_testing = true;
                            self.notice = Some("正在寄出測試郵件…".into());
                            return Task::perform(
                                async move {
                                    let (subject, body) = crate::mail::test_mail();
                                    crate::mail::send(&settings, &subject, &body).await
                                },
                                Message::TestMailSent,
                            );
                        }
                        DownloadsChange::WatchAdd => form.watched_folders.push(crate::watch::WatchedFolder::new("")),
                        DownloadsChange::WatchRemove(i) => {
                            if i < form.watched_folders.len() {
                                form.watched_folders.remove(i);
                            }
                        }
                        DownloadsChange::WatchPath(i, v) => {
                            if let Some(f) = form.watched_folders.get_mut(i) {
                                f.path = v;
                            }
                        }
                        DownloadsChange::WatchRecursive(i, v) => {
                            if let Some(f) = form.watched_folders.get_mut(i) {
                                f.recursive = v;
                            }
                        }
                        DownloadsChange::WatchSavePath(i, v) => {
                            if let Some(f) = form.watched_folders.get_mut(i) {
                                f.save_path = v;
                            }
                        }
                        DownloadsChange::WatchCategory(i, v) => {
                            if let Some(f) = form.watched_folders.get_mut(i) {
                                f.category = v;
                            }
                        }
                    }
                }
            }
            Message::SettingsSpeed(change) => {
                if let Some(Dialog::Settings(SettingsForm { speed: Some(form), .. })) = &mut self.dialog {
                    match change {
                        SpeedChange::Download(v) => form.download = v,
                        SpeedChange::Upload(v) => form.upload = v,
                        SpeedChange::AltDownload(v) => form.alt_download = v,
                        SpeedChange::AltUpload(v) => form.alt_upload = v,
                        SpeedChange::Scheduler(v) => form.scheduler = v,
                        SpeedChange::Start(v) => form.start = v,
                        SpeedChange::End(v) => form.end = v,
                        SpeedChange::Days(v) => form.days = v,
                        SpeedChange::LimitUtp(v) => form.limit_utp = v,
                        SpeedChange::LimitLan(v) => form.limit_lan = v,
                    }
                }
            }
            Message::SettingsConnection(change) => {
                if let Some(Dialog::Settings(SettingsForm { connection: Some(form), .. })) = &mut self.dialog {
                    match change {
                        ConnectionChange::Port(text) => form.port = text,
                        ConnectionChange::RandomPort => form.port = random_listen_port().to_string(),
                        ConnectionChange::PortForwarding(v) => form.port_forwarding = v,
                        ConnectionChange::Dht(v) => form.dht = v,
                        ConnectionChange::Pex(v) => form.pex = v,
                        ConnectionChange::Lsd(v) => form.lsd = v,
                        ConnectionChange::MaxChecking(text) => form.max_checking = text,
                        ConnectionChange::Anonymous(v) => form.anonymous = v,
                        ConnectionChange::Proxy(change) => {
                            let p = &mut form.proxy;
                            match change {
                                ProxyChange::Kind(v) => p.kind = v,
                                ProxyChange::Host(v) => p.host = v,
                                ProxyChange::Port(v) => p.port = v,
                                ProxyChange::Auth(v) => p.auth = v,
                                ProxyChange::Username(v) => p.username = v,
                                ProxyChange::Password(v) => p.password = v,
                                ProxyChange::HostnameLookup(v) => p.hostname_lookup = v,
                                ProxyChange::BitTorrent(v) => p.bittorrent = v,
                                ProxyChange::Peers(v) => p.peers = v,
                                ProxyChange::Rss(v) => p.rss = v,
                                ProxyChange::General(v) => p.general = v,
                            }
                        }
                    }
                }
            }
            Message::Category(command) => return self.category_command(command),
            Message::Tag(command) => return self.tag_command(command),
            Message::CategoryName(text) => {
                if let Some(Dialog::Category { name, editing: false, .. }) = &mut self.dialog {
                    *name = text;
                }
            }
            Message::ShareLimitChoice(kind, choice) => {
                if let Some(form) = self.share_limits_form() {
                    form.field_mut(kind).choice = choice;
                }
            }
            Message::ShareLimitValue(kind, text) => {
                if let Some(form) = self.share_limits_form() {
                    // 輸入數值就是要設定這一項（只用鍵盤也能操作，見 ui::dialogs::share_line）。
                    let field = form.field_mut(kind);
                    field.value = text;
                    field.choice = LimitChoice::Set;
                }
            }
            Message::ShareLimitMode(mode) => {
                if let Some(form) = self.share_limits_form() {
                    form.mode = mode;
                }
            }
            Message::ShareLimitAction(action) => {
                if let Some(form) = self.share_limits_form() {
                    form.action = action;
                }
            }
            Message::GeoIpUpdated(result, user) => self.geoip_updated(result, user),
            Message::DialogSubmit => {
                let was_add = matches!(self.dialog, Some(Dialog::AddLink(_) | Dialog::AddFile(_)));
                self.submit_dialog();
                let next = if was_add && self.dialog.is_none() { self.next_queued_add() } else { Task::none() };
                return Task::batch([self.after_submit(), next]);
            }

            Message::SetTheme(pref) => self.settings.theme = pref,
            Message::SetUnits(units) => self.settings.units = units,
            Message::SetReduceMotion(reduce) => {
                self.settings.reduce_motion = reduce;
                if reduce {
                    self.flash.clear();
                }
            }
            Message::ToggleToolbar => self.settings.show_toolbar = !self.settings.show_toolbar,
            Message::ToggleSidebar => self.settings.show_sidebar = !self.settings.show_sidebar,
            Message::ToggleDetails => self.settings.show_details = !self.settings.show_details,
            Message::ToggleStatusBar => self.settings.show_status_bar = !self.settings.show_status_bar,
            Message::ToggleSpeedInTitle => self.settings.speed_in_title = !self.settings.speed_in_title,
            Message::Lock => {
                if self.lock_password.is_none() {
                    // 同 qBittorrent：還沒有密碼就先設定，設好再鎖。
                    return self.open_dialog(Dialog::LockPassword {
                        password: String::new(),
                        then_lock: true,
                        show: false,
                    });
                }
                return self.lock();
            }
            Message::OpenLockPassword => {
                return self.open_dialog(Dialog::LockPassword {
                    password: String::new(),
                    then_lock: false,
                    show: false,
                });
            }
            Message::LockPasswordInput(text) => {
                if let Some(Dialog::LockPassword { password, .. }) = &mut self.dialog {
                    *password = text;
                }
            }
            Message::ShowLockPassword(on) => match &mut self.dialog {
                Some(Dialog::LockPassword { show, .. }) if !self.locked => *show = on,
                _ => self.unlock_show = on,
            },
            Message::MergeTrackersAnswer(merge) => {
                if let Some(Dialog::MergeTrackers(duplicate)) = &self.dialog {
                    let duplicate = duplicate.clone();
                    self.dialog = None;
                    self.answer_merge_trackers(duplicate, merge);
                }
            }
            Message::OpenClearLockPassword => {
                if self.lock_password.is_some() {
                    self.dialog = Some(Dialog::ClearLockPassword);
                }
            }
            Message::ClearLockPassword => {
                if matches!(self.dialog, Some(Dialog::ClearLockPassword)) {
                    self.dialog = None;
                    self.lock_password = None;
                    self.save_ui_state();
                    crate::log::log_msg("已清除介面鎖定密碼", crate::log::MsgType::Info);
                }
            }
            Message::UnlockInput(text) => {
                if self.locked {
                    self.unlock_input = text;
                }
            }
            Message::Unlock => return self.unlock(),
            Message::ToggleAltSpeed => {
                let enabled = !self.session.alt_speed_enabled;
                self.run(Command::SetAltSpeed(enabled));
            }

            Message::MenuOpen(root) => self.menu = Some(MenuState::new(root)),
            Message::MenuHover(root) => {
                if let Some(state) = &mut self.menu {
                    if state.root != root {
                        *state = MenuState::new(root);
                    }
                }
            }
            Message::MenuClose => self.menu = None,
            Message::MenuHighlight(index) => {
                if let Some(state) = &mut self.menu {
                    state.highlight = Some(index);
                    if state.sub.map(|s| s.0) != Some(index) {
                        state.sub = None;
                    }
                }
            }
            Message::MenuSubOpen(index) => {
                if let Some(state) = &mut self.menu {
                    state.highlight = Some(index);
                    if state.sub.map(|s| s.0) != Some(index) {
                        state.sub = Some((index, None));
                    }
                }
            }
            Message::MenuSubHighlight(index) => {
                if let Some(state) = &mut self.menu {
                    if let Some((parent, _)) = state.sub {
                        state.sub = Some((parent, Some(index)));
                    }
                }
            }
            Message::MenuPick(message) => {
                self.menu = None;
                return self.update(*message);
            }
            Message::Rss(message) => return self.update_rss(message),
            Message::RuleEditor(message) => return self.update_rule_editor(message),
            Message::Search(message) => return self.update_search(message),
            Message::WebSeed(message) => return self.update_web_seed(message),
            Message::Creator(message) => return self.update_creator(message),
            Message::RssFeedOptionsUrl(text) => {
                if let Some(Dialog::RssFeedOptions { url, .. }) = &mut self.dialog {
                    *url = text;
                }
            }
            Message::RssFeedOptionsInterval(text) => {
                if let Some(Dialog::RssFeedOptions { interval, .. }) = &mut self.dialog {
                    *interval = text;
                }
            }
            Message::SetPage(page) => {
                // 分頁關閉時不能切過去（同 qBittorrent：分頁不存在）。
                let available = match page {
                    Page::Transfers => true,
                    Page::Search => self.search_widget,
                    Page::Rss => self.rss.settings.show_widget,
                    Page::Log => self.log_page.enabled,
                };
                if available {
                    self.page = page;
                }
            }

            Message::DismissNotice => self.notice = None,
            Message::Exit => return self.exit(),
            Message::ExitNow => {
                crate::file_logger::flush();
                return iced::exit();
            }
            Message::RunAutoAction(action) => return self.run_auto_action(action),
            Message::WindowCloseRequested(id) => {
                if self.tray.is_some() && self.settings.close_to_tray {
                    return self.hide_window();
                }
                // 沒有通知區域可縮：同 qBittorrent，關閉視窗就結束。
                let _ = id;
                return self.exit();
            }
            Message::WindowClosed(id) => {
                if self.window == Some(id) {
                    self.window = None;
                }
                if self.window.is_none() && self.tray.is_none() {
                    return self.exit();
                }
                return self.sync_tray();
            }
            Message::SetCloseToTray(enabled) => self.settings.close_to_tray = enabled,
            Message::Tray(TrayMessage::Ready(handle)) => {
                self.tray = Some(handle);
                // 圖示剛出現：一定要送一次目前的狀態。
                self.tray_state = None;
                return self.sync_tray();
            }
            Message::Tray(TrayMessage::Unavailable(reason)) => {
                eprintln!("qbt-rs：通知區域圖示無法使用（{reason}），關閉視窗會直接結束程式");
                self.tray = None;
                if self.window.is_none() {
                    return self.exit();
                }
            }
            Message::Tray(TrayMessage::Event(event)) => return self.on_tray(event),
            // 另一份 qbt-rs（例如從檔案管理員開啟 .torrent）送來的：叫出視窗並加入
            // （同 qBittorrent `Application::processMessage`、`processParams`）。
            Message::Instance(sources) => {
                self.add_from_command_line(&sources);
                self.refresh();
                let show = self.open_window();
                let next = self.next_queued_add();
                return Task::batch([show, next]);
            }
            Message::TakeScreenshot => {
                return window::latest().and_then(window::screenshot).map(Message::ScreenshotTaken);
            }
            Message::ScreenshotTaken(shot) => {
                if let Some(path) = self.screenshot.take() {
                    match save_png(&path, &shot) {
                        Ok(()) => println!("已儲存截圖：{}", path.display()),
                        Err(error) => eprintln!("無法儲存截圖 {}：{error}", path.display()),
                    }
                    return self.exit();
                }
            }
            Message::Noop => {}
        }
        Task::none()
    }

    /// 向後端取得變動並更新本地狀態（只處理有變動的 torrent）。
    fn refresh(&mut self) {
        let first = self.revision == 0;
        let delta = self.backend.poll(self.revision);
        let changed = !delta.changed.is_empty() || !delta.removed.is_empty();

        let mut just_finished = false;
        for torrent in delta.changed {
            // 有 torrent 剛下載完成（同 qBittorrent handleTorrentFinished 之後檢查全部完成）。
            if self.torrents.get(&torrent.id).is_some_and(crate::power::is_unfinished) && torrent.state.is_completed() {
                just_finished = true;
            }
            let group = StatusGroup::of(torrent.state);
            let previous = self.torrents.get(&torrent.id).map(|t| StatusGroup::of(t.state));
            // 只在狀態群組改變（例如下載完成轉為做種）或新加入時做淡入。
            if !first && previous != Some(group) && !self.settings.reduce_motion {
                self.flash.insert(torrent.id.clone(), Instant::now());
                self.now = Instant::now();
            }
            self.torrents.insert(torrent.id.clone(), torrent);
        }
        if just_finished && !self.torrents.values().any(crate::power::is_unfinished) {
            self.all_finished = true;
        }
        for id in delta.removed {
            self.torrents.remove(&id);
            self.selection.remove(&id);
            self.flash.remove(&id);
            if self.cursor.as_ref() == Some(&id) {
                self.cursor = None;
            }
            if self.anchor.as_ref() == Some(&id) {
                self.anchor = None;
            }
        }
        self.revision = delta.revision;
        self.session = delta.session;
        if let Some(error) = delta.errors.last() {
            self.report(error);
        }
        self.queued_duplicates.extend(delta.duplicates);
        if self.dialog.is_none() && !self.locked {
            if let Some(duplicate) = self.queued_duplicates.pop_front() {
                self.dialog = Some(Dialog::MergeTrackers(duplicate));
            }
        }

        if first || delta.labels_changed {
            self.categories = self.backend.categories();
            self.tags = self.backend.tags();
        }
        if first || changed || delta.labels_changed {
            self.recount();
            self.rebuild_order();
        }
        if let Some(index) = self.startup_select {
            if let Some(id) = self.order.get(index).cloned() {
                self.startup_select = None;
                self.select_only(id);
            }
        }
        self.refresh_details();
        if self.log_page.enabled {
            self.log_page.sync();
        }
    }

    /// 執行紀錄分頁的按鍵：↑↓／Home／End／PageUp／PageDown 選取（Shift 延伸）、←→ 換分頁、Ctrl+C 複製、
    /// Menu 鍵或 Shift+F10 開右鍵選單。
    fn log_key(&mut self, key: &Key, ctrl: bool, shift: bool) -> Option<Task<Message>> {
        match key.as_ref() {
            Key::Named(
                named
                @ (Named::ArrowUp | Named::ArrowDown | Named::Home | Named::End | Named::PageUp | Named::PageDown),
            ) => {
                self.log_page.navigate(named, shift);
                Some(Task::none())
            }
            Key::Named(Named::ArrowLeft) => Some(self.update(Message::Log(LogMessage::SelectTab(LogTab::General)))),
            Key::Named(Named::ArrowRight) => Some(self.update(Message::Log(LogMessage::SelectTab(LogTab::Blocked)))),
            Key::Named(Named::ContextMenu) => {
                self.open_menu_with_keyboard(MenuId::Log);
                Some(Task::none())
            }
            Key::Named(Named::F10) if shift => {
                self.open_menu_with_keyboard(MenuId::Log);
                Some(Task::none())
            }
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("c") => {
                Some(self.update(Message::Log(LogMessage::Copy)))
            }
            _ => None,
        }
    }

    fn push_speed_sample(&mut self) {
        if self.speed_history.len() >= size::SPEED_HISTORY_SECS {
            self.speed_history.pop_front();
        }
        self.speed_history.push_back((self.session.download_rate, self.session.upload_rate));
    }

    /// 重新計算側欄各項目的數量。
    fn recount(&mut self) {
        let mut counts = Counts { total: self.torrents.len(), ..Counts::default() };

        let mut categories: BTreeSet<String> = self.categories.iter().cloned().collect();
        let mut tags: BTreeSet<String> = self.tags.iter().cloned().collect();
        let mut trackers: HashMap<String, usize> = HashMap::new();

        for torrent in self.torrents.values() {
            for (index, status) in StatusFilter::ALL.iter().enumerate() {
                if status.matches(torrent) {
                    counts.status[index] += 1;
                }
            }
            if torrent.category.is_empty() {
                counts.uncategorized += 1;
            } else {
                categories.insert(torrent.category.clone());
            }
            if torrent.tags.is_empty() {
                counts.untagged += 1;
            }
            tags.extend(torrent.tags.iter().cloned());
            if torrent.trackers.is_empty() {
                counts.trackerless += 1;
            }
            let hosts: BTreeSet<String> =
                torrent.trackers.iter().map(|t| crate::model::tracker_host_of(&t.url)).collect();
            for host in hosts {
                *trackers.entry(host).or_default() += 1;
            }
        }

        // 分類的數量包含子分類（同 `belongsToCategory`）。
        counts.categories = categories
            .into_iter()
            .map(|category| {
                let n = self.torrents.values().filter(|t| t.belongs_to_category(&category)).count();
                (category, n)
            })
            .collect();
        counts.tags = tags
            .into_iter()
            .map(|tag| {
                let n = self.torrents.values().filter(|t| t.tags.contains(&tag)).count();
                (tag, n)
            })
            .collect();
        let mut trackers: Vec<(String, usize)> = trackers.into_iter().collect();
        trackers.sort_by(|a, b| crate::model::natural_cmp(&a.0, &b.0));
        counts.trackers = trackers;

        self.counts = counts;
    }

    /// 套用篩選與排序，重建顯示順序。
    fn rebuild_order(&mut self) {
        let needle = self.search.trim().to_lowercase();
        let mut rows: Vec<&TorrentSnapshot> = self
            .torrents
            .values()
            .filter(|t| self.filter.matches(t))
            .filter(|t| needle.is_empty() || t.name.to_lowercase().contains(&needle))
            .collect();
        self.sort.sort(&mut rows);
        self.order = rows.into_iter().map(|t| t.id.clone()).collect();
    }

    fn filter_changed(&mut self) -> Task<Message> {
        self.rebuild_order();
        // 篩掉的列不再是選取。
        let visible: HashSet<&TorrentId> = self.order.iter().collect();
        self.selection.retain(|id| visible.contains(id));
        if self.cursor.as_ref().is_some_and(|id| !visible.contains(id)) {
            self.cursor = None;
        }
        self.refresh_details();
        self.scroll.y = 0.0;
        operation::scroll_to(Id::new(TABLE_BODY_ID), scrollable::AbsoluteOffset { x: None, y: Some(0.0) })
    }

    fn refresh_details(&mut self) {
        let id = self.current().map(|t| t.id.clone());
        // 換了 torrent 或分頁：清掉使用者與 tracker 的選取；同一個 torrent 只留還在清單裡的。
        if id != self.detail.id || self.active_tab != DetailTab::Peers {
            self.peer_list.clear();
        }
        if id != self.detail.id || self.active_tab != DetailTab::Trackers {
            self.tracker_list.clear();
        } else {
            let keys: BTreeSet<String> = self.tracker_keys().into_iter().collect();
            self.tracker_list.retain(&keys);
        }
        let mut detail = DetailData { id: id.clone(), ..DetailData::default() };
        if let Some(id) = id {
            // 只取目前分頁需要的資料。
            match self.active_tab {
                DetailTab::General => detail.details = self.backend.details(&id),
                DetailTab::Peers => {
                    detail.peers = self.backend.peers(&id);
                    self.resolve_peer_countries(&mut detail.peers);
                }
                DetailTab::Content => detail.files = self.backend.files(&id),
                DetailTab::HttpSources => detail.web_seeds = self.backend.web_seeds(&id),
                DetailTab::Trackers | DetailTab::Speed => {}
            }
        }
        if !self.peer_list.selected.is_empty() {
            let keys: BTreeSet<String> = detail.peers.iter().map(PeerInfo::address).collect();
            self.peer_list.selected.retain(|k| keys.contains(k));
        }
        self.detail = detail;
    }

    // ───────────────────────────── 使用者分頁 ─────────────────────────────

    /// 滑鼠點一個 peer：單擊只選它；Ctrl 切換；Shift 從起點選到它（同 qBittorrent 的 ExtendedSelection）。
    fn click_peer(&mut self, key: String) {
        let keys: Vec<String> = self.detail.peers.iter().map(PeerInfo::address).collect();
        let (ctrl, shift) = (self.modifiers.command(), self.modifiers.shift());
        self.peer_list.click(&keys, key, ctrl, shift);
    }

    /// 鍵盤（使用者分頁有焦點）：↑↓ 移動選取，Shift 延伸；Home／End 到頭尾。
    fn navigate_peers(&mut self, key: Named, extend: bool) {
        let keys: Vec<String> = self.detail.peers.iter().map(PeerInfo::address).collect();
        self.peer_list.navigate(&keys, key, extend);
    }

    /// 「Tracker」分頁的列（網址，照畫面順序）。
    pub fn tracker_keys(&self) -> Vec<String> {
        self.current().map(|t| t.trackers.iter().map(|e| e.url.clone()).collect()).unwrap_or_default()
    }

    /// 詳細面板有焦點、顯示的是 Tracker 分頁。
    fn trackers_focused(&self) -> bool {
        self.focus == FocusArea::Details && self.active_tab == DetailTab::Trackers && self.current().is_some()
    }

    /// 「Tracker」分頁的右鍵選單與快捷鍵（qBittorrent `TrackerListWidget`）。
    fn tracker_command(&mut self, command: TrackerCommand) -> Task<Message> {
        let Some(id) = self.current().map(|t| t.id.clone()) else { return Task::none() };
        let selected = self.tracker_list.in_order(&self.tracker_keys());
        match command {
            TrackerCommand::Add => {
                return self.open_dialog(Dialog::AddTrackers {
                    id,
                    text: creator::EditorText::default(),
                    list_url: String::new(),
                    downloading: false,
                });
            }
            TrackerCommand::Edit => {
                // 同 qBittorrent：多選時編輯最後一個（鍵盤所在的那一個）。
                let old = self
                    .tracker_list
                    .anchor
                    .clone()
                    .filter(|a| selected.contains(a))
                    .or_else(|| selected.last().cloned());
                if let Some(old) = old {
                    return self.open_dialog(Dialog::EditTracker { id, value: old.clone(), old });
                }
            }
            TrackerCommand::Remove => {
                if !selected.is_empty() {
                    self.run(Command::RemoveTrackers { id, urls: selected });
                    self.tracker_list.clear();
                }
            }
            TrackerCommand::Copy => {
                if !selected.is_empty() {
                    return iced::clipboard::write(selected.join("\n"));
                }
            }
            TrackerCommand::ReannounceSelected => {
                if !selected.is_empty() {
                    self.run(Command::ReannounceTrackers { id, urls: selected });
                }
            }
            TrackerCommand::ReannounceAll => self.run(Command::Reannounce(vec![id])),
        }
        Task::none()
    }

    /// 詳細面板有焦點、顯示的是使用者分頁。
    fn peers_focused(&self) -> bool {
        self.focus == FocusArea::Details && self.active_tab == DetailTab::Peers && self.current().is_some()
    }

    /// 可以新增使用者嗎？不行時回傳原因（同 qBittorrent 停用選單項目的條件，另外加上已停止）。
    pub fn add_peers_blocked(&self) -> Option<&'static str> {
        let t = self.current()?;
        if t.is_private {
            Some("私人 torrent 不能自己新增使用者")
        } else if t.state.is_checking() {
            Some("檢查中的 torrent 不能新增使用者")
        } else if t.state.is_queued() {
            Some("佇列中的 torrent 不能新增使用者")
        } else if t.stopped {
            Some("已停止的 torrent 不能新增使用者，請先開始")
        } else {
            None
        }
    }

    fn peer_command(&mut self, command: PeerCommand) -> Task<Message> {
        match command {
            PeerCommand::Add => {
                let Some(id) = self.current().map(|t| t.id.clone()) else { return Task::none() };
                if let Some(why) = self.add_peers_blocked() {
                    self.notice = Some(why.to_string());
                    return Task::none();
                }
                self.open_dialog(Dialog::AddPeers { id, text: creator::EditorText::default() })
            }
            PeerCommand::Copy => {
                if self.peer_list.selected.is_empty() {
                    return Task::none();
                }
                // 同 qBittorrent：一行一個，IPv6 加中括號；照列表順序。
                let text = self
                    .detail
                    .peers
                    .iter()
                    .map(PeerInfo::address)
                    .filter(|k| self.peer_list.selected.contains(k))
                    .collect::<Vec<_>>()
                    .join("\n");
                iced::clipboard::write(text)
            }
            PeerCommand::Ban => {
                let mut ips: Vec<String> = self
                    .detail
                    .peers
                    .iter()
                    .filter(|p| self.peer_list.selected.contains(&p.address()))
                    .map(|p| p.ip.clone())
                    .collect();
                ips.dedup();
                if !ips.is_empty() {
                    self.dialog = Some(Dialog::ConfirmBanPeers { ips });
                }
                Task::none()
            }
        }
    }

    // ───────────────────────────── 選取 ─────────────────────────────

    fn select_only(&mut self, id: TorrentId) {
        self.selection.clear();
        self.selection.insert(id.clone());
        self.anchor = Some(id.clone());
        self.cursor = Some(id);
        self.refresh_details();
    }

    fn index_of(&self, id: &TorrentId) -> Option<usize> {
        self.order.iter().position(|x| x == id)
    }

    fn select_range(&mut self, from: usize, to: usize) {
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        self.selection = self.order[low..=high.min(self.order.len().saturating_sub(1))].iter().cloned().collect();
    }

    /// 滑鼠點一列：單擊只選該列；Ctrl 切換；Shift 從起點選到該列。
    fn click_row(&mut self, id: TorrentId) {
        if self.modifiers.shift() {
            let anchor = self.anchor.clone().and_then(|a| self.index_of(&a));
            if let (Some(from), Some(to)) = (anchor, self.index_of(&id)) {
                self.select_range(from, to);
                self.cursor = Some(id);
                self.refresh_details();
                return;
            }
        }
        if self.modifiers.command() {
            if !self.selection.remove(&id) {
                self.selection.insert(id.clone());
            }
            self.anchor = Some(id.clone());
            self.cursor = Some(id);
            self.refresh_details();
            return;
        }
        self.select_only(id);
    }

    /// 鍵盤移動游標。`extend`（Shift）時延伸選取範圍。
    fn move_cursor(&mut self, target: usize, extend: bool) -> Task<Message> {
        let Some(id) = self.order.get(target).cloned() else {
            return Task::none();
        };
        let anchor = self.anchor.clone().and_then(|a| self.index_of(&a));
        match (extend, anchor) {
            (true, Some(from)) => {
                self.select_range(from, target);
                self.cursor = Some(id);
                self.refresh_details();
            }
            _ => self.select_only(id),
        }
        self.scroll_into_view(target)
    }

    fn scroll_into_view(&self, index: usize) -> Task<Message> {
        let view_height = self.table_viewport_height.unwrap_or(240.0);
        match scroll_target(index, self.scroll.y, view_height) {
            Some(y) => operation::scroll_to(Id::new(TABLE_BODY_ID), scrollable::AbsoluteOffset { x: None, y: Some(y) }),
            None => Task::none(),
        }
    }

    fn page_rows(&self) -> usize {
        ((self.table_viewport_height.unwrap_or(240.0) / size::ROW_HEIGHT) as usize).saturating_sub(1).max(1)
    }

    // ───────────────────────────── 欄寬 ─────────────────────────────

    fn on_resize_drag(&mut self, x: f32) {
        let Some(resize) = &mut self.resizing else {
            return;
        };
        let origin = *resize.origin_x.get_or_insert(x);
        let width = (resize.origin_width + (x - origin)).max(size::COLUMN_MIN_WIDTH);
        let column = resize.column;
        if let Some(state) = self.columns.iter_mut().find(|c| c.column == column) {
            state.width = width;
        }
    }

    // ───────────────────────────── 鍵盤 ─────────────────────────────

    fn on_keyboard(&mut self, event: keyboard::Event) -> Task<Message> {
        match event {
            keyboard::Event::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                Task::none()
            }
            keyboard::Event::KeyPressed { key, modifiers, .. } => {
                self.modifiers = modifiers;
                self.on_key(key, modifiers)
            }
            keyboard::Event::KeyReleased { modifiers, .. } => {
                self.modifiers = modifiers;
                Task::none()
            }
        }
    }

    fn on_key(&mut self, key: Key, modifiers: Modifiers) -> Task<Message> {
        // 鎖住時只有鎖定畫面的輸入框（Enter 由輸入框自己送出），快捷鍵都不作用。
        if self.locked {
            return Task::none();
        }
        let ctrl = modifiers.command();
        let shift = modifiers.shift();
        let alt = modifiers.alt();

        if let Some(task) = self.rule_editor_key(&key, ctrl) {
            return task;
        }
        if matches!(self.dialog, Some(Dialog::SearchPlugins(_))) {
            if let Some(task) = self.plugin_dialog_key(&key) {
                return task;
            }
        }
        // 對話框開啟時只處理 Esc、Enter 與 Tab。iced 的輸入框不會自己處理 Tab，
        // 所以由這裡把焦點移到下一個／上一個輸入框（iced 0.14 只有輸入框能取得焦點）。
        if self.dialog.is_some() {
            return match key {
                // 設定對話框：Ctrl+Tab／Ctrl+Shift+Tab 換頁（頁面清單的按鈕不能用 Tab 移過去）。
                Key::Named(Named::Tab) if ctrl && matches!(self.dialog, Some(Dialog::Settings(_))) => {
                    if let Some(Dialog::Settings(form)) = &mut self.dialog {
                        form.page = form.page.step(!shift);
                    }
                    Task::none()
                }
                Key::Named(Named::Tab) => {
                    if shift {
                        operation::focus_previous()
                    } else {
                        operation::focus_next()
                    }
                }
                Key::Named(Named::Escape) => {
                    self.dialog = None;
                    Task::none()
                }
                Key::Named(Named::Enter) => {
                    self.submit_dialog();
                    self.after_submit()
                }
                _ => Task::none(),
            };
        }

        if let Some(state) = self.menu {
            return self.on_menu_key(state, key, alt);
        }

        // Alt+1／Alt+3 切換「傳輸」與「RSS」分頁（qBittorrent mainwindow.cpp 的 switchTransferShortcut／switchRSSShortcut）。
        if alt && !ctrl {
            if let Key::Character(c) = key.as_ref() {
                match c {
                    "1" => return self.update(Message::SetPage(Page::Transfers)),
                    "2" => return self.update(Message::SetPage(Page::Search)),
                    "3" => return self.update(Message::SetPage(Page::Rss)),
                    "4" => return self.update(Message::SetPage(Page::Log)),
                    _ => {}
                }
            }
        }
        if self.page == Page::Rss && !ctrl && !alt {
            if let Some(task) = self.rss_key(&key) {
                return task;
            }
        }
        if self.page == Page::Search && !alt {
            if let Some(task) = self.search_key(&key, ctrl) {
                return task;
            }
        }
        if self.page == Page::Log && !alt {
            if let Some(task) = self.log_key(&key, ctrl, shift) {
                return task;
            }
        }

        match key.as_ref() {
            Key::Named(Named::Escape) => {
                if self.notice.is_some() {
                    self.notice = None;
                } else if !self.search.is_empty() {
                    self.search.clear();
                    return self.filter_changed();
                }
            }
            Key::Named(Named::F6) => {
                self.focus = match (self.focus, shift) {
                    (FocusArea::Sidebar, false) | (FocusArea::Details, true) => FocusArea::Table,
                    (FocusArea::Table, false) | (FocusArea::Sidebar, true) => FocusArea::Details,
                    (FocusArea::Details, false) | (FocusArea::Table, true) => FocusArea::Sidebar,
                };
            }
            // 同 qBittorrent：Tracker 分頁有焦點時，F2 編輯 tracker 網址。
            Key::Named(Named::F2) if self.trackers_focused() => return self.tracker_command(TrackerCommand::Edit),
            Key::Named(Named::F2) => return self.perform(Action::Rename),
            Key::Named(Named::ContextMenu) => return self.open_context_menu(),
            Key::Named(Named::F10) if shift => return self.open_context_menu(),
            // 同 qBittorrent：使用者分頁有焦點時，Delete 是永久封鎖選取的使用者。
            Key::Named(Named::Delete) if self.peers_focused() => return self.peer_command(PeerCommand::Ban),
            Key::Named(Named::Delete) if self.trackers_focused() => {
                return self.tracker_command(TrackerCommand::Remove)
            }
            Key::Named(Named::Delete) => {
                return self.perform(if shift { Action::RemoveWithFiles } else { Action::Remove });
            }
            Key::Named(Named::Enter) if self.focus == FocusArea::Table => {
                return self.perform(Action::ToggleStartStop);
            }
            Key::Named(
                named
                @ (Named::ArrowUp | Named::ArrowDown | Named::Home | Named::End | Named::PageUp | Named::PageDown),
            ) => {
                return match self.focus {
                    FocusArea::Table => self.navigate_table(named, shift),
                    FocusArea::Sidebar => self.navigate_sidebar(named),
                    // 使用者分頁：上下鍵移動選取（左右鍵照樣切換分頁）。
                    FocusArea::Details if self.active_tab == DetailTab::Peers => {
                        self.navigate_peers(named, shift);
                        Task::none()
                    }
                    FocusArea::Details if self.active_tab == DetailTab::Trackers => {
                        let keys = self.tracker_keys();
                        self.tracker_list.navigate(&keys, named, shift);
                        Task::none()
                    }
                    FocusArea::Details => self.navigate_tabs(named),
                };
            }
            Key::Named(Named::ArrowLeft | Named::ArrowRight) if self.focus == FocusArea::Details => {
                let forward = matches!(key, Key::Named(Named::ArrowRight));
                return self.navigate_tabs(if forward { Named::ArrowDown } else { Named::ArrowUp });
            }
            Key::Character(c) => {
                let c = c.to_lowercase();
                match (c.as_str(), ctrl, shift, alt) {
                    ("c", true, false, false) if self.peers_focused() => return self.peer_command(PeerCommand::Copy),
                    ("c", true, false, false) if self.trackers_focused() => {
                        return self.tracker_command(TrackerCommand::Copy)
                    }
                    ("a", true, false, false) => return self.perform(Action::SelectAll),
                    // 同 qBittorrent：Ctrl+I 開啟統計。
                    ("i", true, false, false) => return self.open_dialog(Dialog::Statistics),
                    // qBittorrent「檢視 → 鎖定 qBittorrent」的 Ctrl+L。
                    ("l", true, false, false) => return self.update(Message::Lock),
                    ("s", true, false, false) => return self.perform(Action::Start),
                    ("p", true, false, false) => return self.perform(Action::Stop),
                    ("m", true, false, false) => return self.perform(Action::ForceStart),
                    ("r", true, false, false) => return self.perform(Action::Recheck),
                    ("o", true, false, false) => return self.open_dialog(self.new_add_dialog(false)),
                    ("o", true, true, false) => return self.open_dialog(self.new_add_dialog(true)),
                    ("q", true, false, false) => return self.exit(),
                    ("f" | "e", true, false, false) => return operation::focus(Id::new(SEARCH_ID)),
                    ("+" | "=", true, false, _) => return self.perform(Action::QueueUp),
                    ("-", true, false, _) => return self.perform(Action::QueueDown),
                    ("+" | "=", true, true, _) => return self.perform(Action::QueueTop),
                    ("-" | "_", true, true, _) => return self.perform(Action::QueueBottom),
                    ("o", false, false, true) => return self.open_dialog(self.new_settings_dialog()),
                    (m, false, false, true) if MenuId::ALL.iter().any(|id| id.mnemonic() == m) => {
                        let root = MenuId::ALL.into_iter().find(|id| id.mnemonic() == m).unwrap_or(MenuId::File);
                        self.open_menu_with_keyboard(root);
                    }
                    ("g", false, false, true) => return self.update(Message::TabSelected(DetailTab::General)),
                    ("c", false, false, true) => return self.update(Message::TabSelected(DetailTab::Trackers)),
                    ("r", false, false, true) => return self.update(Message::TabSelected(DetailTab::Peers)),
                    ("b", false, false, true) => return self.update(Message::TabSelected(DetailTab::HttpSources)),
                    ("z", false, false, true) => return self.update(Message::TabSelected(DetailTab::Content)),
                    ("d", false, false, true) => return self.update(Message::TabSelected(DetailTab::Speed)),
                    _ => {}
                }
            }
            _ => {}
        }
        Task::none()
    }

    /// 用鍵盤開啟列表的右鍵選單：只在列表有焦點、而且有選取的 torrent 時（不然每一項都是停用的）。
    /// Menu 鍵／Shift+F10：開啟有焦點的列表的右鍵選單。
    fn open_context_menu(&mut self) -> Task<Message> {
        if self.page == Page::Rss {
            return self.update_rss(RssMessage::OpenContextMenu);
        }
        if self.trackers_focused() {
            self.open_menu_with_keyboard(MenuId::Trackers);
            return Task::none();
        }
        // 使用者分頁有焦點：使用者的右鍵選單。
        if self.peers_focused() {
            self.open_menu_with_keyboard(MenuId::Peers);
            return Task::none();
        }
        // 側欄有焦點、最後點的是分類或標籤：那一區的右鍵選單（滑鼠右鍵也是這一份）。
        if self.focus == FocusArea::Sidebar {
            if let Some(menu) = self.sidebar_menu {
                self.open_menu_with_keyboard(menu);
                return Task::none();
            }
        }
        self.open_torrent_menu();
        Task::none()
    }

    fn open_torrent_menu(&mut self) {
        if self.focus == FocusArea::Table && !self.selection.is_empty() {
            self.open_menu_with_keyboard(MenuId::Torrent);
        }
    }

    /// 用鍵盤開啟選單：停在第一個可以選的項目。
    fn open_menu_with_keyboard(&mut self, root: MenuId) {
        let list = menu_bar::entries(self, root);
        self.menu = Some(MenuState { root, highlight: menu_bar::next_focusable(&list, None, true), sub: None });
    }

    /// 選單開著時的鍵盤操作。其他快捷鍵在選單開著時都不作用。
    fn on_menu_key(&mut self, state: MenuState, key: Key, alt: bool) -> Task<Message> {
        let list = menu_bar::entries(self, state.root);
        let sub_entries = |index: usize| match list.get(index) {
            Some(Entry::Submenu { entries, .. }) => entries.clone(),
            _ => Vec::new(),
        };
        let mut next = state;
        match key.as_ref() {
            Key::Named(Named::Escape) => {
                if state.sub.is_some() {
                    next.sub = None;
                } else {
                    self.menu = None;
                    return Task::none();
                }
            }
            Key::Named(named @ (Named::ArrowDown | Named::ArrowUp)) => {
                let forward = named == Named::ArrowDown;
                match state.sub {
                    Some((parent, highlight)) => {
                        let sub = sub_entries(parent);
                        next.sub = Some((parent, menu_bar::next_focusable(&sub, highlight, forward)));
                    }
                    None => next.highlight = menu_bar::next_focusable(&list, state.highlight, forward),
                }
            }
            Key::Named(Named::ArrowRight) => {
                let highlighted_submenu =
                    state.highlight.filter(|i| matches!(list.get(*i), Some(Entry::Submenu { .. })));
                match (state.sub, highlighted_submenu) {
                    (None, Some(index)) => {
                        next.sub = Some((index, menu_bar::next_focusable(&sub_entries(index), None, true)));
                    }
                    _ if state.root.is_context_menu() => {}
                    _ => {
                        self.open_menu_with_keyboard(state.root.step(true));
                        return Task::none();
                    }
                }
            }
            Key::Named(Named::ArrowLeft) => {
                if state.sub.is_some() {
                    next.sub = None;
                } else if !state.root.is_context_menu() {
                    self.open_menu_with_keyboard(state.root.step(false));
                    return Task::none();
                }
            }
            Key::Named(Named::Enter | Named::Space) => {
                let chosen = match state.sub {
                    Some((parent, Some(index))) => sub_entries(parent).get(index).cloned(),
                    Some((_, None)) => None,
                    None => state.highlight.and_then(|i| list.get(i).cloned()),
                };
                match chosen {
                    Some(Entry::Action { message: Some(message), .. }) => {
                        self.menu = None;
                        return self.update(message);
                    }
                    Some(Entry::Submenu { entries, .. }) => {
                        if let Some(index) = state.highlight {
                            next.sub = Some((index, menu_bar::next_focusable(&entries, None, true)));
                        }
                    }
                    _ => {}
                }
            }
            Key::Character(c) if alt => {
                let c = c.to_lowercase();
                if let Some(root) = MenuId::ALL.into_iter().find(|id| id.mnemonic() == c) {
                    self.open_menu_with_keyboard(root);
                    return Task::none();
                }
            }
            _ => {}
        }
        self.menu = Some(next);
        Task::none()
    }

    fn navigate_table(&mut self, key: Named, extend: bool) -> Task<Message> {
        if self.order.is_empty() {
            return Task::none();
        }
        let last = self.order.len() - 1;
        let current = self.cursor.clone().and_then(|id| self.index_of(&id));
        let page = self.page_rows();
        let target = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => last,
            (Named::ArrowDown | Named::PageDown, None) => 0,
            (Named::ArrowUp | Named::PageUp, None) => last,
            (Named::ArrowDown, Some(i)) => (i + 1).min(last),
            (Named::ArrowUp, Some(i)) => i.saturating_sub(1),
            (Named::PageDown, Some(i)) => (i + page).min(last),
            (Named::PageUp, Some(i)) => i.saturating_sub(page),
            (_, Some(i)) => i,
            (_, None) => 0,
        };
        self.move_cursor(target, extend)
    }

    /// 側欄有焦點時，上下鍵在「狀態」篩選之間移動。
    fn navigate_sidebar(&mut self, key: Named) -> Task<Message> {
        let all = StatusFilter::ALL;
        let index = all.iter().position(|s| *s == self.filter.status).unwrap_or(0);
        let target = match key {
            Named::ArrowDown => (index + 1).min(all.len() - 1),
            Named::ArrowUp => index.saturating_sub(1),
            Named::Home | Named::PageUp => 0,
            _ => all.len() - 1,
        };
        self.filter.status = all[target];
        self.filter_changed()
    }

    /// 詳細面板有焦點時，方向鍵切換分頁。
    fn navigate_tabs(&mut self, key: Named) -> Task<Message> {
        let all = DetailTab::ALL;
        let index = all.iter().position(|t| *t == self.active_tab).unwrap_or(0);
        let target = match key {
            Named::ArrowDown | Named::PageDown => (index + 1).min(all.len() - 1),
            Named::ArrowUp | Named::PageUp => index.saturating_sub(1),
            Named::Home => 0,
            _ => all.len() - 1,
        };
        self.active_tab = all[target];
        self.refresh_details();
        Task::none()
    }

    // ───────────────────────────── 操作 ─────────────────────────────

    // ───────────────────────────── 視窗與通知區域 ─────────────────────────────

    /// 主視窗的設定。關閉鈕由 App 處理（可能只是縮到通知區域）。
    fn window_settings(&self) -> window::Settings {
        window::Settings {
            size: self.window_size,
            icon: tray::window_icon(),
            exit_on_close_request: false,
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: APP_ID.to_string(),
                ..Default::default()
            },
            ..window::Settings::default()
        }
    }

    /// 開啟主視窗；已經開著就移到前景。
    fn open_window(&mut self) -> Task<Message> {
        if let Some(id) = self.window {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(self.window_settings());
        self.window = Some(id);
        Task::batch([open.map(|_| Message::Noop), self.sync_tray()])
    }

    /// 縮到通知區域。Wayland 不能隱藏視窗，所以直接關掉，要顯示時再開一個新的（App 的狀態都還在）。
    fn hide_window(&mut self) -> Task<Message> {
        let Some(id) = self.window.take() else {
            return Task::none();
        };
        self.menu = None;
        self.resizing = None;
        Task::batch([window::close(id), self.sync_tray()])
    }

    /// 把目前的速率、替代速率、視窗狀態送給通知區域圖示（有變才送）。
    fn sync_tray(&mut self) -> Task<Message> {
        let Some(handle) = &self.tray else {
            return Task::none();
        };
        let units = self.settings.units;
        let state = TrayState {
            window_visible: self.window.is_some(),
            alt_speed: self.capabilities.alt_speed.then_some(self.session.alt_speed_enabled),
            download: format::format_speed(Some(self.session.download_rate), units),
            upload: format::format_speed(Some(self.session.upload_rate), units),
            downloading: self.session.download_rate > 0,
            uploading: self.session.upload_rate > 0,
            locked: self.locked,
        };
        if self.tray_state.as_ref() == Some(&state) {
            return Task::none();
        }
        self.tray_state = Some(state.clone());
        Task::perform(handle.clone().set_state(state), |_| Message::Noop)
    }

    fn on_tray(&mut self, event: TrayEvent) -> Task<Message> {
        // 會開對話框的項目要先把視窗叫出來。
        let with_window = |app: &mut App, message: Message| {
            let show = app.open_window();
            let then = app.update(message);
            Task::batch([show, then])
        };
        let task = match event {
            TrayEvent::ToggleWindow => {
                if self.window.is_some() {
                    self.hide_window()
                } else {
                    self.open_window()
                }
            }
            TrayEvent::ShowWindow => self.open_window(),
            // 鎖住時只能叫出視窗（顯示鎖定畫面）；選單的其他項目也已經停用。
            _ if self.locked => Task::none(),
            TrayEvent::AddFile => {
                let dialog = self.new_add_dialog(false);
                with_window(self, Message::OpenDialog(Box::new(dialog)))
            }
            TrayEvent::AddLink => {
                let dialog = self.new_add_dialog(true);
                with_window(self, Message::OpenDialog(Box::new(dialog)))
            }
            TrayEvent::GlobalDownloadLimit => with_window(self, Message::OpenGlobalLimit { upload: false }),
            TrayEvent::GlobalUploadLimit => with_window(self, Message::OpenGlobalLimit { upload: true }),
            TrayEvent::ToggleAltSpeed => {
                if self.capabilities.alt_speed {
                    self.update(Message::ToggleAltSpeed)
                } else {
                    Task::none()
                }
            }
            TrayEvent::StartAll | TrayEvent::StopAll => {
                let ids: Vec<TorrentId> = self.torrents.keys().cloned().collect();
                if !ids.is_empty() {
                    self.run(if event == TrayEvent::StartAll { Command::Start(ids) } else { Command::Stop(ids) });
                }
                Task::none()
            }
            TrayEvent::Exit => return self.exit(),
        };
        let focus = if self.locked { operation::focus(Id::new(UNLOCK_INPUT_ID)) } else { Task::none() };
        Task::batch([task, focus, self.sync_tray()])
    }

    /// 執行後端指令；失敗時把「發生什麼事＋怎麼處理」顯示在訊息列。
    fn run(&mut self, command: Command) {
        self.run_ok(command);
    }

    /// 同 [`run`](Self::run)，回傳是否成功（失敗時已經回報）。
    fn run_ok(&mut self, command: Command) -> bool {
        match self.backend.execute(command) {
            Ok(()) => {
                self.refresh();
                true
            }
            Err(error) => {
                self.report(&error);
                false
            }
        }
    }

    /// 「Torrent 已經存在」的回答：「是」就用 `MergeTrackers::Yes` 再加入一次（引擎在找 metadata 之前就
    /// 認出重複，馬上合併）；「否」不做任何事（同 qBittorrent）。
    fn answer_merge_trackers(&mut self, duplicate: crate::backend::DuplicateTorrent, merge: bool) {
        if !merge || duplicate.private {
            return;
        }
        let request = AddRequest { merge_trackers: crate::backend::MergeTrackers::Yes, ..duplicate.request };
        if let Err(error) = self.backend.execute(Command::Add(request)) {
            self.report(&error);
        }
    }

    fn report(&mut self, error: &BackendError) {
        if let Some(detail) = &error.detail {
            eprintln!("後端錯誤：{detail}");
        }
        self.notice = Some(error.message());
    }

    fn perform(&mut self, action: Action) -> Task<Message> {
        if action == Action::SelectAll {
            self.selection = self.order.iter().cloned().collect();
            self.refresh_details();
            return Task::none();
        }

        let ids = self.selected_ids();
        if ids.is_empty() {
            return Task::none();
        }

        match action {
            Action::Start => self.run(Command::Start(ids)),
            Action::Stop => self.run(Command::Stop(ids)),
            Action::ForceStart => self.run(Command::ForceStart(ids)),
            Action::ToggleStartStop => {
                let any_running = self.selection_any(|t| !t.stopped);
                self.run(if any_running { Command::Stop(ids) } else { Command::Start(ids) });
            }
            Action::Remove => return self.open_dialog(Dialog::ConfirmRemove { ids, delete_files: false }),
            Action::RemoveWithFiles => return self.open_dialog(Dialog::ConfirmRemove { ids, delete_files: true }),
            Action::Recheck if self.advanced.confirm_recheck => {
                return self.open_dialog(Dialog::ConfirmRecheck { ids })
            }
            Action::Recheck => self.run(Command::Recheck(ids)),
            Action::Reannounce => self.run(Command::Reannounce(ids)),
            Action::QueueTop => self.run(Command::QueueTop(ids)),
            Action::QueueUp => self.run(Command::QueueUp(ids)),
            Action::QueueDown => self.run(Command::QueueDown(ids)),
            Action::QueueBottom => self.run(Command::QueueBottom(ids)),
            Action::CopyName => return self.copy(ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.name.clone())),
            Action::CopyHash => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).filter_map(|t| t.info_hash_v1.clone()));
            }
            Action::CopyHashV2 => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).filter_map(|t| t.info_hash_v2.clone()));
            }
            Action::CopySavePath => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.save_path.clone()));
            }
            Action::Rename => {
                let name = self.torrent(&ids[0]).map(|t| t.name.clone()).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::Rename,
                    ids: vec![ids[0].clone()],
                    value: name,
                });
            }
            Action::NewCategory => {
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::NewCategory, ids, value: String::new() });
            }
            Action::SetCategory(category) => self.run(Command::SetCategory { ids, category }),
            Action::AddTag => {
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::AddTag, ids, value: String::new() });
            }
            Action::RemoveAllTags => {
                let tags: Vec<String> = ids
                    .iter()
                    .filter_map(|id| self.torrent(id))
                    .flat_map(|t| t.tags.iter().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if self.advanced.confirm_remove_all_tags {
                    return self.open_dialog(Dialog::ConfirmRemoveAllTags { ids, tags });
                }
                self.run(Command::RemoveTags { ids, tags });
            }
            Action::ExportTorrent => {
                // 預設是設定裡的儲存路徑（qBittorrent 的資料夾對話框從上次的位置開始）。
                let folder = self.backend.download_settings().map(|d| d.save_path).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::ExportTorrent, ids, value: folder });
            }
            Action::Move => {
                let path = self.torrent(&ids[0]).map(|t| t.save_path.clone()).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::Move, ids, value: path });
            }
            Action::LimitDownload => {
                let current = self.torrent(&ids[0]).map(|t| t.download_limit / 1024).unwrap_or(0);
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::DownloadLimit,
                    ids,
                    value: current.to_string(),
                });
            }
            Action::LimitUpload => {
                let current = self.torrent(&ids[0]).map(|t| t.upload_limit / 1024).unwrap_or(0);
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::UploadLimit,
                    ids,
                    value: current.to_string(),
                });
            }
            Action::SetSequential(enabled) => self.run(Command::SetSequential { ids, enabled }),
            Action::SetFirstLastPiece(enabled) => self.run(Command::SetFirstLastPiece { ids, enabled }),
            Action::SetSuperSeeding(enabled) => self.run(Command::SetSuperSeeding { ids, enabled }),
            Action::TorrentOptions => return self.open_torrent_options(ids),
            Action::ShareLimits => {
                // 選取的設定都一樣就顯示那一組，不一樣就從「全部預設」開始（同 qBittorrent 的
                // Torrent 選項：不一致的欄位不預先填）。
                let mut limits = ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.share_limits);
                let first = limits.next().unwrap_or_default();
                let same = limits.all(|l| l == first);
                let form = ShareLimitsForm::from_limits(&if same { first } else { Default::default() });
                return self.open_dialog(Dialog::ShareLimits { ids, form });
            }
            Action::SelectAll => {}
        }
        Task::none()
    }

    fn update_web_seed(&mut self, message: WebSeedMessage) -> Task<Message> {
        let Some(id) = self.current().map(|t| t.id.clone()) else {
            return Task::none();
        };
        match message {
            WebSeedMessage::Input(text) => self.web_seed_form.input = text,
            WebSeedMessage::Submit => match crate::backend::parse_web_seed_url(&self.web_seed_form.input) {
                Err(error) => self.report(&error),
                Ok(url) => {
                    if let Some(old) = self.web_seed_form.editing.take().filter(|old| old != &url) {
                        if let Err(error) =
                            self.backend.execute(Command::RemoveWebSeeds { id: id.clone(), urls: vec![old] })
                        {
                            self.report(&error);
                            return Task::none();
                        }
                    }
                    self.web_seed_form = WebSeedForm::default();
                    self.run(Command::AddWebSeeds { id, urls: vec![url] });
                    self.refresh_details();
                }
            },
            WebSeedMessage::Edit(url) => {
                self.web_seed_form = WebSeedForm { input: url.clone(), editing: Some(url) };
                return operation::focus(Id::new(WEB_SEED_INPUT_ID));
            }
            WebSeedMessage::CancelEdit => self.web_seed_form = WebSeedForm::default(),
            WebSeedMessage::Remove(url) => {
                if self.web_seed_form.editing.as_ref() == Some(&url) {
                    self.web_seed_form = WebSeedForm::default();
                }
                self.run(Command::RemoveWebSeeds { id, urls: vec![url] });
                self.refresh_details();
            }
            WebSeedMessage::Copy(url) => return self.copy(std::iter::once(url)),
        }
        Task::none()
    }

    fn copy(&self, lines: impl Iterator<Item = String>) -> Task<Message> {
        let text = lines.collect::<Vec<_>>().join("\n");
        if text.is_empty() {
            Task::none()
        } else {
            iced::clipboard::write(text)
        }
    }

    /// 設定對話框：佇列的欄位用後端目前的設定預先填好。
    pub fn new_settings_dialog(&self) -> Dialog {
        Dialog::Settings(SettingsForm {
            queue: self.backend.queue_settings().map(|q| QueueForm {
                enabled: q.enabled,
                max_downloads: limit_text(q.max_downloads),
                max_uploads: limit_text(q.max_uploads),
                max_active: limit_text(q.max_active),
            }),
            peer_protocol: self.backend.peer_protocol(),
            encryption: self.backend.encryption(),
            rss: RssForm::from_settings(&self.rss.settings),
            search: SearchForm::from_settings(&self.search_settings),
            resolve_countries: self.resolve_countries,
            advanced: self.advanced.clone(),
            share_limits: self.backend.global_share_limits().map(|l| Box::new(ShareLimitsForm::from_limits(&l))),
            upload_slots: self.backend.upload_slots().map(|s| (limit_text(s.global), limit_text(s.per_torrent))),
            connection_limits: self
                .backend
                .connection_limits()
                .map(|l| (limit_text(l.global), limit_text(l.per_torrent))),
            ip_filter: self.backend.ip_filter().map(|f| {
                Box::new(IpFilterForm {
                    enabled: f.enabled,
                    path: f.path,
                    banned: creator::EditorText(iced::widget::text_editor::Content::with_text(&f.banned.join("\n"))),
                })
            }),
            auto_trackers: self.backend.auto_trackers().map(|a| {
                Box::new(AutoTrackersForm {
                    enabled: a.enabled,
                    list: creator::EditorText(iced::widget::text_editor::Content::with_text(&a.list)),
                    from_url_enabled: a.from_url_enabled,
                    url: a.url,
                })
            }),
            page: SettingsPage::default(),
            speed: self.backend.speed_settings().map(|s| Box::new(SpeedForm::from_settings(&s))),
            downloads: self.backend.download_settings().map(|d| Box::new(DownloadsForm::from_settings(&d))),
            file_log: Box::new(FileLogForm::from_settings(&self.file_log)),
            connection: self.backend.connection_settings().map(|c| {
                Box::new(ConnectionForm {
                    port: c.port.map(|p| p.to_string()).unwrap_or_default(),
                    port_forwarding: c.port_forwarding,
                    dht: c.dht,
                    pex: c.pex,
                    lsd: c.lsd,
                    max_checking: c.max_checking.to_string(),
                    anonymous: c.anonymous,
                    proxy: ProxyForm::from_settings(&c.proxy),
                })
            }),
        })
    }

    /// 目前開著的分享限制表單（設定頁的做種限制或「分享限制」對話框）。
    fn share_limits_form(&mut self) -> Option<&mut ShareLimitsForm> {
        match &mut self.dialog {
            Some(Dialog::Settings(SettingsForm { share_limits: Some(form), .. })) => Some(&mut **form),
            Some(Dialog::ShareLimits { form, .. }) => Some(form),
            Some(Dialog::TorrentOptions(f)) => Some(&mut f.current.share),
            Some(Dialog::Category { form, .. }) => Some(form),
            _ => None,
        }
    }

    /// 側欄分類的右鍵選單（同 qBittorrent `CategoryFilterWidget`）。
    pub(crate) fn category_command(&mut self, command: CategoryCommand) -> Task<Message> {
        // 「全部」「未分類」不是真的分類。
        let current = self.filter.category.clone().filter(|c| !c.is_empty());
        let visible = self.order.clone();
        match command {
            CategoryCommand::Add | CategoryCommand::AddSubcategory => {
                // 同 qBittorrent `createCategory`：預先填「父分類/新分類」。
                let parent = if command == CategoryCommand::AddSubcategory {
                    current.unwrap_or_default()
                } else {
                    String::new()
                };
                let name = if parent.is_empty() { "新分類".to_string() } else { format!("{parent}/新分類") };
                let form = ShareLimitsForm::from_limits(&Default::default());
                return self.open_dialog(Dialog::Category { name, editing: false, form });
            }
            CategoryCommand::Edit => {
                if let Some(name) = current {
                    let own =
                        self.backend.category_share_limits().and_then(|m| m.get(&name).copied()).unwrap_or_default();
                    let form = ShareLimitsForm::from_limits(&own);
                    return self.open_dialog(Dialog::Category { name, editing: true, form });
                }
            }
            CategoryCommand::Remove => {
                // qBittorrent 直接移除，不再確認（torrent 會改到父分類）。
                if let Some(name) = current {
                    self.run(Command::RemoveCategory(name));
                    self.filter.category = None;
                    return self.filter_changed();
                }
            }
            CategoryCommand::RemoveUnused => {
                // 數量已經包含子分類：是 0 的連子分類都沒有 torrent。
                let unused: Vec<String> =
                    self.counts.categories.iter().filter(|(_, n)| *n == 0).map(|(c, _)| c.clone()).collect();
                for name in unused {
                    self.run(Command::RemoveCategory(name));
                }
            }
            CategoryCommand::StartTorrents => self.run(Command::Start(visible)),
            CategoryCommand::ForceStartTorrents => self.run(Command::ForceStart(visible)),
            CategoryCommand::StopTorrents => self.run(Command::Stop(visible)),
            CategoryCommand::RemoveTorrents => {
                if !visible.is_empty() {
                    return self.open_dialog(Dialog::ConfirmRemove { ids: visible, delete_files: false });
                }
            }
        }
        Task::none()
    }

    /// 側欄標籤的右鍵選單（qBittorrent `TagFilterWidget`）。「全部」「無標籤」不是真的標籤。
    pub(crate) fn tag_command(&mut self, command: TagCommand) -> Task<Message> {
        let current = self.filter.tag.clone().filter(|t| !t.is_empty());
        let visible = self.order.clone();
        match command {
            TagCommand::Add => {
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::CreateTag,
                    ids: Vec::new(),
                    value: String::new(),
                });
            }
            TagCommand::Remove => {
                // qBittorrent 直接移除，不再確認：torrent 不受影響，只是拿掉這個標籤，之後還能再加回來。
                if let Some(name) = current {
                    if self.run_ok(Command::RemoveTag(name.clone())) {
                        self.notice = Some(format!("已移除標籤「{name}」"));
                    }
                    self.filter.tag = None;
                    return self.filter_changed();
                }
            }
            TagCommand::RemoveUnused => {
                let unused: Vec<String> =
                    self.counts.tags.iter().filter(|(_, n)| *n == 0).map(|(t, _)| t.clone()).collect();
                let count = unused.into_iter().filter(|name| self.run_ok(Command::RemoveTag(name.clone()))).count();
                if count > 0 {
                    self.notice = Some(format!("已移除 {count} 個未使用的標籤"));
                }
            }
            TagCommand::StartTorrents => {
                self.run(Command::Start(visible));
            }
            TagCommand::ForceStartTorrents => {
                self.run(Command::ForceStart(visible));
            }
            TagCommand::StopTorrents => {
                self.run(Command::Stop(visible));
            }
            TagCommand::RemoveTorrents => {
                if !visible.is_empty() {
                    return self.open_dialog(Dialog::ConfirmRemove { ids: visible, delete_files: false });
                }
            }
        }
        Task::none()
    }

    /// 「預設」實際用的分享限制：`category` 的設定，再往上是父分類與全域（同 qBittorrent
    /// `categoryShareLimits`）。後端不支援分享限制時回傳 `None`。
    pub fn category_limits(&self, category: &str) -> Option<crate::model::share_limits::ShareLimits> {
        let global = self.backend.global_share_limits()?;
        let own = self.backend.category_share_limits().unwrap_or_default();
        Some(crate::model::share_limits::category_limits(category, &own, &global))
    }

    pub fn new_add_dialog(&self, link: bool) -> Dialog {
        let downloads = self.backend.download_settings();
        let mut form = AddForm {
            source: String::new(),
            save_path: self.backend.default_save_path(),
            category: self.filter.category.clone().unwrap_or_default(),
            // 「加入後不要開始下載」（qBittorrent `AddTorrentStopped`）是對話框的預設值。
            start: !downloads.as_ref().is_some_and(|d| d.add_stopped),
            content_layout: downloads.as_ref().map(|d| d.content_layout).unwrap_or_default(),
            stop_condition: downloads.as_ref().map(|d| d.stop_condition).unwrap_or_default(),
            ..AddForm::default()
        };
        // 同 qBittorrent `AddNewTorrentDialog`：已經有 metadata（.torrent 檔）時沒有「收到 metadata 時」，
        // 預設是它的話改成加入後不要開始。
        if !link && form.stop_condition == StopCondition::MetadataReceived {
            form.start = false;
            form.stop_condition = StopCondition::None;
        }
        if link {
            Dialog::AddLink(form)
        } else {
            Dialog::AddFile(form)
        }
    }

    /// 命令列（或檔案管理員、另一份 qbt-rs）開啟的 torrent：設定成顯示新增對話框時排進
    /// `queued_adds` 逐一顯示，否則直接加入（qBittorrent `AddNewTorrentDialog/Enabled`、
    /// `AddTorrentStopped`、`Application::processParams`）。
    fn add_from_command_line(&mut self, sources: &[String]) {
        let downloads = self.backend.download_settings();
        let show_dialog = downloads.as_ref().is_some_and(|d| d.show_add_dialog);
        for source in sources {
            let source = source.trim();
            if source.is_empty() {
                continue;
            }
            if show_dialog {
                self.queued_adds.push_back(source.to_string());
                continue;
            }
            let request = AddRequest {
                source: if is_link_source(source) {
                    AddSource::Url(source.to_string())
                } else {
                    AddSource::File(source.to_string())
                },
                save_path: String::new(),
                category: String::new(),
                tags: Vec::new(),
                stopped: downloads.as_ref().is_some_and(|d| d.add_stopped),
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            };
            if let Err(error) = self.backend.execute(Command::Add(request)) {
                self.report(&error);
            }
        }
    }

    /// 顯示下一個從命令列開啟的 torrent 的新增對話框，並開始讀取檔案清單。
    pub fn next_queued_add(&mut self) -> Task<Message> {
        // 鎖住時先排著，解鎖後再顯示（不然對話框會藏在鎖定畫面後面）。
        if self.dialog.is_some() || self.locked {
            return Task::none();
        }
        let Some(source) = self.queued_adds.pop_front() else {
            return Task::none();
        };
        let link = is_link_source(&source);
        let mut dialog = self.new_add_dialog(link);
        if let Dialog::AddLink(form) | Dialog::AddFile(form) = &mut dialog {
            form.opened_file = (!link).then(|| source.clone());
            form.source = source;
        }
        Task::batch([self.open_dialog(dialog), self.update(Message::AddLoadFiles)])
    }

    fn open_dialog(&mut self, dialog: Dialog) -> Task<Message> {
        let has_input = matches!(
            dialog,
            Dialog::AddLink(_)
                | Dialog::AddFile(_)
                | Dialog::Prompt { .. }
                | Dialog::AddPeers { .. }
                | Dialog::AddTrackers { .. }
                | Dialog::EditTracker { .. }
                | Dialog::TorrentOptions(_)
                | Dialog::LockPassword { .. }
        );
        self.dialog = Some(dialog);
        if has_input {
            operation::focus(Id::new(DIALOG_INPUT_ID))
        } else {
            Task::none()
        }
    }

    fn submit_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let mut rss_turned_on_auto = false;
        let result = match &dialog {
            Dialog::AddLink(form) | Dialog::AddFile(form) => {
                let source = if matches!(dialog, Dialog::AddLink(_)) {
                    AddSource::Url(form.source.clone())
                } else {
                    AddSource::File(form.source.clone())
                };
                // 讀了檔案清單就只下載勾選的。同 qBittorrent：清單裡選好的檔案是明確的選擇，「排除的檔名」
                // 只套用在沒有讀取清單的時候。
                let only_files = match &form.preview {
                    PreviewState::Ready { selected, .. } => Some(selected.iter().copied().collect()),
                    _ => None,
                };
                self.backend.execute(Command::Add(AddRequest {
                    source,
                    save_path: form.save_path.clone(),
                    category: form.category.trim().to_string(),
                    tags: Vec::new(),
                    stopped: !form.start,
                    only_files,
                    share_limits: Default::default(),
                    content_layout: Some(form.content_layout),
                    stop_condition: Some(if form.start { form.stop_condition } else { StopCondition::None }),
                    // 手動加入：已經在清單裡時，設定要詢問就先問（qBittorrent `GUIAddTorrentManager`）。
                    merge_trackers: crate::backend::MergeTrackers::Ask,
                }))
            }
            Dialog::ConfirmRemove { ids, delete_files } => {
                self.backend.execute(Command::Remove { ids: ids.clone(), delete_files: *delete_files })
            }
            Dialog::Prompt { kind, ids, value } => self.submit_prompt(*kind, ids.clone(), value.trim()),
            Dialog::ConfirmRssRemove { path } => self.rss_remove_item(path),
            Dialog::AddTrackers { id, text, .. } => {
                // 一行一個；空行在 qBittorrent 是分層級，引擎不分層級，這裡略過。
                let urls: Vec<String> =
                    text.text().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                if urls.is_empty() {
                    Err(BackendError::new("沒有輸入 tracker", "請一行輸入一個 tracker 網址"))
                } else {
                    match urls.iter().map(|u| crate::backend::parse_tracker_url(u)).collect::<Result<Vec<_>, _>>() {
                        Err(e) => Err(e),
                        Ok(urls) => self.backend.execute(Command::AddTrackers { id: id.clone(), urls }),
                    }
                }
            }
            Dialog::EditTracker { id, old, value } => self.backend.execute(Command::EditTracker {
                id: id.clone(),
                old: old.clone(),
                new: value.trim().to_string(),
            }),
            Dialog::ConfirmRecheck { ids } => self.backend.execute(Command::Recheck(ids.clone())),
            Dialog::ConfirmRemoveAllTags { ids, tags } => {
                self.backend.execute(Command::RemoveTags { ids: ids.clone(), tags: tags.clone() })
            }
            Dialog::ConfirmBanPeers { ips } => {
                let result = self.backend.execute(Command::BanPeers(ips.clone()));
                if result.is_ok() {
                    self.peer_list.selected.clear();
                    self.peer_list.anchor = None;
                    self.refresh_details();
                }
                result
            }
            Dialog::AddPeers { id, text } => {
                let lines: Vec<String> =
                    text.text().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                let parsed: Result<Vec<std::net::SocketAddr>, String> =
                    lines.iter().map(|l| crate::backend::parse_peer_address(l).ok_or_else(|| l.clone())).collect();
                match parsed {
                    _ if lines.is_empty() => Err(BackendError::new("沒有輸入使用者", "請至少輸入一個「IP:連接埠」")),
                    Err(bad) => Err(BackendError::new(
                        format!("「{bad}」不是正確的使用者位址"),
                        "格式是「IPv4:連接埠」或「[IPv6]:連接埠」，例如 192.0.2.1:6881",
                    )),
                    Ok(peers) => {
                        let count = peers.len();
                        let result = self.backend.execute(Command::AddPeers { id: id.clone(), peers });
                        if result.is_ok() {
                            self.notice = Some(format!("已經把 {count} 個使用者加到這個 torrent，正在連線"));
                        }
                        result
                    }
                }
            }
            Dialog::RssFeedOptions { path, url, interval } => {
                let secs = interval.trim();
                match if secs.is_empty() { Some(0) } else { secs.parse::<u64>().ok() } {
                    None => {
                        Err(BackendError::new("更新間隔必須是 0 以上的整數", "請輸入秒數；0 表示使用設定裡的預設間隔"))
                    }
                    Some(secs) => {
                        let now = unix_ms();
                        self.rss.set_feed_options(path, url, secs, now).map(|()| {
                            if let Some(new) = self.rss.session.feed_by_url(url.trim()).map(|f| f.uid.clone()) {
                                if let Some(p) = self.rss.session.path_of(&new) {
                                    self.rss_page.selection = RssSelection::Item(p.to_string());
                                }
                            }
                        })
                    }
                }
            }
            Dialog::Creator(_) => {
                // 按 Enter（焦點不在輸入框時）不做事；用「製作 torrent」按鈕。
                self.dialog = Some(dialog.clone());
                Ok(())
            }
            Dialog::SearchPlugins(_) => {
                // 外掛對話框沒有「確定」；保持開啟。
                self.dialog = Some(dialog.clone());
                Ok(())
            }
            Dialog::RssDownloader(_) => {
                // 規則編輯器沒有「確定」；保持開啟。
                self.dialog = Some(dialog.clone());
                Ok(())
            }
            Dialog::Settings(form) => {
                let file_log = form.file_log.parse(&self.file_log).map(|next| {
                    // 同 qBittorrent：開著「刪除舊備份」時每次套用都檢查一次。
                    if next != self.file_log || next.delete_old {
                        self.file_log = next;
                        self.apply_file_log();
                    }
                });
                let rss = form.rss.apply(&self.rss.settings).and_then(|settings| {
                    rss_turned_on_auto = settings.auto_download && !self.rss.settings.auto_download;
                    self.rss.apply_settings(settings)
                });
                let rss = rss.and_then(|()| form.search.apply()).and_then(|s| self.apply_search_settings(s));
                let rss = rss.and_then(|()| self.apply_resolve_countries(form.resolve_countries));
                self.advanced = AdvancedPrefs {
                    instance_name: form.advanced.instance_name.trim().to_string(),
                    ..form.advanced.clone()
                };
                let protocol = match form.peer_protocol {
                    Some(protocol) if Some(protocol) != self.backend.peer_protocol() => {
                        self.backend.execute(Command::SetPeerProtocol(protocol))
                    }
                    _ => Ok(()),
                };
                let encryption = match form.encryption {
                    Some(mode) if Some(mode) != self.backend.encryption() => {
                        self.backend.execute(Command::SetEncryption(mode))
                    }
                    _ => Ok(()),
                };
                let share = match &form.share_limits {
                    Some(limits) => match limits.parse() {
                        Ok(parsed) if Some(parsed) != self.backend.global_share_limits() => {
                            self.backend.execute(Command::SetGlobalShareLimits(parsed))
                        }
                        Ok(_) => Ok(()),
                        Err(hint) => Err(BackendError::new("做種限制的數值不正確", hint)),
                    },
                    None => Ok(()),
                };
                let slots = match &form.upload_slots {
                    Some((global, per_torrent)) => match (parse_limit(global), parse_limit(per_torrent)) {
                        (Some(global), Some(per_torrent)) => {
                            let slots = UploadSlots { global, per_torrent };
                            if Some(slots) == self.backend.upload_slots() {
                                Ok(())
                            } else {
                                self.backend.execute(Command::SetUploadSlots(slots))
                            }
                        }
                        _ => Err(BackendError::new("上傳名額必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
                    },
                    None => Ok(()),
                };
                let connection = match (&form.connection, self.backend.connection_settings()) {
                    (Some(c), Some(saved)) => {
                        let port = match c.port.trim() {
                            "" => Ok(saved.port),
                            text => text.parse::<u16>().ok().filter(|&p| p > 0).map(Some).ok_or(()),
                        };
                        let checking = c.max_checking.trim().parse::<u32>().ok().filter(|&n| n > 0);
                        match (port, checking, c.proxy.parse(&saved.proxy)) {
                            (_, _, Err(e)) => Err(e),
                            (Ok(port), Some(max_checking), Ok(proxy)) => {
                                let next = ConnectionSettings {
                                    port,
                                    port_forwarding: c.port_forwarding,
                                    dht: c.dht,
                                    pex: c.pex,
                                    lsd: c.lsd,
                                    max_checking,
                                    anonymous: c.anonymous,
                                    proxy,
                                };
                                if next == saved {
                                    Ok(())
                                } else {
                                    self.backend.execute(Command::SetConnectionSettings(next))
                                }
                            }
                            (Err(()), _, _) => {
                                Err(BackendError::new("監聽埠不正確", "請輸入 1 到 65535 之間的數字，或按「隨機」"))
                            }
                            (_, None, _) => {
                                Err(BackendError::new("同時檢查的 torrent 數不正確", "請輸入 1 以上的整數"))
                            }
                        }
                    }
                    _ => Ok(()),
                };
                let connections = match &form.connection_limits {
                    Some((global, per_torrent)) => match (parse_limit(global), parse_limit(per_torrent)) {
                        (Some(global), Some(per_torrent)) => {
                            let limits = ConnectionLimits { global, per_torrent };
                            if Some(limits) == self.backend.connection_limits() {
                                Ok(())
                            } else {
                                self.backend.execute(Command::SetConnectionLimits(limits))
                            }
                        }
                        _ => Err(BackendError::new("連線數上限必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
                    },
                    None => Ok(()),
                };
                let trackers = match (&form.auto_trackers, self.backend.auto_trackers()) {
                    (Some(f), Some(saved)) => {
                        let url = f.url.trim().to_string();
                        let next = AutoTrackers {
                            enabled: f.enabled,
                            list: f.list.text(),
                            from_url_enabled: f.from_url_enabled,
                            url: url.clone(),
                        };
                        if f.from_url_enabled && !(url.starts_with("http://") || url.starts_with("https://")) {
                            Err(BackendError::new("tracker 清單的網址不正確", "請輸入 http:// 或 https:// 開頭的網址"))
                        } else if next == saved {
                            Ok(())
                        } else {
                            self.backend.execute(Command::SetAutoTrackers(next))
                        }
                    }
                    _ => Ok(()),
                };
                let ip_filter = match (&form.ip_filter, self.backend.ip_filter()) {
                    (Some(f), Some(saved)) => {
                        let banned: Vec<String> = f
                            .banned
                            .text()
                            .lines()
                            .map(str::trim)
                            .filter(|l| !l.is_empty())
                            .map(str::to_string)
                            .collect();
                        let next = IpFilterSettings { enabled: f.enabled, path: f.path.trim().to_string(), banned };
                        if next.enabled && next.path.is_empty() {
                            Err(BackendError::new(
                                "沒有填 IP 過濾檔的路徑",
                                "請輸入 .dat、.p2p 或 .p2b 檔的路徑，或取消勾選「啟用 IP 過濾」",
                            ))
                        } else if next == saved && !next.enabled {
                            Ok(())
                        } else {
                            // 開著時每次都重新讀取過濾檔（qBittorrent 的「重新載入過濾器」）。
                            self.backend.execute(Command::SetIpFilter(next))
                        }
                    }
                    _ => Ok(()),
                };
                let downloads = match (&form.downloads, self.backend.download_settings()) {
                    (Some(f), Some(_)) if f.size_limit_mib().is_none() => Err(BackendError::new(
                        "「.torrent 檔大小上限」的數值不正確",
                        format!("請輸入 1 到 {MAX_TORRENT_FILE_SIZE_LIMIT_MIB} 之間的整數（單位 MiB）"),
                    )),
                    (Some(f), Some(saved)) => {
                        let next = f.to_settings();
                        let bad = next.excluded_enabled.then_some(()).and_then(|()| {
                            next.excluded_names.iter().find(|w| {
                                regex::RegexBuilder::new(&crate::rss::rule::wildcard_to_regex(w)).build().is_err()
                            })
                        });
                        match bad {
                            Some(bad) => Err(BackendError::new(
                                format!("排除的檔名「{bad}」不是正確的萬用字元樣式"),
                                "請檢查方括號 [ ] 有沒有成對，或刪掉這一行",
                            )),
                            None if next == saved => Ok(()),
                            None => {
                                let watched = if next.watched_folders != saved.watched_folders {
                                    crate::watch::validate(&next.watched_folders)
                                } else {
                                    Ok(())
                                };
                                // 開啟郵件通知時先檢查設定（關閉時不擋，可以先存著）。
                                let mail = if next.mail.enabled && next.mail != saved.mail {
                                    next.mail.check().map_err(|e| BackendError::new("郵件通知的設定不完整", e))
                                } else {
                                    Ok(())
                                };
                                watched
                                    .and(mail)
                                    .and_then(|()| self.backend.execute(Command::SetDownloadSettings(next.clone())))
                            }
                        }
                    }
                    _ => Ok(()),
                };
                let speed = match (&form.speed, self.backend.speed_settings()) {
                    (Some(f), Some(saved)) => f.to_settings().and_then(|next| {
                        if next == saved {
                            Ok(())
                        } else {
                            self.backend.execute(Command::SetSpeedSettings(next))
                        }
                    }),
                    _ => Ok(()),
                };
                file_log
                    .and(rss)
                    .and(protocol)
                    .and(encryption)
                    .and(share)
                    .and(slots)
                    .and(connection)
                    .and(connections)
                    .and(downloads)
                    .and(speed)
                    .and(trackers)
                    .and(ip_filter)
                    .and_then(|()| match &form.queue {
                        None => Ok(()),
                        Some(queue) => {
                            let parsed = (
                                parse_limit(&queue.max_downloads),
                                parse_limit(&queue.max_uploads),
                                parse_limit(&queue.max_active),
                            );
                            match parsed {
                                (Some(max_downloads), Some(max_uploads), Some(max_active)) => {
                                    self.backend.execute(Command::SetQueueSettings(QueueSettings {
                                        enabled: queue.enabled,
                                        max_downloads,
                                        max_uploads,
                                        max_active,
                                    }))
                                }
                                _ => Err(BackendError::new("佇列上限必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
                            }
                        }
                    })
            }
            Dialog::Category { name, editing, form } => {
                let name = name.trim().to_string();
                // 同 qBittorrent `Session::isValidCategoryName`。
                let valid = !name.is_empty()
                    && !name.contains('\\')
                    && !name.starts_with('/')
                    && !name.ends_with('/')
                    && !name.contains("//");
                if !valid {
                    Err(BackendError::new(
                        "分類名稱不正確",
                        "名稱不能是空白、不能有「\\」、不能用「/」開頭或結尾，也不能有連續的「//」",
                    ))
                } else if !editing && self.categories.contains(&name) {
                    Err(BackendError::new("已經有這個分類了", "請換一個名稱再試一次"))
                } else {
                    match form.parse() {
                        Ok(limits) => self.backend.execute(Command::SetCategoryShareLimits { category: name, limits }),
                        Err(hint) => Err(BackendError::new("分享限制的數值不正確", hint)),
                    }
                }
            }
            Dialog::TorrentOptions(form) => self.submit_torrent_options(form),
            Dialog::ShareLimits { ids, form } => match form.parse() {
                Ok(limits) => self.backend.execute(Command::SetShareLimits { ids: ids.clone(), limits }),
                Err(hint) => Err(BackendError::new("分享限制的數值不正確", hint)),
            },
            Dialog::About | Dialog::Statistics => Ok(()),
            Dialog::LockPassword { password, then_lock, .. } => {
                if password.chars().count() < crate::password::MIN_LOCK_PASSWORD_CHARS {
                    Err(BackendError::new(
                        "鎖定密碼太短",
                        format!("密碼至少要 {} 個字元", crate::password::MIN_LOCK_PASSWORD_CHARS),
                    ))
                } else {
                    match crate::password::generate(password) {
                        Some(secret) => {
                            self.lock_password = Some(secret);
                            self.lock_after_submit = *then_lock;
                            self.save_ui_state();
                            crate::log::log_msg("已設定介面鎖定密碼", crate::log::MsgType::Info);
                            Ok(())
                        }
                        None => Err(BackendError::new("無法設定鎖定密碼", "系統沒有提供亂數，請稍後再試")),
                    }
                }
            }
            // 同 qBittorrent：預設按鈕是「取消」，Enter 不會清掉密碼。
            Dialog::ClearLockPassword => Ok(()),
            // Enter 是預設按鈕：「合併 tracker」設定開著時是「是」。
            Dialog::MergeTrackers(duplicate) => {
                let merge = duplicate.merge_default && !duplicate.private;
                self.answer_merge_trackers(duplicate.clone(), merge);
                Ok(())
            }
            // 同 qBittorrent：預設按鈕是「取消」，Enter 不會讓電腦關機。
            Dialog::AutoActionConfirm { .. } => {
                crate::log::log_msg("已取消下載完成後的動作", crate::log::MsgType::Info);
                self.dialog = self.stashed_dialog.take().map(|d| *d);
                Ok(())
            }
        };
        match result {
            Ok(()) => self.refresh(),
            Err(error) => {
                // 失敗時保留對話框與使用者輸入的內容，讓使用者修正後再試。
                self.dialog = Some(dialog);
                self.report(&error);
            }
        }
        if rss_turned_on_auto {
            // 同 qBittorrent `AutoDownloader::setProcessingEnabled`：開啟時處理所有未讀文章。
            self.rss_process_unread();
        }
    }

    /// 依「解析 peer 的國家」設定載入或釋放資料庫（同 qBittorrent `GeoIPManager::configure`／
    /// `loadDatabase`／`manageDatabaseUpdate`）。`user`：使用者剛在設定裡開啟（下載失敗要顯示訊息）。
    fn geoip_configure(&mut self, user: bool, download: bool) -> Task<Message> {
        if !self.resolve_countries {
            self.geoip = None;
            return Task::none();
        }
        let Some(dir) = self.geoip_dir.clone() else { return Task::none() };
        if self.geoip.is_none() {
            let path = crate::geoip::database_path(&dir);
            if path.exists() {
                match crate::geoip::load_file(&path) {
                    Ok(db) => self.geoip = Some(Arc::new(db)),
                    Err(e) => eprintln!("無法載入 IP 地理位置資料庫（{}）：{e}", path.display()),
                }
            }
        }
        let epoch = self.geoip.as_ref().map(|db| db.build_epoch);
        let stale = epoch.is_none_or(|e| crate::geoip::expired(e, chrono::Utc::now()));
        if !stale || !download || self.geoip_updating {
            return Task::none();
        }
        self.geoip_updating = true;
        Task::perform(crate::geoip::update(dir, epoch), move |r| Message::GeoIpUpdated(r, user))
    }

    fn geoip_updated(
        &mut self,
        result: Result<Option<Arc<crate::geoip::GeoIpDatabase>>, crate::geoip::UpdateError>,
        user: bool,
    ) {
        self.geoip_updating = false;
        match result {
            Ok(Some(db)) if self.resolve_countries => {
                self.geoip = Some(db);
                self.refresh_details();
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("IP 地理位置資料庫：{}", error.detail);
                if user {
                    self.notice = Some(error.message);
                }
            }
        }
    }

    /// 設定對話框送出：「解析 peer 的國家」有改就存起來。
    fn apply_resolve_countries(&mut self, enabled: bool) -> Result<(), BackendError> {
        if enabled == self.resolve_countries {
            return Ok(());
        }
        self.resolve_countries = enabled;
        self.geoip_changed = true;
        let Some(dir) = &self.geoip_dir else { return Ok(()) };
        crate::geoip::save_setting(dir, enabled).map_err(|e| {
            BackendError::new("無法儲存「解析 peer 的國家」設定", "請確認資料夾可以寫入").with_detail(e.to_string())
        })
    }

    fn geoip_after_settings(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.geoip_changed) {
            return Task::none();
        }
        let task = self.geoip_configure(true, true);
        self.refresh_details();
        task
    }

    /// 用資料庫填 peer 的國家；沒開啟時清空（欄位也會隱藏）。mock 模式沒有資料庫，保留範例國家。
    fn resolve_peer_countries(&self, peers: &mut [PeerInfo]) {
        if !self.resolve_countries {
            peers.iter_mut().for_each(|p| p.country.clear());
            return;
        }
        let Some(db) = &self.geoip else { return };
        for peer in peers {
            peer.country = peer.ip.parse().ok().and_then(|ip| db.lookup(ip)).unwrap_or_default();
        }
    }

    fn save_search_widget(&mut self) {
        if let Some(dir) = &self.search_data_dir {
            if let Err(e) = std::fs::write(dir.join("search_widget.txt"), self.search_widget.to_string()) {
                self.notice = Some(format!("無法儲存搜尋分頁的設定：{e}"));
            }
        }
    }

    fn submit_prompt(&mut self, kind: PromptKind, ids: Vec<TorrentId>, value: &str) -> Result<(), BackendError> {
        if matches!(
            kind,
            PromptKind::RssNewFeed | PromptKind::RssNewFolder | PromptKind::RssRename | PromptKind::RssMove
        ) {
            return self.submit_rss_prompt(kind, value);
        }
        if kind.is_limit() {
            let kib: u64 = value.parse().map_err(|_| {
                BackendError::new("速率限制必須是 0 以上的整數", "請輸入數字（單位 KiB/s），0 表示不限制")
            })?;
            let limit = kib.saturating_mul(1024);
            return self.backend.execute(match kind {
                PromptKind::DownloadLimit => Command::SetDownloadLimit { ids, limit },
                PromptKind::UploadLimit => Command::SetUploadLimit { ids, limit },
                PromptKind::GlobalDownloadLimit => Command::SetGlobalDownloadLimit(limit),
                _ => Command::SetGlobalUploadLimit(limit),
            });
        }
        match kind {
            PromptKind::Rename => match ids.into_iter().next() {
                Some(id) => self.backend.execute(Command::Rename { id, name: value.to_string() }),
                None => Ok(()),
            },
            PromptKind::NewCategory => {
                if value.is_empty() {
                    return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
                }
                self.backend.execute(Command::SetCategory { ids, category: value.to_string() })
            }
            PromptKind::AddTag => {
                let tags: Vec<String> =
                    value.split([',', '，']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
                if tags.is_empty() {
                    return Err(BackendError::new("沒有輸入標籤", "請輸入至少一個標籤名稱"));
                }
                self.backend.execute(Command::AddTags { ids, tags })
            }
            PromptKind::CreateTag => {
                // 同 qBittorrent `Tag::isValid`：去掉前後空白、不能是空白、不能有逗號。
                if value.is_empty() {
                    return Err(BackendError::new("標籤名稱不能是空白", "請輸入標籤名稱"));
                }
                if value.contains([',', '，']) {
                    return Err(BackendError::new("標籤名稱不能有逗號", "逗號用來分隔多個標籤，請拿掉逗號再試一次"));
                }
                if self.tags.iter().any(|t| t == value) {
                    return Err(BackendError::new("已經有這個標籤", "請換一個名稱"));
                }
                self.backend.execute(Command::CreateTag(value.to_string()))
            }
            PromptKind::Move => self.backend.execute(Command::Move { ids, save_path: value.to_string() }),
            PromptKind::ExportTorrent => {
                let count = ids.len();
                let result = self.backend.execute(Command::ExportTorrents { ids, folder: value.to_string() });
                if result.is_ok() {
                    self.notice = Some(format!("已匯出 {count} 個 .torrent 檔到「{value}」"));
                }
                result
            }
            _ => Ok(()),
        }
    }
}

/// 由捲動位置算出要畫的列範圍。`viewport_height` 可以用視窗高度當上限（列表一定比視窗矮）。
pub fn visible_range(scroll_y: f32, viewport_height: f32, total: usize) -> std::ops::Range<usize> {
    let first = (scroll_y.max(0.0) / size::ROW_HEIGHT).floor() as usize;
    let count = (viewport_height.max(0.0) / size::ROW_HEIGHT).ceil() as usize + 1;
    let start = first.saturating_sub(OVERSCAN_ROWS).min(total);
    let end = (first + count + OVERSCAN_ROWS).min(total);
    start..end
}

/// 要讓第 `index` 列完整出現在可見範圍內，需要捲到哪個位置；已經看得見就回傳 `None`。
pub fn scroll_target(index: usize, scroll_y: f32, view_height: f32) -> Option<f32> {
    let top = index as f32 * size::ROW_HEIGHT;
    let bottom = top + size::ROW_HEIGHT;
    if top < scroll_y {
        Some(top)
    } else if bottom > scroll_y + view_height {
        Some((bottom - view_height).max(0.0))
    } else {
        None
    }
}

/// 把截圖存成 PNG。
fn save_png(path: &PathBuf, shot: &window::Screenshot) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), shot.size.width, shot.size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&shot.rgba).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::TorrentState;

    fn app(count: usize) -> App {
        let options = Options { mock_count: count, ..Options::default() };
        App::boot(options).0
    }

    fn key(named: Named) -> Message {
        key_with(Key::Named(named), Modifiers::default())
    }

    fn key_with(key: Key, modifiers: Modifiers) -> Message {
        Message::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    fn ctrl(c: &str) -> Message {
        key_with(Key::Character(c.into()), Modifiers::CTRL)
    }

    fn alt(c: &str) -> Message {
        key_with(Key::Character(c.into()), Modifiers::ALT)
    }

    // ───────────────────────────── RSS 分頁 ─────────────────────────────

    #[test]
    fn alt_numbers_switch_pages_only_when_the_rss_reader_is_on() {
        let mut app = app(10);
        assert!(app.rss.settings.show_widget, "mock 模式的範例資料開啟了 RSS 閱讀器");
        let _ = app.update(alt("3"));
        assert_eq!(app.page, Page::Rss);
        let _ = app.update(alt("1"));
        assert_eq!(app.page, Page::Transfers);
        let _ = app.update(Message::Rss(RssMessage::ToggleWidget));
        let _ = app.update(alt("3"));
        assert_eq!(app.page, Page::Transfers, "RSS 閱讀器關閉時沒有 RSS 分頁");
    }

    #[test]
    fn rss_keyboard_moves_through_articles_and_feeds() {
        let mut app = app(10);
        let _ = app.update(alt("3"));
        let unread = app.rss.unread_count();
        assert_eq!(app.rss_page.selection, RssSelection::Unread);
        let _ = app.update(key(Named::ArrowDown));
        let first = app.rss_page.article.clone().expect("選了第一篇");
        let _ = app.update(key(Named::ArrowDown));
        assert_ne!(app.rss_page.article.as_ref(), Some(&first));
        assert_eq!(app.rss.unread_count(), unread - 1, "離開的文章標為已讀");

        // F6 換到 feed 列表，上下鍵換選取的項目。
        let _ = app.update(key(Named::F6));
        assert!(app.rss_page.focus_feeds);
        let _ = app.update(key(Named::Home));
        assert_eq!(app.rss_page.selection, RssSelection::All);
        let _ = app.update(key(Named::ArrowDown));
        let _ = app.update(key(Named::ArrowDown));
        let first_item = app.rss.session.tree_order()[0].0.clone();
        assert_eq!(app.rss_page.selection, RssSelection::Item(first_item));
    }

    #[test]
    fn rss_new_feed_rename_and_delete() {
        let mut app = app(10);
        let _ = app.update(alt("3"));
        let _ = app.update(Message::Rss(RssMessage::NewFeed));
        assert!(matches!(app.dialog, Some(Dialog::Prompt { kind: PromptKind::RssNewFeed, .. })));
        let _ = app.update(Message::DialogValue("https://new.example/rss".into()));
        let _ = app.update(key(Named::Enter));
        assert!(app.dialog.is_none());
        assert_eq!(app.rss_page.selection, RssSelection::Item("https://new.example/rss".into()));

        // 同一個網址不能訂閱兩次：對話框留著，顯示錯誤。
        let _ = app.update(Message::Rss(RssMessage::NewFeed));
        let _ = app.update(Message::DialogValue("https://new.example/rss".into()));
        let _ = app.update(key(Named::Enter));
        assert!(app.dialog.is_some());
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("已經訂閱過")));
        let _ = app.update(key(Named::Escape));

        let _ = app.update(key(Named::F6)); // 焦點到 feed 列表，F2／Delete 作用在選取的 feed
        let _ = app.update(key(Named::F2));
        let _ = app.update(Message::DialogValue("新訂閱".into()));
        let _ = app.update(key(Named::Enter));
        assert_eq!(app.rss_page.selection, RssSelection::Item("新訂閱".into()));

        let _ = app.update(key(Named::Delete));
        assert!(matches!(app.dialog, Some(Dialog::ConfirmRssRemove { .. })), "刪除前確認");
        let _ = app.update(key(Named::Enter));
        assert!(app.rss.session.node("新訂閱").is_none());
        assert_eq!(app.rss_page.selection, RssSelection::Unread);
    }

    #[test]
    fn rss_context_menus_open_from_the_keyboard() {
        let mut app = app(10);
        let _ = app.update(alt("3"));
        // 文章列表有焦點、還沒選文章：Menu 鍵沒有作用。
        let _ = app.update(key(Named::ContextMenu));
        assert!(app.menu.is_none());
        let _ = app.update(key(Named::ArrowDown));
        let _ = app.update(key(Named::ContextMenu));
        // 先查列表的位置（單元測試不會執行 Task，直接送回查到的結果）。
        assert!(app.menu.is_none());
        let _ = app.update(Message::Rss(RssMessage::ListLocated(false, None)));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::RssArticle));
        let _ = app.update(key(Named::Escape));

        // feed 列表：走到「新增訂閱…」按 Enter，開啟新增訂閱對話框。
        let _ = app.update(key(Named::F6));
        let _ = app.update(key_with(Key::Named(Named::F10), Modifiers::SHIFT));
        let _ = app.update(Message::Rss(RssMessage::ListLocated(true, None)));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::RssFeed));
        let list = menu_bar::entries(&app, MenuId::RssFeed);
        let target = list.iter().position(|e| matches!(e, menu_bar::Entry::Action { title: "新增訂閱…", .. })).unwrap();
        for _ in 0..list.len() {
            if app.menu.unwrap().highlight == Some(target) {
                break;
            }
            let _ = app.update(key(Named::ArrowDown));
        }
        let _ = app.update(key(Named::Enter));
        assert!(matches!(app.dialog, Some(Dialog::Prompt { kind: PromptKind::RssNewFeed, .. })));
    }

    fn editor(app: &App) -> &RuleEditor {
        match &app.dialog {
            Some(Dialog::RssDownloader(e)) => e,
            other => panic!("RSS 下載器應該開著，實際是 {other:?}"),
        }
    }

    fn rule_msg(m: RuleMessage) -> Message {
        Message::RuleEditor(m)
    }

    #[test]
    fn rule_editor_adds_edits_and_saves_on_close() {
        let mut app = app(10);
        app.rss.set_rules(Vec::new()).unwrap(); // 拿掉範例規則
        let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
        assert!(editor(&app).rules.is_empty());

        // 新增規則：名稱不能重複。
        let _ = app.update(rule_msg(RuleMessage::Add));
        let _ = app.update(rule_msg(RuleMessage::InlineValue("電影".into())));
        let _ = app.update(key(Named::Enter));
        assert_eq!(editor(&app).current().map(|r| r.name.as_str()), Some("電影"));
        assert_eq!(app.rss.rules.len(), 1, "新增後馬上存檔");
        let _ = app.update(rule_msg(RuleMessage::Add));
        let _ = app.update(rule_msg(RuleMessage::InlineValue("電影".into())));
        let _ = app.update(rule_msg(RuleMessage::InlineSubmit));
        assert!(editor(&app).inline_error.is_some(), "同名");
        let _ = app.update(key(Named::Escape));
        assert!(editor(&app).inline.is_none(), "Esc 先關掉輸入列");

        // 編輯：預覽即時更新，關閉時才存檔。
        let films = "https://films.example/atom".to_string();
        let _ = app.update(rule_msg(RuleMessage::MustContain("sintel".into())));
        let _ = app.update(rule_msg(RuleMessage::ToggleFeed(films.clone(), true)));
        assert_eq!(editor(&app).preview, vec![("開放電影".to_string(), vec!["Sintel.2010.1080p".to_string()])]);
        assert!(app.rss.rules[0].must_contain.is_empty(), "還沒存檔");
        let _ = app.update(rule_msg(RuleMessage::MustContain("(".into())));
        let _ = app.update(rule_msg(RuleMessage::UseRegex(true)));
        assert!(editor(&app).preview.is_empty(), "無效的正規表示式不符合任何文章");
        let _ = app.update(rule_msg(RuleMessage::UseRegex(false)));
        let _ = app.update(rule_msg(RuleMessage::MustContain("sintel".into())));
        let _ = app.update(rule_msg(RuleMessage::IgnoreDays("abc".into())));
        assert_eq!(editor(&app).current().unwrap().ignore_days, 0, "不是數字時不改");

        // 開啟自動下載後關閉對話框：存檔並馬上套用到未讀文章。
        app.rss.settings.auto_download = true;
        let unread = app.rss.unread_count();
        let _ = app.update(key(Named::Escape));
        assert!(app.dialog.is_none());
        assert_eq!(app.rss.rules[0].must_contain, "sintel");
        assert_eq!(app.rss.rules[0].feed_urls, vec![films]);
        assert_eq!(app.rss.unread_count(), unread - 1, "符合的文章被下載並標為已讀");
    }

    #[test]
    fn rule_editor_clone_rename_delete_and_keyboard() {
        let mut app = app(10);
        let mut rule = crate::rss::rule::Rule::new("A");
        rule.previously_matched = vec!["1x1".into()];
        rule.last_match = Some(1);
        app.rss.set_rules(vec![rule]).unwrap();
        let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
        assert_eq!(editor(&app).selected, Some(0), "開啟時選第一條");

        let _ = app.update(rule_msg(RuleMessage::Clone));
        let _ = app.update(rule_msg(RuleMessage::InlineValue("B".into())));
        let _ = app.update(rule_msg(RuleMessage::InlineSubmit));
        let clone = editor(&app).current().unwrap().clone();
        assert_eq!(clone.name, "B");
        assert!(
            !clone.enabled && clone.previously_matched.is_empty() && clone.last_match.is_none(),
            "複製的規則停用並清掉紀錄"
        );

        let _ = app.update(key(Named::ArrowUp));
        assert_eq!(editor(&app).current().unwrap().name, "A");
        let _ = app.update(key(Named::F2));
        let _ = app.update(rule_msg(RuleMessage::InlineValue("C".into())));
        let _ = app.update(key(Named::Enter));
        assert_eq!(editor(&app).rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["B", "C"], "依名稱排序");

        let _ = app.update(rule_msg(RuleMessage::ClearEpisodes));
        let _ = app.update(key(Named::Enter));
        assert!(editor(&app).current().unwrap().previously_matched.is_empty());

        let _ = app.update(rule_msg(RuleMessage::Delete));
        assert_eq!(editor(&app).inline, Some(RuleInline::ConfirmDelete));
        let _ = app.update(key(Named::Enter));
        assert_eq!(editor(&app).rules.len(), 1);
        let _ = app.update(Message::CloseDialog);
        assert_eq!(app.rss.rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["B"]);
    }

    #[test]
    fn rule_editor_is_usable_from_the_keyboard() {
        let mut app = app(10);
        let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
        let first = editor(&app).current().unwrap().clone();
        // 空白鍵：切換規則的啟用。
        let _ = app.update(key(Named::Space));
        assert_eq!(editor(&app).current().unwrap().enabled, !first.enabled);
        // → 換到 feed 清單，空白鍵勾選游標所在的 feed。
        let _ = app.update(key(Named::ArrowRight));
        assert!(editor(&app).focus_feeds);
        let feeds = editor_feeds(&app.rss);
        let _ = app.update(key(Named::ArrowDown));
        let url = feeds[1].1.clone();
        let had = editor(&app).current().unwrap().feed_urls.contains(&url);
        let _ = app.update(key(Named::Space));
        assert_eq!(editor(&app).current().unwrap().feed_urls.contains(&url), !had);
        // ← 回到規則清單；Ctrl+N 新增、Delete 刪除。
        let _ = app.update(key(Named::ArrowLeft));
        assert!(!editor(&app).focus_feeds);
        let _ = app.update(key_with(Key::Character("n".into()), Modifiers::CTRL));
        assert!(matches!(editor(&app).inline, Some(RuleInline::New(_))));
        let _ = app.update(key(Named::Escape));
        let _ = app.update(key(Named::Delete));
        assert_eq!(editor(&app).inline, Some(RuleInline::ConfirmDelete));
    }

    // ───────────────────────────── 搜尋分頁 ─────────────────────────────

    fn search_msg(m: SearchMessage) -> Message {
        Message::Search(m)
    }

    #[test]
    fn search_page_switching_and_results_keyboard() {
        let mut app = app(10);
        assert!(app.search_widget, "mock 模式開啟搜尋分頁");
        let _ = app.update(alt("2"));
        assert_eq!(app.page, Page::Search);
        let job = app.search_page.current().unwrap();
        let visible = job.visible(|s| app.search_engine_name(s));
        assert_eq!(visible.len(), 4, "範例的四筆名稱都包含「ubuntu」與「26.10」（Kubuntu 也包含 ubuntu）");

        // 上下鍵選結果，Enter 下載（磁力連結直接開新增對話框）。
        let _ = app.update(key(Named::End));
        let last = app.search_page.current().unwrap().selected.unwrap();
        assert_eq!(Some(&last), visible.last());
        let _ = app.update(key(Named::Home));
        let first = app.search_page.current().unwrap().selected.unwrap();
        let _ = app.update(key(Named::Enter));
        match &app.dialog {
            Some(Dialog::AddLink(form)) => {
                assert_eq!(form.source, app.search_page.current().unwrap().results[first].file_url)
            }
            other => panic!("應該開啟新增連結對話框，實際是 {other:?}"),
        }
        let _ = app.update(key(Named::Escape));

        // 排序：點同一欄切換方向；篩選：取消「只看名稱」後全部顯示。
        let _ = app.update(search_msg(SearchMessage::SortBy(SearchColumn::Seeders)));
        assert_eq!(app.search_page.current().unwrap().sort, (SearchColumn::Seeders, false));
        let _ = app.update(search_msg(SearchMessage::NamesOnly(false)));
        let _ = app.update(search_msg(SearchMessage::MinSeeds("500".into())));
        assert_eq!(app.search_page.current().unwrap().visible(std::string::ToString::to_string).len(), 2);

        // Ctrl+W 關閉分頁。
        let _ = app.update(key_with(Key::Character("w".into()), Modifiers::CTRL));
        assert!(app.search_page.jobs.is_empty());
    }

    #[test]
    fn search_reports_why_it_cannot_start() {
        let mut app = app(10);
        let _ = app.update(alt("2"));
        let _ = app.update(search_msg(SearchMessage::QueryChanged("  ".into())));
        let _ = app.update(search_msg(SearchMessage::Start));
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("關鍵字")), "沒有關鍵字");
        let _ = app.update(search_msg(SearchMessage::QueryChanged("debian".into())));
        let _ = app.update(search_msg(SearchMessage::Start));
        assert!(app.notice.is_some(), "mock 模式不能執行 Python：說明原因");
        assert_eq!(app.search_page.jobs.len(), 1, "沒有開新的分頁");

        // 外掛對話框：停用外掛後「只用啟用的外掛」沒有外掛可用。
        let _ = app.update(search_msg(SearchMessage::OpenPlugins));
        assert!(matches!(app.dialog, Some(Dialog::SearchPlugins(_))));
        let _ = app.update(key(Named::Space)); // 鍵盤：停用游標所在的外掛
        assert!(app.search_engine.enabled_plugins().is_empty());
        let _ = app.update(search_msg(SearchMessage::TogglePlugin("demo".into(), true)));
        let _ = app.update(search_msg(SearchMessage::TogglePlugin("demo".into(), false)));
        let _ = app.update(key(Named::Escape));
        let _ = app.update(search_msg(SearchMessage::ToggleWidget));
        assert_eq!(app.page, Page::Transfers, "關閉搜尋分頁時回到傳輸");
    }

    #[test]
    fn rss_article_download_opens_the_add_dialog() {
        let mut app = app(10);
        let _ = app.update(alt("3"));
        let _ = app.update(key(Named::ArrowDown));
        let (feed, article) = app.rss_current_article().map(|(f, a)| (f.uid.clone(), a.torrent_url.clone())).unwrap();
        assert!(!feed.is_empty());
        let _ = app.update(key(Named::Enter));
        match &app.dialog {
            Some(Dialog::AddLink(form)) => assert_eq!(form.source, article),
            other => panic!("應該開啟新增連結對話框，實際是 {other:?}"),
        }
    }

    #[test]
    fn rss_settings_are_validated_and_applied() {
        let mut app = app(10);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let change = |c| Message::Rss(RssMessage::Setting(c));
        let _ = app.update(change(RssSettingChange::RefreshInterval("0".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "0 分鐘不行");
        let _ = app.update(change(RssSettingChange::RefreshInterval("15".into())));
        let _ = app.update(change(RssSettingChange::MaxArticles("1".into())));
        let _ = app.update(change(RssSettingChange::ProcessingEnabled(true)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.rss.settings.refresh_interval_min, 15);
        assert!(app.rss.settings.processing_enabled);
        assert!(app.rss.session.feeds().all(|(_, f)| f.articles.len() <= 1), "超過上限的舊文章移除");
    }

    #[test]
    fn alt_mnemonic_opens_menu_and_enter_runs_the_item() {
        let mut app = app(10);
        let _ = app.update(alt("v"));
        assert_eq!(app.menu, Some(MenuState { root: MenuId::View, highlight: Some(0), sub: None }));
        assert!(app.settings.show_toolbar);
        let _ = app.update(key(Named::Enter));
        assert!(!app.settings.show_toolbar, "「工具列」被取消勾選");
        assert!(app.menu.is_none(), "執行後關閉選單");
    }

    #[test]
    fn arrows_skip_separators_and_open_submenus() {
        let mut app = app(10);
        let _ = app.update(alt("v"));
        for _ in 0..5 {
            let _ = app.update(key(Named::ArrowDown));
        }
        // 0–4 是五個勾選項目，5 是分隔線，6 是「主題」子選單。
        assert_eq!(app.menu.unwrap().highlight, Some(6));
        let _ = app.update(key(Named::ArrowRight));
        assert_eq!(app.menu.unwrap().sub, Some((6, Some(0))));
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.menu.unwrap().sub, Some((6, Some(1))));
        // Esc 先關子選單，再關整個選單。
        let _ = app.update(key(Named::Escape));
        assert_eq!(app.menu.unwrap().sub, None);
        let _ = app.update(key(Named::ArrowRight));
        let _ = app.update(key(Named::ArrowDown));
        let _ = app.update(key(Named::Enter));
        assert_eq!(app.settings.theme, ThemePref::Light);
        assert!(app.menu.is_none());
    }

    #[test]
    fn menu_key_opens_the_torrent_menu_for_keyboard_users() {
        let mut app = app(10);
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.selection.len(), 1);

        let _ = app.update(key(Named::ContextMenu));
        let state = app.menu.expect("Menu 鍵開啟右鍵選單");
        assert_eq!(state.root, MenuId::Torrent);
        let list = menu_bar::entries(&app, MenuId::Torrent);
        assert!(state.highlight.is_some_and(|i| list[i].is_focusable()), "停在第一個可以選的項目");

        // 左右鍵不會切到選單列上的選單。
        let _ = app.update(key(Named::ArrowRight));
        let _ = app.update(key(Named::ArrowLeft));
        assert_eq!(app.menu.unwrap().root, MenuId::Torrent);
        let _ = app.update(key(Named::Escape));
        assert!(app.menu.is_none());

        // Shift+F10 也可以；用上下鍵走到「重新命名…」，Enter 開啟對話框。
        let _ = app.update(key_with(Key::Named(Named::F10), Modifiers::SHIFT));
        let rename = list.iter().position(|e| matches!(e, menu_bar::Entry::Action { title: "重新命名…", .. })).unwrap();
        for _ in 0..list.len() {
            if app.menu.unwrap().highlight == Some(rename) {
                break;
            }
            let _ = app.update(key(Named::ArrowDown));
        }
        assert_eq!(app.menu.unwrap().highlight, Some(rename));
        let _ = app.update(key(Named::Enter));
        assert!(app.menu.is_none());
        assert!(app.dialog.is_some(), "開啟重新命名對話框");
    }

    #[test]
    fn menu_key_needs_the_table_focused_and_a_selection() {
        let mut app = app(10);
        let _ = app.update(key(Named::ContextMenu));
        assert!(app.menu.is_none(), "沒有選取的 torrent");
        let _ = app.update(key(Named::ArrowDown));
        let _ = app.update(key(Named::F6));
        assert_ne!(app.focus, FocusArea::Table);
        let _ = app.update(key(Named::ContextMenu));
        assert!(app.menu.is_none(), "焦點不在列表");
    }

    #[test]
    fn left_right_switch_between_menus() {
        let mut app = app(10);
        let _ = app.update(alt("f"));
        let _ = app.update(key(Named::ArrowRight));
        assert_eq!(app.menu.unwrap().root, MenuId::Edit);
        let _ = app.update(key(Named::ArrowLeft));
        let _ = app.update(key(Named::ArrowLeft));
        assert_eq!(app.menu.unwrap().root, MenuId::Help, "從第一個往左繞到最後一個");
        let _ = app.update(key(Named::Escape));
        assert!(app.menu.is_none());
    }

    #[test]
    fn other_shortcuts_are_ignored_while_a_menu_is_open() {
        let mut app = app(10);
        let _ = app.update(alt("e"));
        let _ = app.update(ctrl("a"));
        assert!(app.selection.is_empty(), "選單開著時 Ctrl+A 不作用");
        assert!(app.menu.is_some());
    }

    #[test]
    fn mouse_hover_switches_and_pick_closes() {
        let mut app = app(10);
        let _ = app.update(Message::MenuHover(MenuId::View));
        assert!(app.menu.is_none(), "沒有開著選單時，移過根項目不會開啟");
        let _ = app.update(Message::MenuOpen(MenuId::Edit));
        let _ = app.update(Message::MenuHover(MenuId::View));
        assert_eq!(app.menu.unwrap().root, MenuId::View);
        let _ = app.update(Message::MenuSubOpen(5));
        assert_eq!(app.menu.unwrap().sub, Some((5, None)));
        let _ = app.update(Message::MenuHighlight(0));
        assert_eq!(app.menu.unwrap().sub, None, "移到其他項目時收起子選單");
        let _ = app.update(Message::MenuPick(Box::new(Message::ToggleSidebar)));
        assert!(!app.settings.show_sidebar);
        assert!(app.menu.is_none());
    }

    #[test]
    fn disabled_items_have_no_message() {
        let app = app(10);
        // 沒有選取時，「編輯」選單裡和選取有關的項目都停用，只剩「全選」。
        let list = menu_bar::entries(&app, MenuId::Edit);
        let enabled: Vec<&str> = list
            .iter()
            .filter_map(|e| match e {
                Entry::Action { title, message: Some(_), .. } => Some(*title),
                _ => None,
            })
            .collect();
        assert_eq!(enabled, vec!["全選"]);
    }

    #[test]
    fn settings_dialog_submits_queue_settings() {
        let mut app = app(10);
        let _ = app.update(alt("o"));
        let Some(Dialog::Settings(form)) = app.dialog.clone() else { panic!("Alt+O 開啟設定") };
        let queue = form.queue.expect("假資料後端有佇列");
        assert_eq!(queue.max_downloads, "3");

        let _ = app.update(Message::SettingsQueueLimit(QueueLimit::Downloads, "abc".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some() && app.notice.is_some(), "不是數字時要提示並保留對話框");

        let _ = app.update(Message::SettingsQueueLimit(QueueLimit::Downloads, "8".into()));
        let _ = app.update(Message::SettingsQueueLimit(QueueLimit::Active, "-1".into()));
        let _ = app.update(Message::SettingsQueueEnabled(false));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let saved = app.backend.queue_settings().unwrap();
        assert_eq!(
            saved,
            QueueSettings { enabled: false, max_downloads: Some(8), max_uploads: Some(3), max_active: None }
        );
    }

    #[test]
    fn settings_dialog_saves_peer_protocol() {
        let mut app = app(10);
        assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpOnly), "預設只用 TCP");
        let _ = app.update(alt("o"));
        let _ = app.update(Message::SettingsPeerProtocol(PeerProtocol::TcpAndUtp));
        assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpOnly), "按「完成」才送出");
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpAndUtp));

        let _ = app.update(alt("o"));
        let _ = app.update(Message::SettingsEncryption(EncryptionMode::Require));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.backend.encryption(), Some(EncryptionMode::Require));
    }

    #[test]
    fn limits_parse_like_qbittorrent() {
        assert_eq!(parse_limit("5"), Some(Some(5)));
        assert_eq!(parse_limit(" -1 "), Some(None));
        assert_eq!(parse_limit(""), Some(None));
        assert_eq!(parse_limit("-2"), None);
        assert_eq!(parse_limit("x"), None);
    }

    /// 執行 `preview` 的 future（假資料後端馬上就有結果），模擬 Task::perform 回來的訊息。
    fn load_preview(app: &mut App) -> u64 {
        let _ = app.update(Message::AddLoadFiles);
        let (request, source) = match &app.dialog {
            Some(Dialog::AddLink(form)) => {
                assert_eq!(form.preview, PreviewState::Loading);
                (form.preview_request, AddSource::Url(form.source.clone()))
            }
            other => panic!("要是新增連結對話框：{other:?}"),
        };
        let result =
            tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(app.backend.preview(source));
        let _ = app.update(Message::AddPreviewLoaded(request, result));
        request
    }

    #[test]
    fn choose_files_before_adding() {
        let mut app = app(10);
        let _ = app.update(key_with(Key::Character("o".into()), Modifiers::CTRL | Modifiers::SHIFT));
        let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=影集".into()));
        load_preview(&mut app);
        let Some(Dialog::AddLink(AddForm { preview: PreviewState::Ready { preview, selected }, .. })) =
            app.dialog.clone()
        else {
            panic!("要讀到檔案清單");
        };
        assert_eq!(selected.len(), preview.files.len(), "預設全部勾選");

        // 不要花絮和海報（編號 4、5）。
        let _ = app.update(Message::AddToggleFile(4));
        let _ = app.update(Message::AddToggleFile(5));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "新增成功後關閉對話框：{:?}", app.notice);
        let added = app.torrents.values().find(|t| t.name == "影集").expect("要加進清單").id.clone();
        let files = app.backend.files(&added);
        assert_eq!(files.len(), preview.files.len());
        for f in &files {
            let expected =
                if f.index == 4 || f.index == 5 { DownloadPriority::Ignored } else { DownloadPriority::Normal };
            assert_eq!(f.priority, expected, "{}", f.path);
        }
    }

    #[test]
    fn stale_previews_and_empty_selection() {
        let mut app = app(10);
        let _ = app.update(key_with(Key::Character("o".into()), Modifiers::CTRL | Modifiers::SHIFT));
        let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=甲".into()));
        let _ = app.update(Message::AddLoadFiles);
        let old = match &app.dialog {
            Some(Dialog::AddLink(form)) => form.preview_request,
            _ => unreachable!(),
        };
        // 讀取中改了來源：舊的結果回來時要丟掉。
        let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:def&dn=乙".into()));
        let stale = TorrentPreview { name: "甲".into(), files: vec![] };
        let _ = app.update(Message::AddPreviewLoaded(old, Ok(stale)));
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(form)) if form.preview == PreviewState::NotLoaded));

        // 全不選再按新增：說明原因、保留對話框。
        load_preview(&mut app);
        let _ = app.update(Message::AddSelectAll(false));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some());
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("請")), "{:?}", app.notice);
        // 全選回來就能新增，而且是「全部下載」（不帶 only_files）。
        let _ = app.update(Message::AddSelectAll(true));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn boot_loads_everything_sorted_by_queue_position() {
        let app = app(60);
        assert_eq!(app.torrents.len(), 60);
        assert_eq!(app.order.len(), 60);
        assert_eq!(app.counts.total, 60);
        assert_eq!(app.counts.status[0], 60, "「全部」要等於總數");
        // 有佇列位置的排前面且遞增，沒有的（已完成）排後面。
        let positions: Vec<Option<u32>> = app.order.iter().map(|id| app.torrents[id].queue_position).collect();
        let numbered: Vec<u32> = positions.iter().flatten().copied().collect();
        assert!(numbered.windows(2).all(|w| w[0] < w[1]));
        let first_none = positions.iter().position(Option::is_none).unwrap();
        assert!(positions[first_none..].iter().all(Option::is_none));
    }

    #[test]
    fn default_columns_follow_qbittorrent() {
        let app = app(5);
        assert_eq!(app.columns.len(), 38);
        assert_eq!(app.visible_columns().count(), 14);
    }

    #[test]
    fn status_filter_and_counts_agree() {
        let mut app = app(200);
        for (index, status) in StatusFilter::ALL.iter().enumerate() {
            let _ = app.update(Message::StatusFilterSelected(*status));
            assert_eq!(app.order.len(), app.counts.status[index], "{status:?} 的數量要和篩選結果一致");
        }
    }

    #[test]
    fn category_tag_and_tracker_filters_agree_with_counts() {
        let mut app = app(200);
        for (category, count) in app.counts.categories.clone() {
            let _ = app.update(Message::CategorySelected(Some(category.clone())));
            assert_eq!(app.order.len(), count, "分類 {category}");
        }
        let _ = app.update(Message::CategorySelected(Some(String::new())));
        assert_eq!(app.order.len(), app.counts.uncategorized);
        let _ = app.update(Message::CategorySelected(None));

        for (tag, count) in app.counts.tags.clone() {
            let _ = app.update(Message::TagSelected(Some(tag.clone())));
            assert_eq!(app.order.len(), count, "標籤 {tag}");
        }
        let _ = app.update(Message::TagSelected(Some(String::new())));
        assert_eq!(app.order.len(), app.counts.untagged);
        let _ = app.update(Message::TagSelected(None));

        for (host, count) in app.counts.trackers.clone() {
            let _ = app.update(Message::TrackerSelected(Some(host.clone())));
            assert_eq!(app.order.len(), count, "tracker {host}");
        }
        let _ = app.update(Message::TrackerSelected(Some(String::new())));
        assert_eq!(app.order.len(), app.counts.trackerless);
    }

    #[test]
    fn search_filters_by_name_case_insensitively() {
        let mut app = app(60);
        let _ = app.update(Message::SearchChanged("UBUNTU".into()));
        assert!(!app.order.is_empty());
        assert!(app.order.iter().all(|id| app.torrents[id].name.to_lowercase().contains("ubuntu")));
        let _ = app.update(Message::SearchChanged("紅樓夢".into()));
        assert!(app.order.iter().all(|id| app.torrents[id].name.contains("紅樓夢")));
        // Esc 清除篩選文字。
        let _ = app.update(key(Named::Escape));
        assert_eq!(app.order.len(), 60);
    }

    #[test]
    fn clicking_header_toggles_sort() {
        let mut app = app(60);
        let _ = app.update(Message::Sort(Column::Name));
        assert_eq!(app.sort.column, Column::Name);
        assert!(!app.sort.descending);
        let ascending = app.order.clone();
        let _ = app.update(Message::Sort(Column::Name));
        assert!(app.sort.descending);
        let mut reversed = app.order.clone();
        reversed.reverse();
        assert_eq!(ascending, reversed);
    }

    #[test]
    fn mouse_selection_with_modifiers() {
        let mut app = app(60);
        let (a, b, c) = (app.order[2].clone(), app.order[5].clone(), app.order[8].clone());

        let _ = app.update(Message::RowPressed(a.clone()));
        assert_eq!(app.selected_ids(), vec![a]);

        // Shift：從起點選到這一列。
        app.modifiers = Modifiers::SHIFT;
        let _ = app.update(Message::RowPressed(b));
        assert_eq!(app.selected_ids(), app.order[2..=5].to_vec());

        // Ctrl：切換單一列。
        app.modifiers = Modifiers::CTRL;
        let _ = app.update(Message::RowPressed(c.clone()));
        assert_eq!(app.selection.len(), 5);
        let _ = app.update(Message::RowPressed(c.clone()));
        assert_eq!(app.selection.len(), 4);

        app.modifiers = Modifiers::default();
        let _ = app.update(Message::RowPressed(c.clone()));
        assert_eq!(app.selected_ids(), vec![c]);
    }

    #[test]
    fn right_click_keeps_multi_selection_only_on_selected_rows() {
        let mut app = app(60);
        let _ = app.update(ctrl("a"));
        assert_eq!(app.selection.len(), 60);
        let _ = app.update(Message::RowRightPressed(app.order[3].clone()));
        assert_eq!(app.selection.len(), 60, "在已選取的列上按右鍵要保留多選");

        // 放開 Ctrl（實際執行時 iced 會送 ModifiersChanged）之後再單擊。
        let _ = app.update(Message::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::default())));
        let _ = app.update(Message::RowPressed(app.order[0].clone()));
        let _ = app.update(Message::RowRightPressed(app.order[7].clone()));
        assert_eq!(app.selected_ids(), vec![app.order[7].clone()]);
    }

    #[test]
    fn keyboard_navigation_moves_and_extends_selection() {
        let mut app = app(60);
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.cursor, Some(app.order[0].clone()));
        let _ = app.update(key(Named::ArrowDown));
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.selected_ids(), vec![app.order[2].clone()]);

        let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
        let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
        assert_eq!(app.selected_ids(), app.order[2..=4].to_vec());

        let _ = app.update(key(Named::End));
        assert_eq!(app.cursor, Some(app.order[59].clone()));
        let _ = app.update(key(Named::Home));
        assert_eq!(app.cursor, Some(app.order[0].clone()));
        let _ = app.update(key(Named::ArrowUp));
        assert_eq!(app.cursor, Some(app.order[0].clone()), "已經在第一列時不再往上");
    }

    #[test]
    fn f6_cycles_focus_and_arrows_follow_focus() {
        let mut app = app(60);
        assert_eq!(app.focus, FocusArea::Table);
        let _ = app.update(key(Named::F6));
        assert_eq!(app.focus, FocusArea::Details);
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.active_tab, DetailTab::Trackers);
        let _ = app.update(key(Named::F6));
        assert_eq!(app.focus, FocusArea::Sidebar);
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.filter.status, StatusFilter::Downloading);
        let _ = app.update(key(Named::F6));
        assert_eq!(app.focus, FocusArea::Table);
        let _ = app.update(key_with(Key::Named(Named::F6), Modifiers::SHIFT));
        assert_eq!(app.focus, FocusArea::Sidebar);
    }

    #[test]
    fn shortcuts_start_stop_and_force_start() {
        let mut app = app(60);
        let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
        let _ = app.update(Message::RowPressed(id.clone()));

        let _ = app.update(ctrl("p"));
        assert_eq!(app.torrents[&id].state, TorrentState::StoppedDownloading);
        let _ = app.update(ctrl("s"));
        assert!(!app.torrents[&id].stopped);
        let _ = app.update(ctrl("m"));
        assert_eq!(app.torrents[&id].state, TorrentState::ForcedDownloading);
        // Enter：預設動作，執行中就停止。
        let _ = app.update(key(Named::Enter));
        assert!(app.torrents[&id].stopped);
    }

    #[test]
    fn delete_asks_before_removing() {
        let mut app = app(60);
        let id = app.order[4].clone();
        let _ = app.update(Message::RowPressed(id.clone()));

        let _ = app.update(key(Named::Delete));
        assert_eq!(app.dialog, Some(Dialog::ConfirmRemove { ids: vec![id.clone()], delete_files: false }));
        assert!(app.torrents.contains_key(&id), "確認前不能刪除");

        // Esc 取消。
        let _ = app.update(key(Named::Escape));
        assert!(app.dialog.is_none());
        assert!(app.torrents.contains_key(&id));

        // Shift+Delete 預設勾選「同時刪除檔案」。
        let _ = app.update(key_with(Key::Named(Named::Delete), Modifiers::SHIFT));
        assert_eq!(app.dialog, Some(Dialog::ConfirmRemove { ids: vec![id.clone()], delete_files: true }));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert!(!app.torrents.contains_key(&id));
        assert!(app.selection.is_empty());
        assert_eq!(app.order.len(), 59);
        assert_eq!(app.counts.total, 59);
    }

    #[test]
    fn add_link_dialog_reports_errors_without_losing_input() {
        let mut app = app(10);
        let _ = app.update(key_with(Key::Character("o".into()), Modifiers::CTRL | Modifiers::SHIFT));
        assert!(matches!(app.dialog, Some(Dialog::AddLink(_))));

        let _ = app.update(Message::DialogSource("不是連結".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(form)) if form.source == "不是連結"), "失敗時要保留輸入");
        let notice = app.notice.clone().expect("要顯示錯誤訊息");
        assert!(notice.contains("請"), "訊息要說明怎麼處理：{notice}");

        let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=新的+torrent".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.torrents.len(), 11);
        assert!(app.torrents.values().any(|t| t.name == "新的 torrent"));
    }

    #[test]
    fn prompt_dialogs() {
        let mut app = app(60);
        let id = app.order[0].clone();
        let _ = app.update(Message::RowPressed(id.clone()));

        let _ = app.update(key(Named::F2));
        assert!(matches!(&app.dialog, Some(Dialog::Prompt { kind: PromptKind::Rename, .. })));
        let _ = app.update(Message::DialogValue("改過的名字".into()));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.torrents[&id].name, "改過的名字");

        let _ = app.update(Message::Do(Action::NewCategory));
        let _ = app.update(Message::DialogValue("測試分類".into()));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.torrents[&id].category, "測試分類");
        assert!(app.counts.categories.iter().any(|(c, n)| c == "測試分類" && *n == 1));

        let _ = app.update(Message::Do(Action::AddTag));
        let _ = app.update(Message::DialogValue("甲， 乙,丙".into()));
        let _ = app.update(Message::DialogSubmit);
        for tag in ["甲", "乙", "丙"] {
            assert!(app.torrents[&id].tags.contains(tag));
        }

        let _ = app.update(Message::Do(Action::LimitDownload));
        let _ = app.update(Message::DialogValue("abc".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some() && app.notice.is_some(), "不是數字時要提示並保留對話框");
        let _ = app.update(Message::DialogValue("512".into()));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.torrents[&id].download_limit, 512 * 1024);
    }

    #[test]
    fn details_follow_selection_and_tab() {
        let mut app = app(60);
        assert!(app.current().is_none());
        assert!(app.detail.id.is_none());

        let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
        let _ = app.update(Message::RowPressed(id.clone()));
        assert_eq!(app.detail.id, Some(id.clone()));
        assert!(app.detail.details.is_some());
        assert!(app.detail.files.is_empty(), "不是目前分頁的資料不用取");

        let _ = app.update(Message::TabSelected(DetailTab::Content));
        assert!(!app.detail.files.is_empty());
        let _ = app.update(Message::TabSelected(DetailTab::Peers));
        assert_eq!(
            app.detail.peers.len() as u32,
            app.torrents[&id].seeds_connected + app.torrents[&id].leechers_connected
        );
    }

    #[test]
    fn web_seeds_can_be_added_edited_and_removed() {
        let mut app = app(60);
        let id = app.order[0].clone();
        let _ = app.update(Message::RowPressed(id.clone()));
        let _ = app.update(alt("b"));
        let before: Vec<String> = app.backend.web_seeds(&id).into_iter().map(|s| s.url).collect();

        // 不是 http 網址：不新增，顯示怎麼處理。
        let _ = app.update(Message::WebSeed(WebSeedMessage::Input("ftp://example.org/a".into())));
        let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("http://")), "{:?}", app.notice);
        assert_eq!(app.backend.web_seeds(&id).len(), before.len());

        let _ = app.update(Message::WebSeed(WebSeedMessage::Input(" https://new.example.org/pub/ ".into())));
        let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
        let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
        assert!(urls.contains(&"https://new.example.org/pub/".to_string()), "{urls:?}");
        assert_eq!(app.web_seed_form, WebSeedForm::default(), "送出後清空輸入框");

        // 編輯：換成新網址，舊的不見。
        let _ = app.update(Message::WebSeed(WebSeedMessage::Edit("https://new.example.org/pub/".into())));
        assert_eq!(app.web_seed_form.editing.as_deref(), Some("https://new.example.org/pub/"));
        let _ = app.update(Message::WebSeed(WebSeedMessage::Input("https://other.example.org/".into())));
        let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
        let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
        assert!(urls.contains(&"https://other.example.org/".to_string()));
        assert!(!urls.contains(&"https://new.example.org/pub/".to_string()));

        let _ = app.update(Message::WebSeed(WebSeedMessage::Remove("https://other.example.org/".into())));
        let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
        assert_eq!(urls, before);
    }

    #[test]
    fn creator_dialog_from_tools_menu_and_seeding_after_create() {
        let mut app = app(10);
        let _ = app.update(Message::Creator(CreatorMessage::Open));
        assert!(matches!(app.dialog, Some(Dialog::Creator(_))));
        // 存檔位置跟著來源走，直到使用者自己改。
        let _ = app.update(Message::Creator(CreatorMessage::Path("/data/作品".into())));
        let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
        assert_eq!(form.output, "/data/作品.torrent");
        let _ = app.update(Message::Creator(CreatorMessage::Output("/tmp/x.torrent".into())));
        let _ = app.update(Message::Creator(CreatorMessage::Path("/data/別的".into())));
        let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
        assert_eq!(form.output, "/tmp/x.torrent");
        // 找不到來源：顯示怎麼處理，不開始製作。
        let _ = app.update(Message::Creator(CreatorMessage::Create));
        let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
        assert!(form.job.is_none());
        assert!(matches!(&form.message, Some(Err(e)) if e.contains("找不到")), "{:?}", form.message);

        // 完成後立刻做種：加進 torrent 清單；勾了「不套用分享限制」的三項都是「不限制」。
        let _ = app.update(Message::Creator(CreatorMessage::IgnoreShareLimits(true)));
        let before = app.order.len();
        let created = crate::app::creator::Created {
            output: "/tmp/作品.torrent".into(),
            save_path: "/data".into(),
            piece_count: 3,
            format: librqbit::torrent_creator::TorrentFormat::Hybrid,
        };
        let _ = app.update(Message::Creator(CreatorMessage::Done(Ok(created))));
        let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
        assert!(matches!(&form.message, Some(Ok(m)) if m.contains("3 個 piece")));
        app.refresh();
        assert_eq!(app.order.len(), before + 1);
        let added = app.torrents.values().find(|t| t.name == "作品").expect("新加的 torrent");
        use crate::model::share_limits::Limit;
        assert_eq!(
            (added.share_limits.ratio, added.share_limits.seeding_minutes, added.share_limits.inactive_minutes),
            (Limit::Unlimited, Limit::Unlimited, Limit::Unlimited)
        );
    }

    #[test]
    fn rule_editor_multi_select_export_and_import() {
        let mut app = app(5);
        let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
        let rss = &app.rss;
        if let Some(Dialog::RssDownloader(editor)) = &mut app.dialog {
            editor.rules = ["甲", "乙", "丙"].iter().map(|n| crate::rss::rule::Rule::new(*n)).collect();
            editor.rules.sort_by(|a, b| a.name.cmp(&b.name));
            editor.marked.clear();
            editor.selected = Some(0);
            let _ = rss;
        }
        let editor = |app: &App| match &app.dialog {
            Some(Dialog::RssDownloader(e)) => (**e).clone(),
            _ => panic!("rule editor closed"),
        };
        let _ = app.update(Message::RuleEditor(RuleMessage::StepExtend(true)));
        assert_eq!(editor(&app).selection(), vec![0, 1]);
        let _ = app.update(Message::RuleEditor(RuleMessage::ToggleMark(2)));
        assert_eq!(editor(&app).selection(), vec![0, 1, 2]);
        // 多選時不能改內容。
        let _ = app.update(Message::RuleEditor(RuleMessage::MustContain("x".into())));
        assert!(editor(&app).rules.iter().all(|r| r.must_contain.is_empty()));

        // 匯出選取的三條，刪掉兩條，再匯入回來。
        let file = std::env::temp_dir().join(format!("qbt-rs-rules-{}.json", std::process::id()));
        let _ = app.update(Message::RuleEditor(RuleMessage::IoPath(file.display().to_string())));
        let _ = app.update(Message::RuleEditor(RuleMessage::Export));
        assert!(matches!(&editor(&app).io_message, Some(Ok(m)) if m.contains("3 條")), "{:?}", editor(&app).io_message);
        let _ = app.update(Message::RuleEditor(RuleMessage::Select(0)));
        let _ = app.update(Message::RuleEditor(RuleMessage::StepExtend(true)));
        let _ = app.update(Message::RuleEditor(RuleMessage::Delete));
        let _ = app.update(Message::RuleEditor(RuleMessage::InlineSubmit));
        assert_eq!(editor(&app).rules.len(), 1);
        let _ = app.update(Message::RuleEditor(RuleMessage::Import));
        assert_eq!(editor(&app).rules.len(), 3, "{:?}", editor(&app).io_message);
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn rss_feed_options_dialog() {
        let mut app = app(5);
        let (path, uid) = app.rss.session.feeds().next().map(|(p, f)| (p.to_string(), f.uid.clone())).unwrap();
        app.rss_page.selection = RssSelection::Item(path);
        let _ = app.update(Message::Rss(RssMessage::FeedOptions));
        assert!(matches!(app.dialog, Some(Dialog::RssFeedOptions { .. })));
        let _ = app.update(Message::RssFeedOptionsInterval("abc".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("整數")), "{:?}", app.notice);
        let _ = app.update(Message::Rss(RssMessage::FeedOptions));
        let _ = app.update(Message::RssFeedOptionsInterval("900".into()));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.rss.session.feed(&uid).unwrap().refresh_interval, 900);
    }

    #[test]
    fn search_tabs_and_history_survive_restart() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-search-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app(3);
        assert!(!app.search_page.jobs.is_empty(), "mock 有範例分頁");
        app.search_data_dir = Some(dir.clone());
        let settings =
            crate::search::storage::SearchSettings { store_tabs: true, store_results: true, ..Default::default() };
        app.search_history = vec!["ubuntu".into()];
        app.apply_search_settings(settings).unwrap();
        let pattern = app.search_page.jobs[0].pattern.clone();
        let count = app.search_page.jobs[0].results.len();

        let mut fresh = self::app(3);
        fresh.search_page.jobs.clear();
        fresh.search_data_dir = Some(dir.clone());
        fresh.load_search_state();
        assert_eq!(fresh.search_history, vec!["ubuntu".to_string()]);
        assert_eq!(fresh.search_page.jobs.len(), app.search_page.jobs.len());
        assert_eq!(fresh.search_page.jobs[0].pattern, pattern);
        assert_eq!(fresh.search_page.jobs[0].results.len(), count);
        assert_eq!(fresh.search_page.jobs[0].status, JobStatus::Finished);

        // 關掉「記住分頁」：檔案刪掉，下次不恢復。
        app.apply_search_settings(crate::search::storage::SearchSettings::default()).unwrap();
        let mut again = self::app(3);
        again.search_page.jobs.clear();
        again.search_data_dir = Some(dir.clone());
        again.load_search_state();
        assert!(again.search_page.jobs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_dropdowns_by_keyboard_and_history_pick() {
        let mut app = app(3);
        let before = app.search_page.category.clone();
        let _ = app.update(Message::Search(SearchMessage::CycleCategory(true)));
        assert_ne!(app.search_page.category, before);
        let _ = app.update(Message::Search(SearchMessage::CycleCategory(false)));
        // 空字串與 "all" 都是「所有分類」。
        assert!(matches!(app.search_page.category.as_str(), "" | "all"), "{:?} {before:?}", app.search_page.category);
        let plugins = app.search_page.plugins.clone();
        let _ = app.update(Message::Search(SearchMessage::CyclePlugins(true)));
        assert_ne!(app.search_page.plugins, plugins);
        let _ = app.update(Message::Search(SearchMessage::History("big buck bunny".into())));
        assert_eq!(app.search_page.query, "big buck bunny");
    }

    #[test]
    fn http_sources_tab_with_alt_b() {
        let mut app = app(60);
        // 假資料裡大約四分之一的 torrent 有 HTTP 來源：找一個有的。
        let id = app.order.iter().find(|id| !app.backend.web_seeds(id).is_empty()).expect("要有 HTTP 來源").clone();
        let _ = app.update(Message::RowPressed(id.clone()));
        assert!(app.detail.web_seeds.is_empty(), "不是目前分頁的資料不用取");
        let _ = app.update(alt("b"));
        assert_eq!(app.active_tab, DetailTab::HttpSources);
        assert_eq!(app.detail.web_seeds, app.backend.web_seeds(&id));
        assert_eq!(DetailTab::ALL[3], DetailTab::HttpSources, "順序同 qBittorrent：使用者之後、內容之前");
    }

    #[test]
    fn column_visibility_and_resize() {
        let mut app = app(5);
        let _ = app.update(Message::ToggleColumn(Column::Tracker));
        assert_eq!(app.visible_columns().count(), 15);
        let _ = app.update(Message::ToggleColumn(Column::Name));
        assert!(app.columns.iter().any(|c| c.column == Column::Name && c.visible), "名稱欄不能隱藏");

        let before = app.columns.iter().find(|c| c.column == Column::Size).unwrap().width;
        let _ = app.update(Message::ColumnResizeStart(Column::Size));
        let _ = app.update(Message::PointerMoved(Point::new(500.0, 0.0)));
        let _ = app.update(Message::PointerMoved(Point::new(540.0, 0.0)));
        assert_eq!(app.columns.iter().find(|c| c.column == Column::Size).unwrap().width, before + 40.0);
        let _ = app.update(Message::PointerMoved(Point::new(0.0, 0.0)));
        assert_eq!(app.columns.iter().find(|c| c.column == Column::Size).unwrap().width, size::COLUMN_MIN_WIDTH);
        let _ = app.update(Message::PointerReleased);
        assert!(app.resizing.is_none());
    }

    #[test]
    fn theme_preference() {
        let mut app = app(5);
        assert!(app.is_dark(), "偵測不到系統主題時預設深色");
        let _ = app.update(Message::SystemTheme(iced::theme::Mode::Light));
        assert!(!app.is_dark());
        let _ = app.update(Message::SetTheme(ThemePref::Dark));
        assert!(app.is_dark());
        assert!(app.tokens().is_dark);
        let _ = app.update(Message::SetTheme(ThemePref::Light));
        assert!(!app.is_dark());
    }

    #[test]
    fn reduce_motion_disables_fades() {
        let mut app = app(60);
        let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
        let _ = app.update(Message::RowPressed(id.clone()));
        let _ = app.update(Message::Do(Action::Stop));
        assert!(app.flash.contains_key(&id), "狀態群組改變時要有淡入");
        assert!(app.fade(&id) < 1.0);

        let _ = app.update(Message::SetReduceMotion(true));
        assert!(app.flash.is_empty());
        assert_eq!(app.fade(&id), 1.0);
        let _ = app.update(Message::Do(Action::Start));
        assert!(app.flash.is_empty(), "開啟「減少動態效果」後不再產生動畫");
    }

    #[test]
    fn only_visible_rows_are_rendered() {
        assert_eq!(visible_range(0.0, 280.0, 5_000), 0..17);
        let range = visible_range(28_000.0, 280.0, 5_000);
        assert_eq!(range, 994..1_017);
        assert!(range.len() < 30, "5000 筆也只畫看得見的那幾列");
        assert_eq!(visible_range(0.0, 800.0, 3), 0..3);
        assert_eq!(visible_range(999_999.0, 800.0, 3), 3..3);
        assert_eq!(visible_range(-5.0, 0.0, 0), 0..0);

        let mut app = app(5_000);
        assert!(app.visible_rows().len() < 60);
        let _ = app.update(key(Named::End));
        assert_eq!(app.cursor, Some(app.order[4_999].clone()));
    }

    #[test]
    fn scroll_target_keeps_cursor_visible() {
        assert_eq!(scroll_target(0, 0.0, 280.0), None);
        assert_eq!(scroll_target(9, 0.0, 280.0), None);
        assert_eq!(scroll_target(10, 0.0, 280.0), Some(28.0));
        assert_eq!(scroll_target(2, 280.0, 280.0), Some(56.0));
    }

    #[test]
    fn speed_history_is_bounded() {
        let mut app = app(10);
        for _ in 0..(size::SPEED_HISTORY_SECS + 50) {
            app.push_speed_sample();
        }
        assert_eq!(app.speed_history.len(), size::SPEED_HISTORY_SECS);
    }

    #[test]
    fn boot_opens_the_main_window_without_tray_in_tests() {
        let app = app(3);
        assert!(app.window.is_some(), "daemon 模式要自己開主視窗");
        assert!(!app.tray_enabled, "Options::default()（測試）不啟動通知區域圖示");
        assert!(!app.tray_available());
        assert!(app.settings.close_to_tray, "同 qBittorrent，預設關閉視窗縮到通知區域");
    }

    #[test]
    fn tray_toggle_closes_and_reopens_the_window() {
        let mut app = app(3);
        let first = app.window.unwrap();
        app.menu = Some(MenuState::new(MenuId::File));
        let _ = app.on_tray(TrayEvent::ToggleWindow);
        assert_eq!(app.window, None, "縮到通知區域＝關掉視窗");
        assert!(app.menu.is_none(), "關掉視窗時收起選單");
        let _ = app.on_tray(TrayEvent::ToggleWindow);
        let second = app.window.expect("再點一次要開新視窗");
        assert_ne!(first, second);
        // 舊視窗的關閉事件晚到，不會把新視窗當成已關閉。
        let _ = app.update(Message::WindowClosed(first));
        assert_eq!(app.window, Some(second));
    }

    #[test]
    fn tray_dialog_items_bring_the_window_back() {
        let mut app = app(3);
        let _ = app.on_tray(TrayEvent::ToggleWindow);
        assert!(app.window.is_none());
        let _ = app.on_tray(TrayEvent::AddLink);
        assert!(app.window.is_some());
        assert!(matches!(app.dialog, Some(Dialog::AddLink(_))));
    }

    #[test]
    fn tray_start_and_stop_all() {
        let mut app = app(30);
        let _ = app.on_tray(TrayEvent::StopAll);
        assert!(app.torrents.values().all(|t| t.stopped), "全部停止");
        let _ = app.on_tray(TrayEvent::StartAll);
        assert!(app.torrents.values().all(|t| !t.stopped), "全部開始");
    }

    #[test]
    fn tray_alt_speed_follows_the_session() {
        let mut app = app(3);
        let before = app.session.alt_speed_enabled;
        let _ = app.on_tray(TrayEvent::ToggleAltSpeed);
        assert_eq!(app.session.alt_speed_enabled, !before);
    }

    #[test]
    fn peer_countries_follow_the_setting_and_database() {
        use crate::geoip::database::writer::{build, v4};
        let peer = |ip: &str| PeerInfo {
            country: "ZZ".into(),
            ip: ip.into(),
            port: 6881,
            connection: "BT".into(),
            flags: String::new(),
            flags_description: String::new(),
            client: String::new(),
            peer_id_client: String::new(),
            progress: None,
            download_rate: 0,
            upload_rate: 0,
            total_downloaded: 0,
            total_uploaded: 0,
            relevance: None,
        };
        let mut app = app(5);
        assert!(app.resolve_countries, "mock 模式顯示範例國家");
        // 沒有資料庫（mock）：保留後端給的國家。
        let mut peers = vec![peer("61.216.1.1")];
        app.resolve_peer_countries(&mut peers);
        assert_eq!(peers[0].country, "ZZ");

        // 資料夾裡有這個月的資料庫：開啟設定時直接讀檔，不下載。
        let dir = std::env::temp_dir().join(format!("qbt-rs-app-geoip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let raw = build(&[(v4([61, 216, 0, 0]), 112, "TW")], 24, chrono::Utc::now().timestamp() as u64);
        std::fs::create_dir_all(dir.join("GeoDB")).unwrap();
        std::fs::write(crate::geoip::database_path(&dir), raw).unwrap();
        app.geoip_dir = Some(dir.clone());
        app.resolve_countries = false;
        let _ = app.update(alt("o"));
        let _ = app.update(Message::SettingsResolveCountries(true));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert!(app.resolve_countries);
        assert!(app.geoip.is_some(), "讀到資料夾裡的資料庫");
        assert!(!app.geoip_updating, "資料庫是這個月的，不用下載");
        assert!(crate::geoip::load_setting(&dir), "設定要存起來");
        let mut peers = vec![peer("61.216.1.1"), peer("::ffff:61.216.9.9"), peer("192.168.1.2"), peer("not an ip")];
        app.resolve_peer_countries(&mut peers);
        let countries: Vec<&str> = peers.iter().map(|p| p.country.as_str()).collect();
        assert_eq!(countries, ["TW", "TW", "", ""]);

        // 關閉：釋放資料庫、清空國家。
        let _ = app.update(alt("o"));
        let _ = app.update(Message::SettingsResolveCountries(false));
        let _ = app.update(Message::DialogSubmit);
        assert!(!app.resolve_countries && app.geoip.is_none());
        assert!(!crate::geoip::load_setting(&dir));
        app.resolve_peer_countries(&mut peers);
        assert!(peers.iter().all(|p| p.country.is_empty()));

        // 下載失敗：使用者剛開啟時要顯示說明。
        app.notice = None;
        let error = crate::geoip::UpdateError { message: "無法下載".into(), detail: "x".into() };
        app.geoip_updating = true;
        let _ = app.update(Message::GeoIpUpdated(Err(error.clone()), true));
        assert!(!app.geoip_updating);
        assert_eq!(app.notice.as_deref(), Some("無法下載"));
        app.notice = None;
        let _ = app.update(Message::GeoIpUpdated(Err(error), false));
        assert!(app.notice.is_none(), "背景更新失敗只寫記錄");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn share_limits_dialog_and_super_seeding_menu() {
        use crate::model::share_limits::{Limit, ShareLimitAction};
        use crate::ui::menu_bar::{entries, Entry};
        let mut app = app(30);
        let find = |app: &App, title: &str| {
            entries(app, MenuId::Torrent).into_iter().find_map(|e| match e {
                Entry::Action { title: t, checked, message, .. } if t == title => Some((checked, message)),
                _ => None,
            })
        };
        // 超級做種模式：只有選取的全部都下載完才顯示（同 qBittorrent）。
        let todo = app.order.iter().find(|id| app.torrents[*id].progress < 1.0).unwrap().clone();
        let _ = app.update(Message::RowPressed(todo));
        assert!(find(&app, "超級做種模式").is_none());
        let done = app
            .order
            .iter()
            .find(|id| app.torrents[*id].progress >= 1.0 && app.torrents[*id].has_metadata)
            .unwrap()
            .clone();
        let _ = app.update(Message::RowPressed(done.clone()));
        let (checked, message) = find(&app, "超級做種模式").expect("下載完的要有這一項");
        assert_eq!(checked, Some(false));
        let _ = app.update(message.unwrap());
        app.refresh();
        assert!(app.torrents[&done].super_seeding);

        // 分享限制：輸入數值就改成「設定為」；數值不對時對話框留著。
        let (_, message) = find(&app, "分享限制…").unwrap();
        let _ = app.update(message.unwrap());
        assert!(matches!(app.dialog, Some(Dialog::ShareLimits { .. })));
        let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "abc".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::ShareLimits { .. })), "數值不對時保留對話框");
        let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "3.5".into()));
        let _ = app.update(Message::ShareLimitAction(ShareLimitAction::EnableSuperSeeding));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        let t = &app.torrents[&done];
        assert_eq!(t.share_limits.ratio, Limit::Set(3.5));
        assert_eq!(t.share_limits.action, ShareLimitAction::EnableSuperSeeding);
        assert_eq!(t.ratio_limit, Some(3.5), "分享率上限欄顯示生效的值");

        // 設定頁的做種限制：送出後全域設定改變。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::ShareLimitValue(ShareLimitKind::SeedingTime, "90".into()));
        let _ = app.update(Message::SettingsUploadSlots(true, "-1".into()));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(app.backend.global_share_limits().unwrap().seeding_minutes, Limit::Set(90));
        assert_eq!(
            app.backend.upload_slots(),
            Some(crate::backend::UploadSlots { global: Some(20), per_torrent: None })
        );
    }

    #[test]
    fn tag_menu_follows_qbittorrent() {
        use crate::ui::menu_bar::{entries, Entry};
        let mut app = app(60);
        let actions = |app: &App| -> Vec<(String, bool)> {
            entries(app, MenuId::Tag)
                .into_iter()
                .filter_map(|e| match e {
                    Entry::Action { title, message, .. } => Some((title.to_string(), message.is_some())),
                    _ => None,
                })
                .collect()
        };
        let titles = |app: &App| actions(app).into_iter().map(|(t, _)| t).collect::<Vec<_>>();

        // 「全部」不是真的標籤：沒有「移除標籤」。
        let _ = app.update(Message::TagSelected(None));
        assert_eq!(
            titles(&app),
            ["新增標籤…", "移除未使用的標籤", "開始 torrent", "強制開始 torrent", "停止 torrent", "移除 torrent…"]
        );
        let tag = app.counts.tags.iter().find(|(_, n)| *n > 0).unwrap().0.clone();
        let _ = app.update(Message::TagSelected(Some(tag.clone())));
        assert!(titles(&app).contains(&"移除標籤".to_string()));
        // 側欄有焦點、最後點的是標籤：Menu 鍵開標籤的選單；點了分類就開分類的。
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Tag));
        app.menu = None;
        let _ = app.update(Message::CategorySelected(None));
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Category));
        app.menu = None;
        let _ = app.update(Message::TagSelected(Some(tag.clone())));

        // 新增標籤：空白、逗號、已經有的名稱都不行，對話框留著。
        let _ = app.update(Message::Tag(TagCommand::Add));
        assert!(matches!(&app.dialog, Some(Dialog::Prompt { kind: PromptKind::CreateTag, ids, .. }) if ids.is_empty()));
        for bad in ["  ", "甲,乙", "甲，乙", tag.as_str()] {
            let _ = app.update(Message::DialogValue(bad.into()));
            let _ = app.update(Message::DialogSubmit);
            assert!(matches!(app.dialog, Some(Dialog::Prompt { .. })), "「{bad}」不能當標籤名稱");
        }
        let _ = app.update(Message::DialogValue("  沒用到的標籤 ".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert!(app.tags.contains(&"沒用到的標籤".to_string()), "前後空白會去掉");
        assert!(app.counts.tags.iter().any(|(t, n)| t == "沒用到的標籤" && *n == 0));

        // 移除標籤：所有 torrent 都拿掉，篩選回到「全部」。
        let _ = app.update(Message::Tag(TagCommand::Remove));
        assert!(!app.tags.contains(&tag));
        assert!(app.torrents.values().all(|t| !t.tags.contains(&tag)));
        assert_eq!(app.filter.tag, None);
        assert_eq!(app.notice.as_deref(), Some(format!("已移除標籤「{tag}」").as_str()));

        // 移除未使用的標籤：只有數量是 0 的；沒有未使用的時候選單項目停用。
        let used: Vec<String> = app.counts.tags.iter().filter(|(_, n)| *n > 0).map(|(t, _)| t.clone()).collect();
        let _ = app.update(Message::Tag(TagCommand::RemoveUnused));
        assert!(!app.tags.contains(&"沒用到的標籤".to_string()));
        assert!(used.iter().all(|t| app.tags.contains(t)));
        assert!(actions(&app).contains(&("移除未使用的標籤".to_string(), false)));

        // 最後四項對列表上看得到的 torrent：選一個標籤再停止，只停那些。
        let tag = used[0].clone();
        let _ = app.update(Message::TagSelected(Some(tag.clone())));
        let _ = app.update(Message::Tag(TagCommand::StopTorrents));
        assert!(app.torrents.values().filter(|t| t.tags.contains(&tag)).all(|t| t.stopped));
        let _ = app.update(Message::Tag(TagCommand::RemoveTorrents));
        assert!(
            matches!(&app.dialog, Some(Dialog::ConfirmRemove { ids, delete_files: false }) if ids.len() == app.order.len())
        );
    }

    #[test]
    fn category_menu_and_dialog_follow_qbittorrent() {
        use crate::model::share_limits::{Limit, ShareLimits};
        use crate::ui::menu_bar::{entries, Entry};
        let mut app = app(60);
        let titles = |app: &App| -> Vec<String> {
            entries(app, MenuId::Category)
                .into_iter()
                .filter_map(|e| match e {
                    Entry::Action { title, .. } => Some(title.to_string()),
                    _ => None,
                })
                .collect()
        };
        // 「全部」不是真的分類：沒有新增子分類、編輯、移除。
        let _ = app.update(Message::CategorySelected(None));
        assert!(!titles(&app).contains(&"編輯分類…".to_string()));
        let _ = app.update(Message::CategorySelected(Some("Linux".into())));
        assert!(titles(&app).iter().any(|t| t == "新增子分類…"));
        // 側欄有焦點時 Menu 鍵開分類的選單。
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Category));
        app.menu = None;

        // 新增子分類：預先填「Linux/新分類」；名稱不對或已經有了，對話框留著。
        let _ = app.update(Message::Category(CategoryCommand::AddSubcategory));
        assert!(matches!(&app.dialog, Some(Dialog::Category { name, editing: false, .. }) if name == "Linux/新分類"));
        let _ = app.update(Message::CategoryName("/壞名稱".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Category { .. })), "名稱不能用 / 開頭");
        let _ = app.update(Message::CategoryName("Linux/桌面版".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Category { .. })), "已經有的分類不能再新增");
        let _ = app.update(Message::CategoryName("Linux/新的".into()));
        let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "0.25".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        assert!(app.categories.contains(&"Linux/新的".to_string()));
        assert_eq!(app.backend.category_share_limits().unwrap()["Linux/新的"].ratio, Limit::Set(0.25));

        // 編輯 Linux：分享率上限 5，Linux 與子分類裡沒有自己設定的 torrent 都用這個值。
        let _ = app.update(Message::CategorySelected(Some("Linux".into())));
        let _ = app.update(Message::Category(CategoryCommand::Edit));
        assert!(matches!(&app.dialog, Some(Dialog::Category { name, editing: true, .. }) if name == "Linux"));
        let _ = app.update(Message::CategoryName("改名".into()));
        assert!(matches!(&app.dialog, Some(Dialog::Category { name, .. }) if name == "Linux"), "編輯時名稱不能改");
        let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "5".into()));
        let _ = app.update(Message::DialogSubmit);
        app.refresh();
        let inside: Vec<_> = app
            .torrents
            .values()
            .filter(|t| {
                (t.category == "Linux" || t.category.starts_with("Linux/")) && t.share_limits == ShareLimits::default()
            })
            .collect();
        assert!(!inside.is_empty());
        assert!(
            inside.iter().all(|t| t.ratio_limit == Some(5.0)),
            "{:?}",
            inside.iter().map(|t| t.ratio_limit).collect::<Vec<_>>()
        );

        // 移除分類：torrent 改到父分類。
        let in_child: Vec<TorrentId> =
            app.torrents.values().filter(|t| t.category == "Linux/桌面版").map(|t| t.id.clone()).collect();
        let _ = app.update(Message::CategorySelected(Some("Linux/桌面版".into())));
        let _ = app.update(Message::Category(CategoryCommand::Remove));
        app.refresh();
        assert!(!app.categories.contains(&"Linux/桌面版".to_string()));
        assert!(in_child.iter().all(|id| app.torrents[id].category == "Linux"));
        // 移除未使用的分類：剛建立、沒有 torrent 的「Linux/新的」會被刪掉。
        let _ = app.update(Message::Category(CategoryCommand::RemoveUnused));
        app.refresh();
        assert!(!app.categories.contains(&"Linux/新的".to_string()));
        assert!(app.categories.contains(&"Linux".to_string()));
    }

    #[test]
    fn settings_pages_and_connection_settings() {
        let mut app = app(10);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let page = |app: &App| match &app.dialog {
            Some(Dialog::Settings(form)) => form.page,
            _ => panic!("設定對話框關掉了"),
        };
        assert_eq!(page(&app), SettingsPage::Behavior);
        // Ctrl+Tab／Ctrl+Shift+Tab 換頁（循環）。
        let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL));
        assert_eq!(page(&app), SettingsPage::Downloads, "同 qBittorrent：行為之後是下載");
        let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL | Modifiers::SHIFT));
        let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL | Modifiers::SHIFT));
        assert_eq!(page(&app), SettingsPage::Advanced);

        // 「隨機」給 1024～65535 的埠。
        let _ = app.update(Message::SettingsConnection(ConnectionChange::RandomPort));
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        let port: u16 = form.connection.as_ref().unwrap().port.parse().unwrap();
        assert!(port >= 1024);
        // 不正確的值：對話框留著。
        let _ = app.update(Message::SettingsConnection(ConnectionChange::Port("70000".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "埠超過 65535");
        let _ = app.update(Message::SettingsConnection(ConnectionChange::Port("6881".into())));
        let _ = app.update(Message::SettingsConnection(ConnectionChange::MaxChecking("0".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "同時檢查至少 1 個");
        let _ = app.update(Message::SettingsConnection(ConnectionChange::MaxChecking("2".into())));
        let _ = app.update(Message::SettingsConnection(ConnectionChange::Pex(false)));
        let _ = app.update(Message::SettingsConnection(ConnectionChange::PortForwarding(false)));
        let _ = app.update(Message::SettingsConnectionLimits(false, "abc".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "連線數上限要是整數");
        let _ = app.update(Message::SettingsConnectionLimits(false, "-1".into()));
        let _ = app.update(Message::SettingsConnectionLimits(true, "40".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.backend.connection_limits(), Some(ConnectionLimits { global: None, per_torrent: Some(40) }));

        let saved = app.backend.connection_settings().unwrap();
        assert_eq!(
            saved,
            ConnectionSettings {
                port: Some(6881),
                port_forwarding: false,
                dht: true,
                pex: false,
                lsd: true,
                max_checking: 2,
                ..ConnectionSettings::default()
            }
        );

        // Proxy：選了類型就要有主機與正確的連接埠。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let proxy = |c: ProxyChange| Message::SettingsConnection(ConnectionChange::Proxy(c));
        let _ = app.update(proxy(ProxyChange::Kind(ProxyKind::Http)));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "沒有主機");
        let _ = app.update(proxy(ProxyChange::Host(" proxy.example ".into())));
        let _ = app.update(proxy(ProxyChange::Port("0".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "連接埠 0");
        let _ = app.update(proxy(ProxyChange::Port("3128".into())));
        let _ = app.update(proxy(ProxyChange::Rss(true)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let saved = app.backend.connection_settings().unwrap().proxy;
        assert_eq!(saved.url().as_deref(), Some("http://proxy.example:3128"));
        assert_eq!(saved.rss_url().as_deref(), Some("http://proxy.example:3128"));
        assert_eq!(saved.general_url(), None);
    }

    #[test]
    fn ui_settings_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("qbt-ui-restart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app(5);
        app.ui_state_dir = Some(dir.clone());
        app.restore_ui_state(None, None, None);
        let _ = app.update(Message::Tick);
        assert!(!dir.join("ui.json").exists(), "沒有改變：不寫檔");

        let _ = app.update(Message::SetTheme(ThemePref::Dark));
        let _ = app.update(Message::ToggleToolbar);
        let _ = app.update(Message::SetUnits(UnitSystem::Decimal));
        let _ = app.update(Message::Log(LogMessage::Toggle));
        let _ = app.update(Message::TabSelected(DetailTab::Trackers));
        app.columns.iter_mut().find(|c| c.column == Column::Size).unwrap().width = 150.0;
        app.sort = SortSpec { column: Column::Ratio, descending: true, ..app.sort };
        app.details_ratio = 0.45;
        let _ = app.update(Message::Tick);
        assert!(dir.join("ui.json").exists(), "每秒檢查，有變就寫");

        // 「重新啟動」：新的 App 讀回來。
        let mut again = app_with_dir(&dir, None);
        assert_eq!(again.settings.theme, ThemePref::Dark);
        assert!(!again.settings.show_toolbar);
        assert_eq!(again.settings.units, UnitSystem::Decimal);
        assert!(again.log_page.enabled);
        assert_eq!(again.active_tab, DetailTab::Trackers);
        assert_eq!(again.columns.iter().find(|c| c.column == Column::Size).unwrap().width, 150.0);
        assert_eq!((again.sort.column, again.sort.descending), (Column::Ratio, true));
        assert_eq!(again.details_ratio, 0.45);

        // 結束前也會保存。
        let _ = again.update(Message::ToggleToolbar);
        let _ = again.update(Message::Exit);
        assert!(app_with_dir(&dir, None).settings.show_toolbar);
        // 命令列指定的主題優先。
        assert_eq!(app_with_dir(&dir, Some(ThemePref::Light)).settings.theme, ThemePref::Light);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exit_stops_the_engine_once() {
        let mut app = app(5);
        app.window = Some(window::Id::unique());
        // 關視窗、在背景停止引擎（停好才送 ExitNow），兩件事。
        let first = app.exit();
        assert!(first.units() >= 2, "關閉視窗＋停止引擎");
        assert!(app.exiting && app.window.is_none());
        // 視窗關掉的事件、再按一次「結束」：不會再停一次引擎。
        assert_eq!(app.exit().units(), 0);
        let _ = app.update(Message::WindowClosed(window::Id::unique()));
        assert_eq!(app.exit().units(), 0);
    }

    fn app_with_dir(dir: &std::path::Path, theme: Option<ThemePref>) -> App {
        let mut app = app(5);
        app.ui_state_dir = Some(dir.to_path_buf());
        app.restore_ui_state(theme, None, None);
        app
    }

    #[test]
    fn execution_log_page() {
        let mut app = app(5);
        // 預設關閉（同 qBittorrent）：Alt+4 沒有作用，「檢視 → 執行紀錄」的類型選項停用。
        let _ = app.update(key_with(Key::Character("4".into()), Modifiers::ALT));
        assert_eq!(app.page, Page::Transfers);
        let view = menu_bar::entries(&app, MenuId::View);
        let Some(Entry::Submenu { entries: log_menu, .. }) =
            view.iter().find(|e| matches!(e, Entry::Submenu { title: "執行紀錄", .. }))
        else {
            panic!("檢視選單要有「執行紀錄」")
        };
        assert!(log_menu.iter().skip(2).all(|e| matches!(e, Entry::Action { message: None, .. })));

        let _ = app.update(Message::Log(LogMessage::Toggle));
        let _ = app.update(key_with(Key::Character("4".into()), Modifiers::ALT));
        assert_eq!(app.page, Page::Log);
        crate::log::log_msg("執行紀錄測試：警告", crate::log::MsgType::Warning);
        crate::log::add_peer("192.0.2.200", true, "IP 過濾（連入）");
        app.refresh();
        let mine = |app: &App| app.log_page.rows().into_iter().filter(|r| r.text.starts_with("執行紀錄測試")).count();
        assert_eq!(mine(&app), 1, "輪詢時取得新的紀錄");
        // 最新的在最上面（紀錄是全域的，同時執行的其他測試也會寫，所以只檢查順序）。
        let ids: Vec<u64> = app.log_page.rows().iter().map(|r| r.id).collect();
        assert!(ids.windows(2).all(|w| w[0] > w[1]), "最新的在最上面");

        // 篩選掉警告。
        let _ = app.update(Message::Log(LogMessage::ToggleType(crate::log::MsgType::Warning)));
        assert_eq!(mine(&app), 0);
        let _ = app.update(Message::Log(LogMessage::ToggleType(crate::log::MsgType::Warning)));

        // 鍵盤選取，Menu 鍵開選單，有選取時才有「複製」。
        let _ = app.update(key(Named::Home));
        assert_eq!(app.log_page.selection.len(), 1);
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Log));
        assert!(menu_bar::entries(&app, MenuId::Log).iter().any(|e| matches!(e, Entry::Action { title: "複製", .. })));
        let _ = app.update(key(Named::Escape));

        // 封鎖的 IP 分頁（→ 鍵），再清除：只清畫面上的，紀錄本身還在。
        let _ = app.update(key(Named::ArrowRight));
        assert_eq!(app.log_page.tab, LogTab::Blocked);
        assert!(app.log_page.selection.is_empty(), "換分頁清掉選取");
        assert!(app.log_page.rows().iter().any(|r| r.text == "192.0.2.200 被擋下了，原因：IP 過濾（連入）。"));
        let _ = app.update(Message::Log(LogMessage::Clear));
        assert!(app.log_page.rows().is_empty());
        assert!(crate::log::peers(None).iter().any(|p| p.ip == "192.0.2.200"));

        // 關閉分頁：回到傳輸。
        let _ = app.update(Message::Log(LogMessage::Toggle));
        assert_eq!(app.page, Page::Transfers);
    }

    #[test]
    fn on_downloads_done() {
        use crate::power::{AutoAction, CONFIRM_SECONDS, RAN};
        let mut app = app(5);
        // 選單：「工具 → 下載完成後」，預設不做任何事。
        let tools = menu_bar::entries(&app, MenuId::Tools);
        let Some(Entry::Submenu { entries, .. }) =
            tools.iter().find(|e| matches!(e, Entry::Submenu { title: "下載完成後", .. }))
        else {
            panic!("工具選單要有「下載完成後」")
        };
        assert!(matches!(entries[0], Entry::Action { checked: Some(true), .. }));

        // 不做任何事：全部完成也不會跳出確認。
        app.all_finished = true;
        let _ = app.auto_action_tick();
        assert!(app.dialog.is_none());

        // 關機：先確認；原本開著的對話框先收起來，Enter（預設是取消）就放回去。
        let _ = app.update(Message::SetAutoAction(AutoAction::Shutdown));
        let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
        app.all_finished = true;
        let _ = app.auto_action_tick();
        assert!(matches!(
            app.dialog,
            Some(Dialog::AutoActionConfirm { action: AutoAction::Shutdown, remaining: CONFIRM_SECONDS, .. })
        ));
        let _ = app.update(key(Named::Enter));
        assert!(matches!(app.dialog, Some(Dialog::About)), "Enter 是取消，原本的對話框放回來");
        assert_eq!(app.auto_action, AutoAction::Shutdown, "取消不會改設定");

        // 倒數結束：執行（測試時只記下來，不會真的關機），而且設定改回不做任何事。
        app.all_finished = true;
        let _ = app.auto_action_tick();
        for _ in 0..CONFIRM_SECONDS {
            let _ = app.auto_action_tick();
        }
        // 先在背景把下載進度寫進磁碟（backend.flush），寫完才送這個訊息、真的執行。
        let _ = app.update(Message::RunAutoAction(AutoAction::Shutdown));
        assert!(RAN.lock().unwrap().contains(&AutoAction::Shutdown));
        assert_eq!(app.auto_action, AutoAction::Disabled, "電腦的動作做完一次就關掉");
        assert!(app.dialog.is_none());

        // 結束：可以勾「不要再顯示」，之後直接結束（不再確認）。
        let _ = app.update(Message::SetAutoAction(AutoAction::Exit));
        app.all_finished = true;
        let _ = app.auto_action_tick();
        let _ = app.update(Message::AutoActionDontShow(true));
        let _ = app.update(Message::AutoActionNow);
        assert!(app.dont_confirm_auto_exit);
        assert_eq!(app.auto_action, AutoAction::Exit, "「結束」會保留");
        app.all_finished = true;
        let _ = app.auto_action_tick();
        assert!(app.dialog.is_none(), "不再確認");

        // 預覽（--dialog auto-confirm，截圖用）：不倒數，按「立即關機」也只是關掉對話框。
        let ran = RAN.lock().unwrap().len();
        app.dialog = Some(Dialog::AutoActionConfirm {
            action: AutoAction::Shutdown,
            remaining: CONFIRM_SECONDS,
            dont_show_again: false,
            preview: true,
        });
        for _ in 0..CONFIRM_SECONDS + 2 {
            let _ = app.auto_action_tick();
        }
        assert!(matches!(app.dialog, Some(Dialog::AutoActionConfirm { remaining: CONFIRM_SECONDS, .. })));
        let _ = app.update(Message::AutoActionNow);
        assert!(app.dialog.is_none());
        assert_eq!(RAN.lock().unwrap().len(), ran, "預覽不會執行");
    }

    #[test]
    fn statistics_dialog() {
        let mut app = app(5);
        assert!(menu_bar::entries(&app, MenuId::View)
            .iter()
            .any(|e| matches!(e, Entry::Action { title: "統計…", message: Some(_), .. })));
        let _ = app.update(key_with(Key::Character("i".into()), Modifiers::CTRL));
        assert!(matches!(app.dialog, Some(Dialog::Statistics)));
        let s = app.backend.statistics().unwrap();
        assert!(s.all_time_upload > 0 && s.connected_peers > 0, "mock 有示範值");
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "Enter 關閉");
    }

    #[test]
    fn torrent_options_dialog_applies_only_changes() {
        let mut app = app(10);
        let ids: Vec<TorrentId> =
            app.order.iter().filter(|id| !app.torrents[*id].is_private).take(2).cloned().collect();
        // 兩個不同的上傳限制、一個有依順序下載：這兩欄不一致。
        app.backend.execute(Command::SetUploadLimit { ids: vec![ids[0].clone()], limit: 100 * 1024 }).unwrap();
        app.backend.execute(Command::SetSequential { ids: vec![ids[0].clone()], enabled: true }).unwrap();
        app.refresh();
        let before: Vec<TorrentSnapshot> = ids.iter().map(|id| app.torrents[id].clone()).collect();
        let _ = app.open_torrent_options(ids.clone());
        let Some(Dialog::TorrentOptions(form)) = &app.dialog else { panic!() };
        assert_eq!(form.current.upload_limit, "", "不一致的留空");
        assert_eq!(form.current.sequential, None);
        assert_eq!(form.current.download_limit, "0");

        // 改下載限制與「停用 DHT」，其他不動。
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadLimit("64".into())));
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DhtDisabled(true)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        for (id, b) in ids.iter().zip(&before) {
            let t = &app.torrents[id];
            assert_eq!(t.download_limit, 64 * 1024);
            assert!(t.dht_disabled);
            assert_eq!(t.upload_limit, b.upload_limit, "沒改的欄位保留各自的值");
            assert_eq!(t.sequential, b.sequential);
            assert_eq!(t.save_path, b.save_path);
        }

        // 位置：「另一個路徑」勾了卻沒填、相對路徑：留在對話框。
        let _ = app.open_torrent_options(vec![ids[0].clone()]);
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::UseDownloadPath(true)));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::TorrentOptions(_))));
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadPath("相對/路徑".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::TorrentOptions(_))));
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadPath("/暫存".into())));
        let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::SavePath("/新的位置".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        assert_eq!(app.torrents[&ids[0]].save_path, "/新的位置");

        // 選單有「Torrent 選項…」。
        let _ = app.update(Message::RowPressed(ids[0].clone()));
        assert!(menu_bar::entries(&app, MenuId::Torrent)
            .iter()
            .any(|e| matches!(e, Entry::Action { title: "Torrent 選項…", message: Some(_), .. })));
    }

    #[test]
    fn add_dialog_content_layout_and_stop_condition() {
        let mut app = app(3);
        let d = app.backend.download_settings().unwrap();
        app.backend
            .execute(Command::SetDownloadSettings(DownloadSettings {
                content_layout: ContentLayout::Subfolder,
                stop_condition: StopCondition::MetadataReceived,
                ..d
            }))
            .unwrap();
        // 連結：照設定的預設值。
        let Dialog::AddLink(form) = app.new_add_dialog(true) else { panic!() };
        assert_eq!(
            (form.content_layout, form.stop_condition, form.start),
            (ContentLayout::Subfolder, StopCondition::MetadataReceived, true)
        );
        // .torrent 檔已經有 metadata：沒有「收到 metadata 時」，改成加入後不要開始（同 qBittorrent）。
        let Dialog::AddFile(form) = app.new_add_dialog(false) else { panic!() };
        assert_eq!((form.stop_condition, form.start), (StopCondition::None, false));

        // 送出：不開始時停止條件不算。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_add_dialog(true))));
        let _ =
            app.update(Message::DialogSource("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into()));
        let _ = app.update(Message::DialogContentLayout(ContentLayout::NoSubfolder));
        let _ = app.update(Message::DialogStopCondition(StopCondition::FilesChecked));
        let _ = app.update(Message::DialogStart(false));
        let Some(Dialog::AddLink(form)) = &app.dialog else { panic!() };
        assert_eq!(form.content_layout, ContentLayout::NoSubfolder);
        assert_eq!(form.stop_condition, StopCondition::FilesChecked, "選擇還在，只是送出時不算");
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn tracker_list_menu_add_edit_remove() {
        let mut app = app(30);
        let id = app
            .order
            .iter()
            .find(|id| app.torrents[*id].trackers.len() >= 2 && !app.torrents[*id].stopped)
            .cloned()
            .expect("假資料裡要有兩個以上 tracker 的執行中 torrent");
        let _ = app.update(Message::RowPressed(id));
        let _ = app.update(Message::TabSelected(DetailTab::Trackers));
        let titles = |app: &App| -> Vec<&'static str> {
            menu_bar::entries(app, MenuId::Trackers)
                .iter()
                .filter_map(|e| match e {
                    Entry::Action { title, .. } => Some(*title),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(titles(&app), vec!["新增 tracker…", "對全部強制重新宣告"], "沒有選取時");

        // 選取：鍵盤 ↓ 選第一個，Shift+↓ 加選下一個。
        let _ = app.update(Message::TrackerPressed(app.tracker_keys()[0].clone()));
        assert_eq!(app.focus, FocusArea::Details);
        let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
        assert_eq!(app.tracker_list.selected.len(), 2);
        assert_eq!(app.active_tab, DetailTab::Trackers, "↑↓ 不換分頁");
        assert!(titles(&app).contains(&"對選取的 tracker 強制重新宣告"));
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Trackers));
        let _ = app.update(key(Named::Escape));

        // F2：編輯鍵盤所在的那一個。
        let second = app.tracker_keys()[1].clone();
        let _ = app.update(key(Named::F2));
        assert!(matches!(&app.dialog, Some(Dialog::EditTracker { old, .. }) if *old == second));
        let _ = app.update(Message::EditTrackerValue("不是網址".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "格式錯誤：留在對話框");
        let _ = app.update(Message::EditTrackerValue("udp://new.example.org:6969/announce".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        assert!(app.tracker_keys().contains(&"udp://new.example.org:6969/announce".to_string()));
        assert!(!app.tracker_keys().contains(&second));

        // Delete：移除選取的（同 qBittorrent 不另外確認）。
        let before = app.tracker_keys().len();
        let _ = app.update(Message::TrackerPressed(app.tracker_keys()[0].clone()));
        let _ = app.update(key(Named::Delete));
        app.refresh();
        assert_eq!(app.tracker_keys().len(), before - 1);
        assert!(app.tracker_list.selected.is_empty());

        // 新增：空的、格式錯誤的留在對話框；重複的不重複加入。
        let _ = app.update(Message::Trackers(TrackerCommand::Add));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::AddTrackers { .. })), "沒有輸入");
        let existing = app.tracker_keys()[0].clone();
        if let Some(Dialog::AddTrackers { text, .. }) = &mut app.dialog {
            *text = creator::EditorText(iced::widget::text_editor::Content::with_text(&format!(
                "https://add.example.org/announce\n\n{existing}\n"
            )));
        }
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        app.refresh();
        let keys = app.tracker_keys();
        assert!(keys.contains(&"https://add.example.org/announce".to_string()));
        assert_eq!(keys.iter().filter(|k| **k == existing).count(), 1);

        // 下載清單：結果接在後面。
        let _ = app.update(Message::Trackers(TrackerCommand::Add));
        let _ = app.update(Message::AddTrackersDownloaded(Ok(
            "udp://x.example.org:1/announce\nudp://y.example.org:2/announce".into(),
        )));
        let Some(Dialog::AddTrackers { text, downloading, .. }) = &app.dialog else { panic!() };
        assert!(!downloading);
        assert_eq!(text.text().lines().filter(|l| !l.is_empty()).count(), 2);
        let _ = app.update(Message::CloseDialog);

        // 停止的 torrent：沒有重新宣告。
        let _ = app.update(Message::Do(Action::Stop));
        app.refresh();
        assert!(!titles(&app).iter().any(|t| t.contains("重新宣告")));
    }

    #[test]
    fn peer_list_menu_ban_copy_and_add() {
        let mut app = app(30);
        // 一個有使用者、可以新增使用者的 torrent。
        let id = app
            .order
            .iter()
            .find(|id| {
                let t = &app.torrents[*id];
                t.seeds_connected + t.leechers_connected >= 3
                    && !t.is_private
                    && !t.stopped
                    && !t.state.is_checking()
                    && !t.state.is_queued()
            })
            .cloned()
            .expect("假資料裡要有連線中的 torrent");
        let _ = app.update(Message::RowPressed(id.clone()));
        let _ = app.update(Message::TabSelected(DetailTab::Peers));
        let keys: Vec<String> = app.detail.peers.iter().map(PeerInfo::address).collect();
        assert!(keys.len() >= 3);
        let entries = |app: &App| menu_bar::entries(app, MenuId::Peers);
        let enabled =
            |list: &[Entry]| list.iter().filter(|e| matches!(e, Entry::Action { message: Some(_), .. })).count();
        assert_eq!(enabled(&entries(&app)), 1, "沒有選取：只能新增使用者");

        // 滑鼠：點一個、Ctrl 加一個、Shift 範圍。
        let _ = app.update(Message::PeerPressed(keys[0].clone()));
        assert_eq!(app.focus, FocusArea::Details);
        app.modifiers = Modifiers::CTRL;
        let _ = app.update(Message::PeerPressed(keys[2].clone()));
        assert_eq!(app.peer_list.selected.len(), 2);
        app.modifiers = Modifiers::SHIFT;
        let _ = app.update(Message::PeerPressed(keys[0].clone()));
        assert_eq!(app.peer_list.selected.len(), 3, "從 keys[2] 選到 keys[0]");
        app.modifiers = Modifiers::default();
        // 右鍵在已選取的列上：保留多選；在未選取的列上：只選它。
        let _ = app.update(Message::PeerRightPressed(keys[1].clone()));
        assert_eq!(app.peer_list.selected.len(), 3);
        assert_eq!(enabled(&entries(&app)), 3);

        // 鍵盤：↑↓ 移動選取（不會換分頁），Shift 延伸。
        let _ = app.update(Message::PeerPressed(keys[0].clone()));
        let _ = app.update(key(Named::ArrowDown));
        assert_eq!(app.active_tab, DetailTab::Peers);
        assert_eq!(app.peer_list.selected, BTreeSet::from([keys[1].clone()]));
        let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
        assert_eq!(app.peer_list.selected.len(), 2);
        // Menu 鍵開啟使用者的選單。
        let _ = app.update(key(Named::ContextMenu));
        assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Peers));
        let _ = app.update(key(Named::Escape));

        // Delete：確認後永久封鎖（加到手動封鎖的清單，列表裡不再出現）。
        let ips: Vec<String> = app
            .detail
            .peers
            .iter()
            .filter(|p| app.peer_list.selected.contains(&p.address()))
            .map(|p| p.ip.clone())
            .collect();
        let _ = app.update(key(Named::Delete));
        assert!(matches!(&app.dialog, Some(Dialog::ConfirmBanPeers { ips: shown }) if *shown == ips));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let banned = app.backend.ip_filter().unwrap().banned;
        assert!(ips.iter().all(|ip| banned.contains(ip)));
        assert!(app.detail.peers.iter().all(|p| !ips.contains(&p.ip)));
        assert!(app.peer_list.selected.is_empty());

        // 新增使用者：格式錯誤時留在對話框。
        let _ = app.update(Message::Peers(PeerCommand::Add));
        assert!(matches!(app.dialog, Some(Dialog::AddPeers { .. })));
        if let Some(Dialog::AddPeers { text, .. }) = &mut app.dialog {
            *text = creator::EditorText(iced::widget::text_editor::Content::with_text("192.0.2.9:6881\n不是位址"));
        }
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::AddPeers { .. })), "有錯誤：不送出");
        if let Some(Dialog::AddPeers { text, .. }) = &mut app.dialog {
            *text = creator::EditorText(iced::widget::text_editor::Content::with_text(
                "192.0.2.9:6881\n\n[2001:db8::9]:6881",
            ));
        }
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert!(app.notice.as_deref().is_some_and(|n| n.contains('2')));

        // 換 torrent：選取清掉。
        let _ = app.update(Message::PeerPressed(app.detail.peers[0].address()));
        let other = app.order.iter().find(|x| **x != id).cloned().unwrap();
        let _ = app.update(Message::RowPressed(other));
        assert!(app.peer_list.selected.is_empty());
    }

    /// 「Torrent 已經存在」：Enter 是預設按鈕（跟著「合併 tracker」設定）；「是」用強制合併再加入一次，
    /// 「否」什麼都不做；私人 torrent 只有「確定」。
    #[test]
    fn merge_trackers_dialog() {
        let mut app = app(3);
        let before = app.torrents.len();
        let duplicate = |merge_default, private| crate::backend::DuplicateTorrent {
            name: "重複".into(),
            private,
            merge_default,
            request: AddRequest {
                source: AddSource::Url("magnet:?xt=urn:btih:1111111111111111111111111111111111111111&dn=x".into()),
                save_path: String::new(),
                category: String::new(),
                tags: Vec::new(),
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Ask,
            },
        };
        let added = |app: &mut App| {
            let _ = app.update(Message::Tick);
            app.torrents.len()
        };
        // 預設「否」：Enter 不加入。
        app.dialog = Some(Dialog::MergeTrackers(duplicate(false, false)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(added(&mut app), before);
        // 私人：Enter 只是關掉。
        app.dialog = Some(Dialog::MergeTrackers(duplicate(true, true)));
        let _ = app.update(Message::DialogSubmit);
        assert_eq!(added(&mut app), before);
        // 按「否」。
        app.dialog = Some(Dialog::MergeTrackers(duplicate(true, false)));
        let _ = app.update(Message::MergeTrackersAnswer(false));
        assert!(app.dialog.is_none());
        assert_eq!(added(&mut app), before);
        // 預設「是」：Enter 送出（mock 後端沒有重複的概念，直接多一個）。
        app.dialog = Some(Dialog::MergeTrackers(duplicate(true, false)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(added(&mut app), before + 1);
    }

    #[test]
    fn downloads_settings_page() {
        let mut app = app(10);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
        let set = |app: &mut App, c: DownloadsChange| {
            let _ = app.update(Message::SettingsDownloads(c));
        };
        // 「取消加入的也刪除」要先勾「加入後刪除」。
        set(&mut app, DownloadsChange::DeleteCancelled(true));
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        assert_eq!(form.downloads.as_ref().unwrap().delete_torrent_file, TorrentFileDelete::Never);
        set(&mut app, DownloadsChange::DeleteTorrentFile(true));
        set(&mut app, DownloadsChange::DeleteCancelled(true));
        set(&mut app, DownloadsChange::AddStopped(true));
        set(&mut app, DownloadsChange::Preallocate(true));
        set(&mut app, DownloadsChange::AppendExtension(true));
        set(&mut app, DownloadsChange::UnwantedFolder(true));
        set(&mut app, DownloadsChange::UnwantedFolder(false));
        set(&mut app, DownloadsChange::MergeTrackers(true));
        set(&mut app, DownloadsChange::ConfirmMergeTrackers(false));
        set(&mut app, DownloadsChange::SavePath(" /資料/完成 ".into()));
        set(&mut app, DownloadsChange::ExcludedEnabled(true));
        set(
            &mut app,
            DownloadsChange::ExcludedNames(iced::widget::text_editor::Action::Edit(
                iced::widget::text_editor::Edit::Paste(Arc::new("*.nfo\n\n[壞掉".into())),
            )),
        );
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "萬用字元樣式錯誤：不送出");
        let Some(Dialog::Settings(form)) = &mut app.dialog else { panic!() };
        form.downloads.as_mut().unwrap().excluded_names =
            creator::EditorText(iced::widget::text_editor::Content::with_text("*.nfo\n\nsample"));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let saved = app.backend.download_settings().unwrap();
        assert_eq!(saved.save_path, "/資料/完成");
        assert_eq!(saved.excluded_names, vec!["*.nfo".to_string(), "sample".to_string()], "空白行去掉");
        assert_eq!(saved.delete_torrent_file, TorrentFileDelete::Always);
        assert!(saved.preallocate && saved.append_extension && !saved.unwanted_folder, "磁碟選項");
        assert!(saved.merge_trackers && !saved.confirm_merge_trackers, "合併 tracker");
        // 新增對話框：預設路徑與「加入後不要開始」。
        let Dialog::AddLink(form) = app.new_add_dialog(true) else { panic!() };
        assert_eq!(form.save_path, "/資料/完成");
        assert!(!form.start);
    }

    #[test]
    fn lock_with_password() {
        let mut app = app(3);
        let ctrl = Modifiers::CTRL;
        // 還沒有密碼：Ctrl+L 先要求設定（同 qBittorrent），設好就鎖定。
        let _ = app.update(key_with(Key::Character("l".into()), ctrl));
        assert!(matches!(app.dialog, Some(Dialog::LockPassword { then_lock: true, .. })));
        let _ = app.update(Message::LockPasswordInput("ab".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some() && !app.locked, "少於 3 個字元");
        let _ = app.update(Message::ShowLockPassword(true));
        assert!(matches!(app.dialog, Some(Dialog::LockPassword { show: true, .. })), "顯示密碼");
        let _ = app.update(Message::LockPasswordInput("開門123".into()));
        let _ = app.update(key(Named::Enter));
        assert!(app.dialog.is_none());
        assert!(app.locked);
        let secret = app.lock_password.clone().expect("存了雜湊");
        assert!(!secret.contains("開門123"), "不存明文");
        assert_eq!((app.ui_state().lock_password, app.ui_state().locked), (Some(secret), true), "存進 ui.json");

        // 鎖住：快捷鍵、通知區域選單都不作用。
        let _ = app.update(key_with(Key::Character("i".into()), ctrl));
        let _ = app.update(Message::Tray(TrayMessage::Event(TrayEvent::AddLink)));
        let _ = app.update(key(Named::Escape));
        assert!(app.dialog.is_none() && app.locked);

        let _ = app.update(Message::ShowLockPassword(true));
        assert!(app.unlock_show, "鎖定畫面也可以顯示密碼");
        // 密碼錯：留在鎖定畫面，說明並清掉輸入。
        let _ = app.update(Message::UnlockInput("開門".into()));
        let _ = app.update(Message::Unlock);
        assert!(app.locked);
        assert!(app.unlock_error.is_some());
        assert!(app.unlock_input.is_empty());
        let _ = app.update(Message::UnlockInput("開門123".into()));
        let _ = app.update(Message::Unlock);
        assert!(!app.locked && app.unlock_error.is_none());

        // 已經有密碼：直接鎖；開著的對話框解鎖後還在。
        let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
        let _ = app.update(Message::Lock);
        assert!(app.locked && matches!(app.dialog, Some(Dialog::About)));
        let _ = app.update(Message::UnlockInput("開門123".into()));
        let _ = app.update(Message::Unlock);
        assert!(matches!(app.dialog, Some(Dialog::About)));
        let _ = app.update(Message::CloseDialog);

        // 換密碼：從選單設定，不會鎖。
        let _ = app.update(Message::OpenLockPassword);
        let _ = app.update(Message::LockPasswordInput("新的密碼".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(!app.locked);
        assert!(crate::password::verify(app.lock_password.as_deref().unwrap(), "新的密碼"));

        // 清除密碼：Enter 是取消；按「清除密碼」才清。
        let _ = app.update(Message::OpenClearLockPassword);
        let _ = app.update(key(Named::Enter));
        assert!(app.dialog.is_none() && app.lock_password.is_some());
        let _ = app.update(Message::OpenClearLockPassword);
        let _ = app.update(Message::ClearLockPassword);
        assert!(app.dialog.is_none() && app.lock_password.is_none());
        assert!(
            menu_bar::entries(&app, MenuId::View)
                .iter()
                .any(|e| matches!(e, Entry::Submenu { title: "鎖定密碼", entries }
            if entries.iter().any(|e| matches!(e, Entry::Action { title: "清除密碼…", message: None, .. })))),
            "沒有密碼時「清除」停用"
        );
    }

    #[test]
    fn speed_in_title_bar() {
        let mut app = app(3);
        let id = window::Id::unique();
        assert!(app.title(id).starts_with("qbt-rs "), "預設不顯示（同 qBittorrent）");
        let _ = app.update(Message::ToggleSpeedInTitle);
        app.session.download_rate = 3 * 1024 * 1024 / 2;
        app.session.upload_rate = 0;
        assert!(app.title(id).starts_with("[下載 1.5 MiB/s，上傳 0 B/s] qbt-rs "), "{}", app.title(id));
        assert!(app.ui_state().settings.speed_in_title);
    }

    /// 「設定 → 進階」（qBittorrent `AdvancedSettings`）：確認對話框、執行個體名稱、
    /// .torrent 檔大小上限、完成時重新檢查。
    #[test]
    fn advanced_settings() {
        let mut app = app(10);
        let window = window::Id::unique();
        assert_eq!(app.advanced, AdvancedPrefs::default());
        assert!(app.advanced.confirm_recheck && app.advanced.confirm_remove_all_tags, "同 qBittorrent 預設要確認");

        // 重新檢查：先確認，按 Enter（預設按鈕）才檢查。
        let id = app.order[0].clone();
        app.selection = std::collections::HashSet::from([id.clone()]);
        let _ = app.perform(Action::Recheck);
        assert!(matches!(&app.dialog, Some(Dialog::ConfirmRecheck { ids }) if *ids == vec![id.clone()]));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let _ = app.update(Message::Tick);
        assert!(app.torrent(&id).is_some_and(|t| t.state.is_checking()), "確認後開始檢查");

        // 移除所有標籤：先確認，取消就不移除。
        app.backend.execute(Command::AddTags { ids: vec![id.clone()], tags: vec!["甲".into(), "乙".into()] }).unwrap();
        let _ = app.update(Message::Tick);
        let _ = app.perform(Action::RemoveAllTags);
        let Some(Dialog::ConfirmRemoveAllTags { tags, .. }) = &app.dialog else { panic!("{:?}", app.dialog) };
        assert!(tags.contains(&"甲".to_string()) && tags.contains(&"乙".to_string()));
        let _ = app.update(Message::CloseDialog);
        let _ = app.update(Message::Tick);
        assert!(app.torrent(&id).is_some_and(|t| t.tags.contains("甲")), "取消就不移除");

        // 進階頁：關掉兩個確認、設定執行個體名稱與大小上限。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::SettingsPage(SettingsPage::Advanced));
        let _ = app.update(Message::SettingsAdvanced(AdvancedChange::ConfirmRecheck(false)));
        let _ = app.update(Message::SettingsAdvanced(AdvancedChange::ConfirmRemoveAllTags(false)));
        let _ = app
            .update(Message::SettingsAdvanced(AdvancedChange::InstanceName(format!("  公司{}  ", "長".repeat(100)))));
        let _ = app.update(Message::SettingsDownloads(DownloadsChange::RecheckOnCompletion(true)));
        let _ = app.update(Message::SettingsDownloads(DownloadsChange::SizeLimit("0".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "大小上限要 1 以上：不送出");
        let _ = app.update(Message::SettingsDownloads(DownloadsChange::SizeLimit(" 5 ".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "{:?}", app.notice);
        let d = app.backend.download_settings().unwrap();
        assert!(d.recheck_on_completion);
        assert_eq!(d.torrent_file_size_limit_mib, 5);
        assert!(!app.advanced.confirm_recheck && !app.advanced.confirm_remove_all_tags);
        assert_eq!(
            app.advanced.instance_name.chars().count(),
            MAX_INSTANCE_NAME - 2,
            "前面的空白算在上限裡，送出時去掉"
        );
        assert!(app.title(window).contains(" - 公司長"), "{}", app.title(window));
        assert_eq!(app.ui_state().advanced, app.advanced, "存進 ui.json");

        // 關掉確認之後直接執行。
        let _ = app.perform(Action::RemoveAllTags);
        assert!(app.dialog.is_none());
        let _ = app.update(Message::Tick);
        assert!(app.torrent(&id).is_some_and(|t| t.tags.is_empty()));
        let _ = app.perform(Action::Recheck);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn file_log_settings() {
        use crate::file_logger::AgeType;
        let mut app = app(3);
        assert_eq!(app.file_log, crate::file_logger::FileLogSettings::default(), "預設開啟（同 qBittorrent）");
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let set = |app: &mut App, c: FileLogChange| {
            let _ = app.update(Message::SettingsFileLog(c));
        };
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        assert_eq!((form.file_log.max_size.as_str(), form.file_log.age.as_str()), ("65", "1"), "以 KiB 顯示");

        // 用得到的欄位填錯：不送出。
        set(&mut app, FileLogChange::MaxSize("0".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "備份大小至少 1 KiB");
        set(&mut app, FileLogChange::MaxSize("2048".into()));
        set(&mut app, FileLogChange::Age("366".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "保留時間最多 365");
        set(&mut app, FileLogChange::Path("  ".into()));
        set(&mut app, FileLogChange::Age("14".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "資料夾不能空白");

        set(&mut app, FileLogChange::Path(" /var/log/qbt-rs ".into()));
        set(&mut app, FileLogChange::AgeType(AgeType::Days));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let expected = crate::file_logger::FileLogSettings {
            enabled: true,
            path: "/var/log/qbt-rs".into(),
            backup: true,
            max_size: 2048 * 1024,
            delete_old: true,
            age: 14,
            age_type: AgeType::Days,
        };
        assert_eq!(app.file_log, expected);
        assert_eq!(app.ui_state().file_log, expected, "存進 ui.json");

        // 關閉：停用的欄位填錯不擋，保留原本的值。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        set(&mut app, FileLogChange::Enabled(false));
        set(&mut app, FileLogChange::MaxSize("快".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.file_log, crate::file_logger::FileLogSettings { enabled: false, ..expected.clone() });

        // 只關掉備份：大小填錯也不擋。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        set(&mut app, FileLogChange::Enabled(true));
        set(&mut app, FileLogChange::Backup(false));
        set(&mut app, FileLogChange::MaxSize(String::new()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        assert_eq!(app.file_log, crate::file_logger::FileLogSettings { backup: false, ..expected });
    }

    #[test]
    fn mail_notification_settings() {
        let mut app = app(3);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
        let set = |app: &mut App, c: DownloadsChange| app.update(Message::SettingsDownloads(c));
        let _ = set(&mut app, DownloadsChange::MailEnabled(true));
        let _ = set(&mut app, DownloadsChange::MailSender("qbt@example.com".into()));
        // 沒有收件人：測試郵件不寄、也不能存。
        let _ = set(&mut app, DownloadsChange::MailTest);
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("收件人")), "{:?}", app.notice);
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some());
        assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("郵件通知的設定不完整")), "{:?}", app.notice);
        let _ = set(&mut app, DownloadsChange::MailRecipients(" me@example.com ".into()));
        let _ = set(&mut app, DownloadsChange::MailServer("smtp.example.com".into()));
        let _ = set(&mut app, DownloadsChange::MailEncryption(crate::mail::SmtpEncryption::StartTls));
        let _ = set(&mut app, DownloadsChange::MailAuth(true));
        let _ = set(&mut app, DownloadsChange::MailUsername("我".into()));
        let _ = set(&mut app, DownloadsChange::MailPassword(" 有空白的密碼 ".into()));
        let _ = set(&mut app, DownloadsChange::MailShowPassword(true));
        // 測試郵件：寄送中按鈕停用，寄完在狀態列說明。
        let _ = set(&mut app, DownloadsChange::MailTest);
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        assert!(form.downloads.as_ref().unwrap().mail_testing);
        let _ = app.update(Message::TestMailSent(vec![Err("連不上郵件伺服器".into())]));
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        assert!(!form.downloads.as_ref().unwrap().mail_testing);
        assert_eq!(app.notice.as_deref(), Some("測試郵件沒有寄出：連不上郵件伺服器"));
        let _ = app.update(Message::TestMailSent(vec![Ok(())]));
        assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("已寄出測試郵件")));

        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "{:?}", app.notice);
        let saved = app.backend.download_settings().unwrap().mail;
        assert_eq!(saved.recipients, "me@example.com", "去掉前後空白");
        assert_eq!(saved.password, " 有空白的密碼 ", "密碼照原樣");
        assert_eq!(saved.encryption, crate::mail::SmtpEncryption::StartTls);
        // 關閉時不檢查（可以先存著）。
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = set(&mut app, DownloadsChange::MailEnabled(false));
        let _ = set(&mut app, DownloadsChange::MailRecipients(String::new()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "{:?}", app.notice);
    }

    #[test]
    fn watched_folders_add_torrents() {
        let dir = std::env::temp_dir().join(format!("qbt-app-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("子資料夾")).unwrap();
        let mut app = app(3);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::SettingsPage(SettingsPage::Downloads));
        let set = |app: &mut App, c: DownloadsChange| {
            let _ = app.update(Message::SettingsDownloads(c));
        };
        set(&mut app, DownloadsChange::WatchAdd);
        set(&mut app, DownloadsChange::WatchPath(0, "相對路徑".into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "不是完整路徑：不送出");
        assert!(app.notice.as_deref().is_some_and(|n| n.contains("不是完整路徑")), "{:?}", app.notice);
        set(&mut app, DownloadsChange::WatchPath(0, format!(" {} ", dir.display())));
        set(&mut app, DownloadsChange::WatchRecursive(0, true));
        set(&mut app, DownloadsChange::WatchCategory(0, "監視".into()));
        set(&mut app, DownloadsChange::WatchAdd);
        set(&mut app, DownloadsChange::WatchRemove(1));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none(), "{:?}", app.notice);
        let saved = app.backend.download_settings().unwrap().watched_folders;
        assert_eq!(saved.len(), 1);
        assert_eq!(
            (saved[0].path.as_str(), saved[0].recursive),
            (dir.display().to_string().as_str(), true),
            "去掉前後空白"
        );

        std::fs::write(dir.join("子資料夾").join("影片.torrent"), crate::watch::tests::torrent_bytes()).unwrap();
        std::fs::write(
            dir.join("連結.magnet"),
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=磁力\n",
        )
        .unwrap();
        let before: Vec<TorrentId> = app.order.clone();
        // 10 秒才檢查一次。
        for _ in 0..9 {
            let _ = app.watch_tick();
            assert!(app.watch_state.is_some());
        }
        let _ = app.watch_tick();
        assert!(app.watch_state.is_none(), "背景檢查中");
        // 測試裡 Task 不會執行：直接在這裡檢查。
        let mut state = crate::watch::WatchState::default();
        let (found, log) = crate::watch::scan(&saved, "/下載", &mut state);
        app.watch_scanned(crate::watch::ScanResult { state, found, log });
        assert!(app.watch_state.is_some());
        let added: Vec<&TorrentSnapshot> =
            app.order.iter().filter(|id| !before.contains(id)).map(|id| &app.torrents[id]).collect();
        assert_eq!(added.len(), 2);
        assert!(added.iter().all(|t| t.category == "監視"));
        assert!(added.iter().any(|t| t.name == "影片"));
        assert!(!dir.join("連結.magnet").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn torrents_from_another_instance() {
        let mut app = app(3);
        let magnet = |n: u8| format!("magnet:?xt=urn:btih:{}", format!("{n:02x}").repeat(20));
        // 縮到通知區域時：另一份送來空的訊息，只叫出視窗。
        let _ = app.update(Message::CloseDialog);
        app.window = None;
        let before = app.order.len();
        let _ = app.update(Message::Instance(Vec::new()));
        assert!(app.window.is_some(), "叫出視窗");
        assert!(app.dialog.is_none() && app.order.len() == before);

        // 預設顯示新增對話框（同 qBittorrent）：逐一顯示。
        let _ = app.update(Message::Instance(vec![magnet(1), magnet(2)]));
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(1)));
        let _ = app.update(Message::CloseDialog);
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(2)));
        let _ = app.update(Message::CloseDialog);

        // 鎖住時先排著，解鎖後才顯示。
        app.lock_password = crate::password::generate("密碼");
        app.locked = true;
        let _ = app.update(Message::Instance(vec![magnet(3)]));
        assert!(app.dialog.is_none() && app.queued_adds.len() == 1, "對話框不會藏在鎖定畫面後面");
        let _ = app.update(Message::UnlockInput("密碼".into()));
        let _ = app.update(Message::Unlock);
        assert!(!app.locked);
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(3)));
        let _ = app.update(Message::CloseDialog);

        // 不顯示新增對話框：直接加入。
        let d = app.backend.download_settings().unwrap();
        app.backend.execute(Command::SetDownloadSettings(DownloadSettings { show_add_dialog: false, ..d })).unwrap();
        let _ = app.update(Message::Instance(vec![magnet(4)]));
        assert!(app.dialog.is_none());
        assert_eq!(app.order.len(), before + 1, "直接加入");
    }

    #[test]
    fn opened_files_show_add_dialogs_one_by_one() {
        let dir = std::env::temp_dir().join(format!("qbt-opened-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("取消.torrent");
        std::fs::write(&file, b"d4:infoe").unwrap();
        let mut app = app(3);
        app.queued_adds.extend([
            file.display().to_string(),
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into(),
        ]);
        let _ = app.next_queued_add();
        let Some(Dialog::AddFile(form)) = &app.dialog else { panic!("第一個是檔案") };
        assert_eq!(form.opened_file.as_deref(), Some(file.to_str().unwrap()));
        // 預設不刪除：取消後檔案還在，接著顯示下一個。
        let _ = app.update(Message::CloseDialog);
        assert!(file.exists());
        assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source.starts_with("magnet:")));
        let _ = app.update(Message::CloseDialog);
        assert!(app.dialog.is_none() && app.queued_adds.is_empty());

        // 「取消加入的也刪除」：取消就刪除開啟的 .torrent 檔。
        let d = app.backend.download_settings().unwrap();
        app.backend
            .execute(Command::SetDownloadSettings(DownloadSettings {
                delete_torrent_file: TorrentFileDelete::Always,
                ..d
            }))
            .unwrap();
        app.queued_adds.push_back(file.display().to_string());
        let _ = app.next_queued_add();
        // 使用者改了路徑就不是開啟的那個檔案，不刪。
        let _ = app.update(Message::DialogSource("/別的/檔案.torrent".into()));
        let _ = app.update(Message::CloseDialog);
        assert!(file.exists());
        app.queued_adds.push_back(file.display().to_string());
        let _ = app.next_queued_add();
        let _ = app.update(Message::CloseDialog);
        assert!(!file.exists(), "取消加入的也刪除");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn speed_settings_page() {
        use crate::model::speed_schedule::parse_time;
        let mut app = app(10);
        let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
        let _ = app.update(Message::SettingsPage(SettingsPage::Speed));
        let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
        let f = form.speed.as_ref().expect("mock 支援速度設定");
        assert_eq!((f.alt_download.as_str(), f.alt_upload.as_str()), ("1024", "256"), "以 KiB/s 顯示");
        assert!(f.limit_utp && f.limit_lan, "預設都套用（同 qBittorrent）");

        // 格式錯誤：留在對話框、不送出。
        let _ = app.update(Message::SettingsSpeed(SpeedChange::Download("快".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some());
        let _ = app.update(Message::SettingsSpeed(SpeedChange::Download("500".into())));
        let _ = app.update(Message::SettingsSpeed(SpeedChange::Scheduler(true)));
        let _ = app.update(Message::SettingsSpeed(SpeedChange::Start("25:00".into())));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_some(), "時間不對");

        let _ = app.update(Message::SettingsSpeed(SpeedChange::Start("22:00".into())));
        let _ = app.update(Message::SettingsSpeed(SpeedChange::End("6:30".into())));
        let _ = app.update(Message::SettingsSpeed(SpeedChange::Days(ScheduleDays::Weekend)));
        let _ = app.update(Message::SettingsSpeed(SpeedChange::LimitLan(false)));
        let _ = app.update(Message::DialogSubmit);
        assert!(app.dialog.is_none());
        let saved = app.backend.speed_settings().unwrap();
        assert_eq!(saved.download, 500 * 1024);
        assert_eq!(saved.upload, 0);
        assert!(saved.scheduler && !saved.limit_lan && saved.limit_utp);
        assert_eq!(saved.schedule.start, parse_time("22:00").unwrap());
        assert_eq!(saved.schedule.end, parse_time("06:30").unwrap());
        assert_eq!(saved.schedule.days, ScheduleDays::Weekend);
        // 沒開替代速率：全域限制馬上用新的值。
        app.refresh();
        assert_eq!(app.session.download_limit, 500 * 1024);
    }

    #[test]
    fn piece_order_menu_follows_qbittorrent() {
        use crate::ui::menu_bar::{entries, Entry};
        let mut app = app(30);
        let find = |app: &App, title: &str| {
            entries(app, MenuId::Torrent).into_iter().find_map(|e| match e {
                Entry::Action { title: t, checked, message, .. } if t == title => Some((checked, message)),
                _ => None,
            })
        };
        // 已經下載完的：不顯示（qBittorrent 只在有還沒下載完的時候顯示）。
        let done = app.order.iter().find(|id| app.torrents[*id].progress >= 1.0).unwrap().clone();
        let _ = app.update(Message::RowPressed(done));
        assert!(find(&app, "依順序下載").is_none());

        let todo = app.order.iter().find(|id| app.torrents[*id].progress < 1.0).unwrap().clone();
        let _ = app.update(Message::RowPressed(todo.clone()));
        let (checked, message) = find(&app, "依順序下載").expect("沒下載完的要有這一項");
        assert_eq!(checked, Some(false));
        let _ = app.update(message.unwrap());
        app.refresh();
        assert!(app.torrents[&todo].sequential);
        assert_eq!(find(&app, "依順序下載").unwrap().0, Some(true));
        let (_, message) = find(&app, "先下載第一和最後一塊").unwrap();
        let _ = app.update(message.unwrap());
        app.refresh();
        assert!(app.torrents[&todo].first_last_piece);
    }
}
