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

mod commands;
pub mod creator;
mod data;
mod desktop;
mod dialogs;
mod drops;
mod focus;
mod geoip;
mod keys;
mod log_page;
mod message;
mod options;
pub mod pickers;
mod rss_page;
mod rss_rules;
mod search_page;
mod selection;
mod settings_form;
mod share_limits_form;
mod ticks;
mod torrent_options;
pub use creator::{CreatorForm, CreatorMessage, PieceChoice, PIECE_SIZES};
use desktop::{save_png, DEFAULT_WINDOW_SIZE};
#[cfg(target_os = "linux")]
pub use drops::dropped_sources;
pub use drops::DropEvent;
pub use focus::DIALOG;
use iced::window;
use iced::{event, mouse, Element, Event, Point, Size, Subscription, Task, Theme};
pub use log_page::{format_time as log_time, LogMessage, LogPageState, LogRow, LogTab};
use pickers::Pick;
pub use rss_page::unix_ms;
pub use rss_page::{Page, RssForm, RssMessage, RssPageState, RssSelection, RssSettingChange};
pub use rss_rules::{editor_feeds, RuleEditor, RuleInline, RuleMessage, MAX_IGNORE_DAYS, MAX_PRIORITY};
pub use search_page::{
    JobStatus, SearchColumn, SearchForm, SearchJob, SearchMessage, SearchPageState, SearchSettingChange, SourceDialog,
    SourceTask,
};
pub use share_limits_form::{
    describe_minutes as share_limits_describe_minutes, describe_ratio as share_limits_describe_ratio,
};
pub use share_limits_form::{LimitChoice, ShareLimitKind, ShareLimitsForm};
pub use torrent_options::{TorrentOptionsChange, TorrentOptionsForm};
pub use {commands::*, data::*, dialogs::*, keys::*, message::*, options::*, selection::*, settings_form::*};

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
    Column, DownloadPriority, FileColumn, FileEntry, FileSort, PeerInfo, SessionStats, SortSpec, StatusFilter,
    StatusGroup, TorrentDetails, TorrentFilter, TorrentId, TorrentSnapshot, WebSeedEntry,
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

/// pane_grid 的兩個窗格：上面是列表，下面是詳細面板。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKind {
    Table,
    Details,
}

/// 第一次啟動時列表佔上下分隔的比例，以及視窗大小。
const DEFAULT_DETAILS_RATIO: f32 = 0.62;

