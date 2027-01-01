// qbt-rs — 主程式：介面的訊息與指令
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 「Tracker」分頁右鍵選單的項目（qBittorrent `TrackerListWidget::showTrackerListMenu`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerCommand {
    Add,
    Edit,
    Remove,
    Copy,
    /// 往上（先用）或往下移一層。
    MoveTier {
        up: bool,
    },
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
    /// 開關自動 torrent 管理。
    SetAutoManaged(bool),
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

/// 網頁介面啟動的結果。訊息要能複製，伺服器只有一個，所以用拿的。
#[derive(Clone)]
pub struct WebStarted(std::sync::Arc<std::sync::Mutex<Option<Result<crate::web::Server, String>>>>);

impl WebStarted {
    pub fn new(result: Result<crate::web::Server, String>) -> Self {
        WebStarted(std::sync::Arc::new(std::sync::Mutex::new(Some(result))))
    }

    pub fn take(&self) -> Option<Result<crate::web::Server, String>> {
        self.0.lock().ok()?.take()
    }
}

impl std::fmt::Debug for WebStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WebStarted")
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    /// 設定對話框的欄位。
    Settings(SettingsMessage),
    /// 每秒一次。
    Tick,
    /// 引擎啟動中，看它好了沒。
    Starting,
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
    /// 「內容」分頁與新增對話框的檔案清單各自排序。
    SortFiles(FileColumn),
    AddSortFiles(FileColumn),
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
    /// 「內容」分頁的優先度選單打開或關閉了。
    FileMenu(bool),

    OpenDialog(Box<Dialog>),
    OpenGlobalLimit {
        upload: bool,
    },
    CloseDialog,
    DialogSource(String),
    DialogSavePath(String),
    DialogCategory(String),
    DialogAutoManaged(bool),
    DialogStart(bool),
    DialogContentLayout(ContentLayout),
    DialogStopCondition(StopCondition),
    DialogDeleteFiles(bool),
    DialogValue(String),
    /// 按了路徑欄位的「瀏覽…」。
    Pick(Pick),
    /// 系統有檔案對話框：開啟它。
    PickReady(Pick),
    /// 檔案對話框關閉了（取消時沒有路徑），或是開不起來的原因。
    Picked(Pick, Result<Vec<PathBuf>, String>),
    /// 讀取新增對話框裡那個來源的檔案清單。
    AddLoadFiles,
    AddPreviewLoaded(u64, Result<TorrentPreview, BackendError>),
    AddToggleFile(usize),
    /// 全選（true）或全不選（false）。
    AddSelectAll(bool),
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
    /// 側欄分類的右鍵選單（對象是目前選取的分類）。
    Category(CategoryCommand),
    /// 側欄標籤的右鍵選單（對象是目前選取的標籤）。
    Tag(TagCommand),
    /// 分類對話框的名稱。
    CategoryName(String),
    CategoryPaths(CategoryPathsChange),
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
    /// 網頁介面。
    Web(crate::web::Event),
    WebStarted(WebStarted),
    /// 螢幕閱讀器。
    A11y(crate::a11y::Event),
    /// 鍵盤焦點移到（或離開）按鈕之類的元件。
    WidgetFocus(bool),
    /// 按了方向鍵，但是有焦點的元件不屬於任何一組（例如輸入框），或者已經沒有元件有焦點。
    NotInGroup {
        key: Named,
        focused: bool,
    },
    /// 開啟對話框前主畫面的焦點在哪裡。
    FocusSaved(Option<super::focus::Saved>),
    /// 從其他程式拖東西進視窗。
    Drop(DropEvent),
    /// 收到第幾個檔案之後過了一小段時間。
    DropCollected(usize),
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

/// 設定對話框（`Dialog::Settings`）裡改了一個欄位。
#[derive(Clone, Debug)]
pub enum SettingsMessage {
    QueueEnabled(bool),
    QueueLimit(QueueLimit, String),
    PeerProtocol(PeerProtocol),
    Encryption(EncryptionMode),
    ResolveCountries(bool),
    /// 「設定 → 進階」的 App 設定。
    Advanced(AdvancedChange),
    Page(SettingsPage),
    AutoTrackers(AutoTrackersChange),
    IpFilter(IpFilterChange),
    Connection(ConnectionChange),
    Speed(SpeedChange),
    Downloads(DownloadsChange),
    FileLog(FileLogChange),
    /// 上傳名額：`true` 是每個 torrent，`false` 是全部。
    UploadSlots(bool, String),
    /// 連線數上限：`true` 是每個 torrent，`false` 是全部。
    ConnectionLimits(bool, String),
}