/// 一欄的顯示狀態。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnState {
    pub column: Column,
    pub width: f32,
    pub visible: bool,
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
    /// 「內容」分頁與新增對話框的檔案清單怎麼排。
    pub file_sort: FileSort,
    pub add_file_sort: FileSort,
    /// 優先度選單開著：檔案清單先不重新排序。iced 的選單留在原來的列，那一列換成別的檔案就會改錯。
    file_menu_open: bool,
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
    /// 引擎還在啟動。
    starting: bool,
    /// 引擎什麼時候啟動好的。
    started: Option<Instant>,
    /// 上次每秒更新的時間（見 ticks.rs）。
    last_tick: Option<Instant>,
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
    /// 啟動時命令列上的 --skip-dialog、--add-stopped。macOS 的檔案是啟動後才由系統交過來的，也要套用。
    launch_options: Vec<String>,
    /// 等著詢問是否合併 tracker 的重複 torrent（有其他對話框開著時先排隊）。
    pub queued_duplicates: VecDeque<crate::backend::DuplicateTorrent>,
    pub menu: Option<MenuState>,
    /// 顯示在狀態列上方的訊息（錯誤或提示）。
    pub notice: Option<String>,
    /// 「瀏覽…」沒有結果的原因，顯示在對話框底下。
    pub pick_error: Option<String>,
    /// 檔案對話框開著；裡面是從哪一種對話框按的，選好時要還在同一個。
    picking: Option<Option<std::mem::Discriminant<Dialog>>>,
    /// 狀態剛改變的 torrent：淡入動畫的開始時間。
    flash: HashMap<TorrentId, Instant>,
    now: Instant,

    screenshot: Option<PathBuf>,
    /// `--select`：真正的引擎啟動需要一點時間，等清單有資料再選取。
    startup_select: Option<usize>,

    /// 主視窗；縮到通知區域時是 `None`。
    pub window: Option<window::Id>,
    /// 正從其他程式拖東西到視窗上（見 drops.rs）。
    drop_hovered: bool,
    web: crate::web::Manager,
    pub web_settings: crate::web::settings::WebSettings,
    /// 網頁介面的伺服器現在怎麼樣。
    pub web_status: crate::web::Status,
    /// 螢幕的縮放比例：無障礙樹的座標要換算成實際的像素。
    window_scale: f32,
    /// 鍵盤焦點在按鈕之類的元件上（不是側欄、列表、詳細面板）。見 focus.rs。
    pub widget_focus: bool,
    /// 上次處理完訊息時對話框是不是開著，與開啟前主畫面的焦點。
    dialog_was_open: bool,
    saved_focus: Option<focus::Saved>,
    /// 剛放開的檔案，等全部都收到再處理。
    dropped: Vec<String>,
    /// 這次的 Esc 已經用來關閉下拉選單的清單。
    escape_used: bool,
    /// 放開之後收到幾個事件（用來判斷還有沒有新的）。
    drops: usize,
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
        // 搜尋引擎：來源清單放在資料資料夾；mock 模式不連網路，用範例結果。
        let (search, search_widget) = match &options.backend {
            BackendChoice::Mock => (crate::search::SearchEngine::new(None), true),
            BackendChoice::Librqbit(config) => {
                let widget = std::fs::read_to_string(config.data_dir.join("search_widget.txt"))
                    .is_ok_and(|t| t.trim() == "true");
                (crate::search::SearchEngine::new(Some(&config.data_dir)), widget)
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
            file_sort: FileSort::default(),
            add_file_sort: FileSort::default(),
            file_menu_open: false,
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
            starting: false,
            started: None,
            last_tick: None,
            stashed_dialog: None,
            watch_state: Some(Default::default()),
            watch_ticks: 0,
            dialog: None,
            queued_adds: VecDeque::new(),
            launch_options: options.add.iter().filter(|a| a.starts_with('@')).cloned().collect(),
            queued_duplicates: VecDeque::new(),
            menu: None,
            notice: None,
            pick_error: None,
            picking: None,
            flash: HashMap::new(),
            now: Instant::now(),
            tray_enabled: options.tray && options.screenshot.is_none(),
            screenshot: options.screenshot,
            startup_select: options.select,
            window: None,
            drop_hovered: false,
            web: Default::default(),
            web_settings: Default::default(),
            web_status: Default::default(),
            window_scale: 1.0,
            widget_focus: false,
            dialog_was_open: false,
            saved_focus: None,
            dropped: Vec::new(),
            escape_used: false,
            drops: 0,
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
                app.web_settings = crate::web::settings::WebSettings::load(&config.data_dir);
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
        app.starting = app.backend.is_starting();
        app.push_speed_sample((app.session.download_rate, app.session.upload_rate));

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
                StartDialog::AddFile => Some(app.new_add_dialog(false)),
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
                StartDialog::SearchSources => Some(Dialog::SearchSources(SourceDialog::default())),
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
                StartDialog::AddTrackers => app.current().map(|t| t.id.clone()).map(|id| Dialog::AddTrackers {
                    id,
                    text: creator::EditorText::default(),
                    list_url: String::new(),
                    downloading: false,
                }),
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
                        auto_managed: None,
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
        app.start_web(options.webui);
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
                auto_managed: None,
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

    /// 目前要保存的介面狀態。
    fn ui_state(&self) -> crate::ui_state::UiState {
        crate::ui_state::UiState {
            settings: self.settings,
            log_enabled: self.log_page.enabled,
            log_types: self.log_page.types,
            columns: self.columns.clone(),
            sort: self.sort,
            file_sort: self.file_sort,
            add_file_sort: self.add_file_sort,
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
            self.file_sort = s.file_sort;
            self.add_file_sort = s.add_file_sort;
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
            self.ticks(),
            keyboard::listen().map(Message::Keyboard),
            crate::a11y::subscription().map(Message::A11y),
            crate::web::subscription().map(Message::Web),
            iced::system::theme_changes().map(Message::SystemTheme),
            window::resize_events().map(|(_, size)| Message::WindowResized(size)),
            window::close_requests().map(Message::WindowCloseRequested),
            window::close_events().map(Message::WindowClosed),
        ];
        if self.starting {
            // 不等下一次每秒的更新：之前的 torrent 一載入就顯示。
            subscriptions.push(iced::time::every(Duration::from_millis(20)).map(|_| Message::Starting));
        }
        if self.tray_enabled {
            subscriptions.push(tray::subscription().map(Message::Tray));
        }
        if crate::instance::listening() {
            subscriptions.push(crate::instance::subscription().map(Message::Instance));
        }
        #[cfg(unix)]
        subscriptions.push(crate::platform::termination().map(|()| Message::Exit));
        #[cfg(target_os = "macos")]
        subscriptions.push(crate::macos_events::subscription().map(|request| match request {
            crate::macos_events::Request::Open(urls) => {
                Message::Instance(urls.iter().map(|url| crate::local_source(url)).collect())
            }
            crate::macos_events::Request::Quit => Message::Exit,
        }));
        if self.dialog.is_some() && !self.locked {
            // 輸入框有焦點時會把 Esc 吃掉（只拿來取消焦點），`keyboard::listen` 收不到；
            // 對話框開著的時候另外監聽被吃掉的 Esc，按一次就能關閉對話框。沒被吃掉的由 `on_key` 處理：
            // 兩邊都處理的話，會把接著出現的下一個對話框也關掉。
            subscriptions.push(event::listen_with(|event, status, _window| match event {
                Event::Keyboard(keyboard::Event::KeyPressed { key: Key::Named(Named::Escape), .. })
                    if status == event::Status::Captured =>
                {
                    Some(Message::CapturedEscape)
                }
                _ => None,
            }));
        }
        subscriptions.push(event::listen_with(|event, _status, _window| match event {
            Event::Window(window::Event::FileHovered(_)) => Some(Message::Drop(DropEvent::Hovered)),
            Event::Window(window::Event::FileDropped(path)) => Some(Message::Drop(DropEvent::DroppedFile(path))),
            Event::Window(window::Event::FilesHoveredLeft) => Some(Message::Drop(DropEvent::Left)),
            _ => None,
        }));
        #[cfg(target_os = "linux")]
        subscriptions.push(crate::drop_wayland::subscription().map(Message::Drop));
        if self.resizing.is_some() {
            subscriptions.push(event::listen_with(|event, _status, _window| match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => Some(Message::PointerMoved(position)),
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => Some(Message::PointerReleased),
                _ => None,
            }));
        }
        if !self.flash.is_empty() && !self.settings.reduce_motion {
            // 不用 `window::frames()`：用 CPU 畫圖時不等螢幕更新，會一秒畫幾百次。
            subscriptions.push(iced::time::every(Duration::from_millis(16)).map(Message::Frame));
        }
        Subscription::batch(subscriptions)
    }

    pub fn view(&self, _window: window::Id) -> Element<'_, Message> {
        ui::root::view(self)
    }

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

    /// iced 呼叫的：處理訊息，對話框開關時接著移動焦點。要先記住原本的焦點，`update` 才能把它移走。
    pub fn on_message(&mut self, message: Message) -> Task<Message> {
        let changed = !matches!(message, Message::PointerMoved(_) | Message::A11y(crate::a11y::Event::Tree(_)));
        let task = self.update(message);
        let task = self.follow_dialog().chain(task);
        // 螢幕閱讀器在用時，畫面可能變了就重新告訴它。
        if changed && crate::a11y::is_active() {
            return task.chain(self.describe(None));
        }
        task
    }

    /// 產生無障礙樹；`target` 是螢幕閱讀器要求操作的元件。
    fn describe(&self, target: Option<crate::a11y::tree::Target>) -> Task<Message> {
        let collect = crate::a11y::tree::Collect::new("qbt-rs".into(), self.window_scale, target);
        // 要在主執行緒交出去（a11y.rs 的 `ADAPTER`），所以先變成訊息。
        iced::advanced::widget::operate(collect).map(|tree| Message::A11y(crate::a11y::Event::Tree(tree)))
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                let seconds = self.seconds_since_tick();
                self.refresh();
                // 中間沒有更新的那幾秒沒有傳輸。
                for _ in 1..seconds {
                    self.push_speed_sample((0, 0));
                }
                self.push_speed_sample((self.session.download_rate, self.session.upload_rate));
                self.save_ui_state();
                crate::file_logger::flush();
                let auto = self.auto_action_tick();
                return Task::batch([self.sync_tray(), self.rss_tick(), auto, self.watch_tick(seconds)]);
            }
            Message::Starting => {
                if !self.backend.is_starting() {
                    self.refresh();
                    // 上次的進度還在確認：一下子就好，不要讓「檢查中」停在畫面上一秒。
                    let started = *self.started.get_or_insert_with(Instant::now);
                    self.starting = started.elapsed() < Duration::from_secs(2)
                        && self.torrents.values().any(|t| t.state.is_checking());
                }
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
            Message::SortFiles(column) => {
                self.file_sort = self.file_sort.toggled(column);
                self.file_sort.sort(&mut self.detail.files);
            }
            Message::AddSortFiles(column) => {
                let sort = self.add_file_sort.toggled(column);
                self.add_file_sort = sort;
                if let Some(PreviewState::Ready { preview, .. }) = self.add_form().map(|f| &mut f.preview) {
                    sort.sort(&mut preview.files);
                }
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
            Message::FileMenu(open) => {
                self.file_menu_open = open;
                if !open {
                    self.file_sort.sort(&mut self.detail.files);
                }
            }
            Message::FilePriority(index, priority) => {
                self.file_menu_open = false;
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
            Message::CloseDialog => return self.close_dialog(),
            Message::ListEscaped => self.escape_used = self.dialog.is_some() && !self.locked,
            Message::CapturedEscape => {
                if !std::mem::take(&mut self.escape_used) {
                    return self.close_dialog();
                }
            }
            Message::DialogSource(text) => {
                if let Some(form) = self.add_form() {
                    if form.source != text {
                        // 來源改了，之前讀到的檔案清單不再適用。
                        form.preview = PreviewState::NotLoaded;
                        form.preview_request += 1;
                    }
                    form.source = text;
                }
            }
            Message::Pick(pick) => return self.pick(pick),
            Message::PickReady(pick) => return self.open_picker(pick),
            Message::Picked(pick, result) => return self.picked(pick, result),
            Message::AddLoadFiles => return self.load_preview(),
            Message::AddPreviewLoaded(request, result) => {
                let sort = self.add_file_sort;
                if let Some(form) = self.add_form() {
                    if form.preview_request == request {
                        form.preview = match result {
                            Ok(mut preview) => {
                                sort.sort(&mut preview.files);
                                let selected = preview.files.iter().map(|f| f.index).collect();
                                PreviewState::Ready { preview, selected }
                            }
                            Err(error) => PreviewState::Failed(error.message()),
                        };
                    }
                }
            }
            Message::AddToggleFile(index) => {
                if let Some(form) = self.add_form() {
                    if let PreviewState::Ready { selected, .. } = &mut form.preview {
                        if !selected.remove(&index) {
                            selected.insert(index);
                        }
                    }
                }
            }
            Message::AddSelectAll(all) => {
                if let Some(form) = self.add_form() {
                    if let PreviewState::Ready { preview, selected } = &mut form.preview {
                        *selected = if all { preview.files.iter().map(|f| f.index).collect() } else { BTreeSet::new() };
                    }
                }
            }
            Message::DialogSavePath(text) => {
                if let Some(form) = self.add_form() {
                    form.save_path = text;
                }
            }
            Message::DialogCategory(text) => {
                // 路徑還是建議的那一個（使用者沒改過）就跟著分類換。
                let old = self.add_form().map(|f| f.category.clone()).unwrap_or_default();
                let (before, after) = (self.suggested_save_path(&old), self.suggested_save_path(&text));
                if let Some(form) = self.add_form() {
                    if form.save_path == before {
                        form.save_path = after;
                    }
                    form.category = text;
                }
            }
            Message::DialogAutoManaged(auto) => {
                if let Some(form) = self.add_form() {
                    form.auto_managed = auto;
                }
            }
            Message::DialogStart(start) => {
                if let Some(form) = self.add_form() {
                    form.start = start;
                }
            }
            Message::DialogContentLayout(layout) => {
                if let Some(form) = self.add_form() {
                    form.content_layout = layout;
                }
            }
            Message::DialogStopCondition(condition) => {
                if let Some(form) = self.add_form() {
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
            Message::Settings(message) => return self.update_settings(message),
            Message::Log(message) => return self.update_log(message),
            Message::TorrentOptions(change) => self.change_torrent_options(change),
            Message::Category(command) => return self.category_command(command),
            Message::Tag(command) => return self.tag_command(command),
            Message::CategoryPaths(change) => {
                if let Some(Dialog::Category { paths, .. }) = &mut self.dialog {
                    match change {
                        CategoryPathsChange::SavePath(v) => paths.save_path = v,
                        CategoryPathsChange::Download(v) => paths.download = v,
                        CategoryPathsChange::DownloadPath(v) => paths.download_path = v,
                    }
                }
            }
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
                self.submit_dialog();
                return self.after_submit();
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
            Message::ToggleDetails => {
                self.settings.show_details = !self.settings.show_details;
                self.refresh_details();
            }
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
                    return self.next_queued_add();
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
                    return self.next_queued_add();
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
            // 沒有選取 torrent 時每一項都不能用，不開（同 qBittorrent）。
            Message::MenuOpenAt(MenuId::Torrent, _) if self.selection.is_empty() => {}
            Message::MenuOpenAt(root, at) => self.menu = Some(MenuState { at: Some(at), ..MenuState::new(root) }),
            Message::OpenColumnMenu => self.open_menu_with_keyboard(MenuId::Columns),
            Message::MenuScrolled(y) => {
                if let Some(state) = &mut self.menu {
                    state.scroll = y;
                    state.sub = None;
                }
            }
            Message::MenuHover(root) => {
                if let Some(state) = &mut self.menu {
                    if state.root != root {
                        *state = MenuState::new(root);
                    }
                }
            }
            Message::MenuClose => self.menu = None,
            Message::MenuPointerMoved => {
                if let Some(state) = &mut self.menu {
                    state.by_keyboard = false;
                }
            }
            Message::MenuHighlight(index) => {
                if let Some(state) = self.menu.as_mut().filter(|s| !s.by_keyboard) {
                    state.highlight = Some(index);
                    if state.sub.map(|s| s.0) != Some(index) {
                        state.sub = None;
                    }
                }
            }
            Message::MenuSubOpen(index) => {
                if let Some(state) = self.menu.as_mut().filter(|s| !s.by_keyboard) {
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
                // 選擇顯示的欄位時常常要換好幾個，不關。
                if !matches!(*message, Message::ToggleColumn(_)) {
                    self.menu = None;
                }
                return self.update(*message);
            }
            Message::Rss(message) => return self.update_rss(message),
            Message::A11y(crate::a11y::Event::Activated) => {}
            Message::A11y(crate::a11y::Event::Focused(focused)) => crate::a11y::window_focused(focused),
            Message::A11y(crate::a11y::Event::Scale(scale)) => self.window_scale = scale,
            Message::A11y(crate::a11y::Event::Tree(tree)) => crate::a11y::show(tree),
            Message::A11y(crate::a11y::Event::Action(target)) => {
                self.widget_focus |= !target.press;
                return self.describe(Some(target));
            }
            Message::Web(crate::web::Event::Shutdown) => return self.exit(),
            Message::Web(crate::web::Event::Job(job)) => return job.run(self),
            Message::OpenWebPage => {
                if let crate::web::Status::Running(url) = &self.web_status {
                    if crate::platform::open_url(url).is_err() {
                        self.notice = Some(format!("無法開啟瀏覽器，請自己開啟 {url}"));
                    }
                }
            }
            Message::CopyWebKey => {
                if let Some(Dialog::Settings(SettingsForm { web, .. })) = &self.dialog {
                    if let KeyChange::New(key) = &web.key {
                        return iced::clipboard::write(key.clone());
                    }
                }
            }
            Message::Web(crate::web::Event::Status(status)) => self.web_status_changed(status),
            Message::WidgetFocus(focused) => self.widget_focus = focused,
            // 照焦點不在元件上時的方式處理，例如移動列表的選取。
            Message::NotInGroup { key, focused } => {
                self.widget_focus = false;
                let task = self.on_key(Key::Named(key), Modifiers::empty());
                self.widget_focus = focused;
                return task;
            }
            Message::FocusSaved(saved) => self.saved_focus = saved,
            Message::Drop(event) => return self.on_drop(event),
            Message::DropCollected(count) => return self.drop_collected(count),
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
                    self.rss_page.drag = None;
                    self.refresh_details();
                    if page == Page::Search {
                        self.show_search_notice();
                    }
                }
            }

            Message::DismissNotice => {
                self.notice = None;
                self.widget_focus = false; // 按的「關閉」不見了
            }
            Message::Exit => return self.exit(),
            Message::ExitNow => return self.exit_now(),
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
                    self.drop_hovered = false;
                    // 沒有視窗就不會有檔案對話框的結果了。
                    self.picking = None;
                }
                // 已經又開了新視窗的話，掛著的是新的。
                if self.window.is_none() {
                    crate::a11y::detach();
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
                let options = if cfg!(target_os = "macos") { self.launch_options.clone() } else { Vec::new() };
                self.add_from_command_line(&[options, sources].concat());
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

    fn save_search_widget(&mut self) {
        if let Some(dir) = &self.search_data_dir {
            if let Err(e) = std::fs::write(dir.join("search_widget.txt"), self.search_widget.to_string()) {
                self.notice = Some(format!("無法儲存搜尋分頁的設定：{e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
