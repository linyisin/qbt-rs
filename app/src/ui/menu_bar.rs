// qbt-rs — 選單列與下拉選單（自行實作）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 選單結構與快捷鍵對照 qBittorrent 的 src/gui/mainwindow.ui 與 mainwindow.cpp。
// 還沒有實作的功能（搜尋引擎、RSS、Torrent 建立器等）先不放進選單，不顯示按了沒反應的項目。
//
// 為什麼不用 iced_aw::MenuBar（0.14.1，2026-11-17 用最小範例實測）：
//   它的 `Item::diff` 每次重建介面都會把「有下拉選單的項目」的狀態樹整個重設，
//   根項目的文字常常畫不出來（只剩底色），換成 container 也只是偶爾正常。
//   所以改成自己做：選單內容是資料（[`Entry`]），畫面和鍵盤操作都讀同一份資料；
//   下拉選單由 `ui::root` 疊在畫面最上層。
//
// 鍵盤：Alt+F／E／V／T／H 開啟選單（同 Windows 的「檔案(F)」慣例），上下鍵移動，
// 左右鍵切換選單或開關子選單，Enter／空白鍵執行，Esc 關閉。
//
// torrent 列表的右鍵選單（[`MenuId::Torrent`]）也用同一份資料與同一套鍵盤操作：
// 滑鼠右鍵（`context_area`）開在游標位置；列表有焦點時按 Menu 鍵或 Shift+F10
// （Windows 與 Qt 開啟右鍵選單的慣例）開在目前列的下方。都由 `ui::root` 疊在最上層。
// 這樣右鍵選單裡的操作（複製雜湊值、分類、標籤等）不必用滑鼠也能完成（WCAG 2.1.1）。

use iced::widget::{button, column, container, mouse_area, row, scrollable, space, Column as Col, Id, Row};
use iced::{Alignment, Element, Length, Padding, Point, Rectangle, Size};

use crate::a11y::tree::{Info, Role};
use crate::app::{
    Action, App, CategoryCommand, Dialog, MenuState, Message, RssMessage, RssSelection, SearchMessage, TagCommand,
    ThemePref,
};
use crate::format::UnitSystem;
use crate::model::Column;
use crate::theme::{self, size, IconTone};

use super::focusable::described;
use super::icons::{icon, Icon};
use super::widgets::{hline, label, small, text_width};

/// 視窗放不下、可以捲動的選單。
pub const MENU_SCROLL_ID: Id = Id::new("menu");

/// 選單列上的五個選單，加上 torrent 列表的右鍵選單。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    File,
    Edit,
    View,
    Tools,
    Help,
    /// torrent 列表的右鍵選單。不在選單列上，所以不在 [`MenuId::ALL`] 裡。
    Torrent,
    /// RSS 分頁 feed 列表的右鍵選單（qBittorrent `RSSWidget::displayRSSListMenu`）。
    RssFeed,
    /// RSS 分頁文章列表的右鍵選單（`RSSWidget::displayItemsListMenu`）。
    RssArticle,
    /// 側欄分類的右鍵選單（`CategoryFilterWidget::showMenu`）。
    Category,
    /// 側欄標籤的右鍵選單（`TagFilterWidget::showMenu`）。
    Tag,
    /// 詳細面板「使用者」分頁的右鍵選單（`PeerListWidget::showPeerListMenu`）。
    Peers,
    /// 詳細面板「Tracker」分頁的右鍵選單（`TrackerListWidget::showTrackerListMenu`）。
    Trackers,
    /// 執行紀錄的右鍵選單（`ExecutionLogWidget::displayContextMenu`）。
    Log,
    /// 表頭的右鍵選單：要顯示的欄位。
    Columns,
}

impl MenuId {
    pub const ALL: [MenuId; 5] = [MenuId::File, MenuId::Edit, MenuId::View, MenuId::Tools, MenuId::Help];

    pub fn title(self) -> &'static str {
        match self {
            MenuId::File => "檔案(F)",
            MenuId::Edit => "編輯(E)",
            MenuId::View => "檢視(V)",
            MenuId::Tools => "工具(T)",
            MenuId::Help => "說明(H)",
            MenuId::Torrent => "torrent",
            MenuId::RssFeed => "rss-feed",
            MenuId::RssArticle => "rss-article",
            MenuId::Category => "category",
            MenuId::Tag => "tag",
            MenuId::Peers => "peers",
            MenuId::Trackers => "trackers",
            MenuId::Log => "log",
            MenuId::Columns => "columns",
        }
    }

    /// Alt＋這個字母開啟選單。
    pub fn mnemonic(self) -> &'static str {
        match self {
            MenuId::File => "f",
            MenuId::Edit => "e",
            MenuId::View => "v",
            MenuId::Tools => "t",
            MenuId::Help => "h",
            // 沒有快捷字母；用 Menu 鍵或 Shift+F10 開啟。
            MenuId::Torrent
            | MenuId::RssFeed
            | MenuId::RssArticle
            | MenuId::Category
            | MenuId::Tag
            | MenuId::Peers
            | MenuId::Trackers
            | MenuId::Log
            | MenuId::Columns => "",
        }
    }

    /// 右鍵選單（不在選單列上）。
    pub fn is_context_menu(self) -> bool {
        !MenuId::ALL.contains(&self)
    }

    pub fn index(self) -> usize {
        MenuId::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    /// 往左右切換選單（循環）。右鍵選單不會切到選單列上的選單。
    pub fn step(self, forward: bool) -> MenuId {
        if self.is_context_menu() {
            return self;
        }
        let n = MenuId::ALL.len();
        let i = self.index();
        MenuId::ALL[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }
}

/// 選單裡的一個項目。
#[derive(Clone, Debug)]
pub enum Entry {
    /// 一般項目。`message` 為 `None` 時停用；`checked` 為 `Some` 時是可勾選的項目；
    /// `icon` 畫在勾號的位置（右鍵選單用）。
    Action {
        title: &'static str,
        shortcut: &'static str,
        message: Option<Message>,
        checked: Option<bool>,
        icon: Option<Icon>,
    },
    Submenu {
        title: &'static str,
        entries: Vec<Entry>,
    },
    /// 不能選的說明文字，例如「已選取 3 個 torrent」。
    Note(String),
    Separator,
}

impl Entry {
    fn action(title: &'static str, shortcut: &'static str, message: Option<Message>) -> Entry {
        Entry::Action { title, shortcut, message, checked: None, icon: None }
    }

    fn with_icon(glyph: Icon, title: &'static str, shortcut: &'static str, message: Option<Message>) -> Entry {
        Entry::Action { title, shortcut, message, checked: None, icon: Some(glyph) }
    }

    fn check(title: &'static str, checked: bool, message: Message) -> Entry {
        Entry::Action { title, shortcut: "", message: Some(message), checked: Some(checked), icon: None }
    }

    /// 鍵盤可以停在這一項嗎（分隔線與停用的項目跳過）。
    pub fn is_focusable(&self) -> bool {
        match self {
            Entry::Action { message, .. } => message.is_some(),
            Entry::Submenu { .. } => true,
            Entry::Note(_) | Entry::Separator => false,
        }
    }

    /// 這一項在選單裡的高度。
    pub fn height(&self) -> f32 {
        match self {
            Entry::Separator => SEPARATOR_HEIGHT,
            _ => size::MENU_ITEM_HEIGHT,
        }
    }
}

/// 分隔線的高度：上下各 4px 留白＋1px 線。
const SEPARATOR_HEIGHT: f32 = size::SPACE_1 * 2.0 + size::DIVIDER;

/// 選單的內容。依目前的選取與設定決定哪些項目可用、哪些有勾號。
pub fn entries(app: &App, menu: MenuId) -> Vec<Entry> {
    let has_selection = !app.selection.is_empty();
    let on = |action: Action, enabled: bool| (has_selection && enabled).then(|| Message::Do(action));
    let caps = app.capabilities;
    let settings = app.settings;

    match menu {
        MenuId::File => vec![
            Entry::action(
                "新增 torrent 檔案…",
                "Ctrl+O",
                Some(Message::OpenDialog(Box::new(app.new_add_dialog(false)))),
            ),
            Entry::action(
                "新增 torrent 連結…",
                "Ctrl+Shift+O",
                Some(Message::OpenDialog(Box::new(app.new_add_dialog(true)))),
            ),
            Entry::Separator,
            Entry::action("結束", "Ctrl+Q", Some(Message::Exit)),
        ],
        MenuId::Edit => vec![
            Entry::action("開始", "Ctrl+S", on(Action::Start, app.selection_any(|t| t.stopped))),
            Entry::action("停止", "Ctrl+P", on(Action::Stop, app.selection_any(|t| !t.stopped))),
            Entry::action("強制開始", "Ctrl+M", on(Action::ForceStart, caps.force_start)),
            Entry::Separator,
            Entry::action("移除…", "Delete", on(Action::Remove, true)),
            Entry::action("強制重新檢查", "Ctrl+R", on(Action::Recheck, caps.recheck)),
            Entry::action("強制重新宣告", "", on(Action::Reannounce, caps.reannounce)),
            Entry::Separator,
            Entry::action("移到佇列頂端", "Ctrl+Shift++", on(Action::QueueTop, caps.queue)),
            Entry::action("佇列上移", "Ctrl++", on(Action::QueueUp, caps.queue)),
            Entry::action("佇列下移", "Ctrl+-", on(Action::QueueDown, caps.queue)),
            Entry::action("移到佇列底端", "Ctrl+Shift+-", on(Action::QueueBottom, caps.queue)),
            Entry::Separator,
            Entry::action("全選", "Ctrl+A", (!app.order.is_empty()).then_some(Message::Do(Action::SelectAll))),
        ],
        MenuId::View => vec![
            Entry::check("工具列", settings.show_toolbar, Message::ToggleToolbar),
            Entry::check("狀態列", settings.show_status_bar, Message::ToggleStatusBar),
            Entry::check("篩選側欄", settings.show_sidebar, Message::ToggleSidebar),
            Entry::check("詳細面板", settings.show_details, Message::ToggleDetails),
            // qBittorrent「檢視 → 在標題列顯示速度」。
            Entry::check("在標題列顯示速度", settings.speed_in_title, Message::ToggleSpeedInTitle),
            Entry::Separator,
            Entry::Submenu {
                title: "主題",
                entries: vec![
                    Entry::check("跟隨系統", settings.theme == ThemePref::System, Message::SetTheme(ThemePref::System)),
                    Entry::check("淺色", settings.theme == ThemePref::Light, Message::SetTheme(ThemePref::Light)),
                    Entry::check("深色", settings.theme == ThemePref::Dark, Message::SetTheme(ThemePref::Dark)),
                ],
            },
            Entry::Submenu {
                title: "單位",
                entries: vec![
                    Entry::check(
                        "二進位（KiB、MiB、GiB）",
                        settings.units == UnitSystem::Binary,
                        Message::SetUnits(UnitSystem::Binary),
                    ),
                    Entry::check(
                        "十進位（KB、MB、GB）",
                        settings.units == UnitSystem::Decimal,
                        Message::SetUnits(UnitSystem::Decimal),
                    ),
                ],
            },
            // qBittorrent 只能在表頭按右鍵；放進選單，鍵盤也開得到。
            Entry::action(
                "顯示的欄位…",
                "",
                (app.page == crate::app::Page::Transfers).then_some(Message::OpenColumnMenu),
            ),
            Entry::check("減少動態效果", settings.reduce_motion, Message::SetReduceMotion(!settings.reduce_motion)),
            Entry::Separator,
            // qBittorrent「檢視 → 執行紀錄」：顯示分頁，以及要顯示哪幾類訊息（分頁關閉時停用）。
            Entry::Submenu { title: "執行紀錄", entries: log_view_entries(app) },
            // qBittorrent「檢視 → 搜尋引擎」：顯示或隱藏搜尋分頁。
            Entry::check("搜尋引擎", app.search_widget, Message::Search(SearchMessage::ToggleWidget)),
            // qBittorrent「檢視 → RSS 閱讀器」：顯示或隱藏 RSS 分頁。
            Entry::check("RSS 閱讀器", app.rss.settings.show_widget, Message::Rss(RssMessage::ToggleWidget)),
            Entry::Separator,
            // qBittorrent「檢視 → 統計」。
            Entry::action("統計…", "Ctrl+I", Some(Message::OpenDialog(Box::new(Dialog::Statistics)))),
            Entry::Separator,
            // qBittorrent「檢視 → 鎖定 qBittorrent」（Ctrl+L），密碼的設定與清除在它的子選單。
            Entry::action("鎖定 qbt-rs", "Ctrl+L", Some(Message::Lock)),
            Entry::Submenu {
                title: "鎖定密碼",
                entries: vec![
                    Entry::action("設定密碼…", "", Some(Message::OpenLockPassword)),
                    Entry::action(
                        "清除密碼…",
                        "",
                        app.lock_password.is_some().then_some(Message::OpenClearLockPassword),
                    ),
                ],
            },
        ],
        MenuId::Tools => vec![
            // qBittorrent「工具 → Torrent 製作工具」。
            Entry::action("製作 torrent…", "", Some(Message::Creator(crate::app::CreatorMessage::Open))),
            Entry::Separator,
            Entry::action("設定…", "Alt+O", Some(Message::OpenDialog(Box::new(app.new_settings_dialog())))),
            // qBittorrent 只放在 RSS 分頁的按鈕；放進選單，鍵盤（Alt+T）也開得到。
            Entry::action("RSS 下載器…", "", Some(Message::Rss(RssMessage::OpenDownloader))),
            // 同上：qBittorrent 只放在搜尋分頁的按鈕。
            Entry::action("搜尋來源…", "", Some(Message::Search(SearchMessage::OpenSources))),
            Entry::Separator,
            // qBittorrent「工具 → 下載完成後」。
            Entry::Submenu {
                title: "下載完成後",
                entries: crate::power::AutoAction::ALL
                    .into_iter()
                    .map(|a| Entry::Action {
                        title: a.label(),
                        shortcut: "",
                        message: a.available().then_some(Message::SetAutoAction(a)),
                        checked: Some(app.auto_action == a),
                        icon: None,
                    })
                    .collect(),
            },
            Entry::Separator,
            Entry::action("全域下載速率限制…", "", Some(Message::OpenGlobalLimit { upload: false })),
            Entry::action("全域上傳速率限制…", "", Some(Message::OpenGlobalLimit { upload: true })),
            Entry::Action {
                title: "替代速率限制",
                shortcut: "",
                message: caps.alt_speed.then_some(Message::ToggleAltSpeed),
                checked: Some(app.session.alt_speed_enabled),
                icon: None,
            },
        ],
        MenuId::Help => vec![Entry::action("關於 qbt-rs", "", Some(Message::OpenDialog(Box::new(Dialog::About))))],
        MenuId::Torrent => torrent_entries(app),
        MenuId::RssFeed => rss_feed_entries(app),
        MenuId::Category => category_entries(app),
        MenuId::Tag => tag_entries(app),
        MenuId::Peers => peer_entries(app),
        MenuId::Trackers => tracker_entries(app),
        MenuId::Log => log_entries(app),
        MenuId::Columns => column_entries(app),
        MenuId::RssArticle => rss_article_entries(app),
    }
}

/// RSS feed 列表的右鍵選單。和 qBittorrent 的差異：選到固定的「全部／未讀」時也放「新增資料夾」
/// （qBittorrent 只在點到空白處時才有），鍵盤使用者才有辦法新增最上層的資料夾。
/// 側欄分類的右鍵選單，項目與順序同 qBittorrent `CategoryFilterWidget::showMenu`：選的是真的分類
/// （不是「全部」「未分類」）才有新增子分類、編輯、移除；最後四項對列表上看得到的 torrent。
fn category_entries(app: &App) -> Vec<Entry> {
    let cat = |c: CategoryCommand| Some(Message::Category(c));
    let real = app.filter.category.as_deref().is_some_and(|c| !c.is_empty());
    let any_visible = !app.order.is_empty();
    let mut list = vec![Entry::with_icon(Icon::FolderPlus, "新增分類…", "", cat(CategoryCommand::Add))];
    if real {
        list.extend([
            Entry::with_icon(Icon::FolderPlus, "新增子分類…", "", cat(CategoryCommand::AddSubcategory)),
            Entry::with_icon(Icon::Pencil, "編輯分類…", "", cat(CategoryCommand::Edit)),
            Entry::with_icon(Icon::Close, "移除分類", "", cat(CategoryCommand::Remove)),
        ]);
    }
    let has_unused = app.counts.categories.iter().any(|(_, n)| *n == 0);
    list.extend([
        Entry::with_icon(
            Icon::Close,
            "移除未使用的分類",
            "",
            if has_unused { cat(CategoryCommand::RemoveUnused) } else { None },
        ),
        Entry::Separator,
        Entry::with_icon(
            Icon::Play,
            "開始 torrent",
            "",
            any_visible.then(|| Message::Category(CategoryCommand::StartTorrents)),
        ),
        Entry::with_icon(
            Icon::Zap,
            "強制開始 torrent",
            "",
            any_visible.then(|| Message::Category(CategoryCommand::ForceStartTorrents)),
        ),
        Entry::with_icon(
            Icon::Pause,
            "停止 torrent",
            "",
            any_visible.then(|| Message::Category(CategoryCommand::StopTorrents)),
        ),
        Entry::with_icon(
            Icon::Trash,
            "移除 torrent…",
            "",
            any_visible.then(|| Message::Category(CategoryCommand::RemoveTorrents)),
        ),
    ]);
    list
}

/// 側欄標籤的右鍵選單，項目與順序同 qBittorrent `TagFilterWidget::showMenu`：選的是真的標籤
/// （不是「全部」「無標籤」）才有「移除標籤」；最後四項對列表上看得到的 torrent。
fn tag_entries(app: &App) -> Vec<Entry> {
    let tag = |c: TagCommand| Some(Message::Tag(c));
    let real = app.filter.tag.as_deref().is_some_and(|t| !t.is_empty());
    let any_visible = !app.order.is_empty();
    let mut list = vec![Entry::with_icon(Icon::Plus, "新增標籤…", "", tag(TagCommand::Add))];
    if real {
        list.push(Entry::with_icon(Icon::Close, "移除標籤", "", tag(TagCommand::Remove)));
    }
    let has_unused = app.counts.tags.iter().any(|(_, n)| *n == 0);
    list.extend([
        Entry::with_icon(
            Icon::Close,
            "移除未使用的標籤",
            "",
            if has_unused { tag(TagCommand::RemoveUnused) } else { None },
        ),
        Entry::Separator,
        Entry::with_icon(Icon::Play, "開始 torrent", "", any_visible.then(|| Message::Tag(TagCommand::StartTorrents))),
        Entry::with_icon(
            Icon::Zap,
            "強制開始 torrent",
            "",
            any_visible.then(|| Message::Tag(TagCommand::ForceStartTorrents)),
        ),
        Entry::with_icon(Icon::Pause, "停止 torrent", "", any_visible.then(|| Message::Tag(TagCommand::StopTorrents))),
        Entry::with_icon(
            Icon::Trash,
            "移除 torrent…",
            "",
            any_visible.then(|| Message::Tag(TagCommand::RemoveTorrents)),
        ),
    ]);
    list
}

/// 要顯示哪些欄位。名稱欄不能隱藏。
fn column_entries(app: &App) -> Vec<Entry> {
    let entry = |state: &crate::app::ColumnState| {
        let column = state.column;
        Entry::Action {
            title: if column == Column::QueuePosition { "#（佇列位置）" } else { column.title() },
            shortcut: "",
            message: column.can_hide().then_some(Message::ToggleColumn(column)),
            checked: Some(state.visible),
            icon: None,
        }
    };
    app.columns.iter().map(entry).collect()
}

/// 「檢視 → 執行紀錄」的子選單。
fn log_view_entries(app: &App) -> Vec<Entry> {
    use crate::app::LogMessage;
    let log = &app.log_page;
    let mut list = vec![Entry::check("顯示", log.enabled, Message::Log(LogMessage::Toggle)), Entry::Separator];
    for kind in crate::log::MsgType::ALL {
        list.push(Entry::Action {
            title: kind.label(),
            shortcut: "",
            message: log.enabled.then_some(Message::Log(LogMessage::ToggleType(kind))),
            checked: Some(log.types.contains(kind)),
            icon: None,
        });
    }
    list
}

/// 執行紀錄的右鍵選單：「複製」只在有選取時出現（同 qBittorrent），「清除」只清掉畫面上的。
fn log_entries(app: &App) -> Vec<Entry> {
    use crate::app::LogMessage;
    let mut list = Vec::new();
    if !app.log_page.selection.is_empty() {
        list.push(Entry::with_icon(Icon::Copy, "複製", "Ctrl+C", Some(Message::Log(LogMessage::Copy))));
    }
    list.push(Entry::with_icon(Icon::Trash, "清除", "", Some(Message::Log(LogMessage::Clear))));
    list
}

/// 「Tracker」分頁的右鍵選單（qBittorrent `TrackerListWidget::showTrackerListMenu`：有選取時才有編輯、
/// 移除、複製；停止的 torrent 沒有重新宣告）。
fn tracker_entries(app: &App) -> Vec<Entry> {
    use crate::app::TrackerCommand as T;
    let tr = |c: T| Some(Message::Trackers(c));
    let Some(t) = app.current() else { return Vec::new() };
    let has_selection = !app.tracker_list.selected.is_empty();
    let mut list = vec![Entry::with_icon(Icon::Plus, "新增 tracker…", "", tr(T::Add))];
    if has_selection {
        list.extend([
            Entry::with_icon(Icon::Pencil, "編輯 tracker 網址…", "F2", tr(T::Edit)),
            Entry::with_icon(Icon::Close, "移除 tracker", "Delete", tr(T::Remove)),
            Entry::with_icon(Icon::Copy, "複製 tracker 網址", "Ctrl+C", tr(T::Copy)),
        ]);
        // qBittorrent 是清單旁邊的兩個按鈕；全部都在最上面一層時不能再往上。
        let picked = |t: &&crate::model::TrackerEntry| app.tracker_list.selected.contains(&t.url);
        let can_go_up = t.trackers.iter().filter(picked).any(|t| t.tier > 0);
        let up = tr(T::MoveTier { up: true }).filter(|_| can_go_up);
        list.extend([
            Entry::Separator,
            Entry::with_icon(Icon::ArrowUp, "往上移一層（先使用）", "", up),
            Entry::with_icon(Icon::ArrowDown, "往下移一層", "", tr(T::MoveTier { up: false })),
            Entry::Separator,
        ]);
    }
    if !t.stopped {
        if has_selection {
            list.push(Entry::with_icon(Icon::Refresh, "對選取的 tracker 強制重新宣告", "", tr(T::ReannounceSelected)));
        }
        list.push(Entry::Separator);
        list.push(Entry::with_icon(Icon::Refresh, "對全部強制重新宣告", "", tr(T::ReannounceAll)));
    }
    list
}

/// 「使用者」分頁的右鍵選單（qBittorrent `PeerListWidget::showPeerListMenu`，順序與快捷鍵相同）。
fn peer_entries(app: &App) -> Vec<Entry> {
    use crate::app::PeerCommand;
    let has_selection = !app.peer_list.selected.is_empty();
    let can_add = app.current().is_some() && app.add_peers_blocked().is_none();
    vec![
        Entry::with_icon(Icon::Plus, "新增使用者…", "", can_add.then_some(Message::Peers(PeerCommand::Add))),
        Entry::with_icon(
            Icon::Copy,
            "複製 IP:連接埠",
            "Ctrl+C",
            has_selection.then_some(Message::Peers(PeerCommand::Copy)),
        ),
        Entry::Separator,
        Entry::with_icon(
            Icon::Close,
            "永久封鎖使用者…",
            "Delete",
            has_selection.then_some(Message::Peers(PeerCommand::Ban)),
        ),
    ]
}

fn rss_feed_entries(app: &App) -> Vec<Entry> {
    let session = &app.rss.session;
    let path = app.rss_selected_path();
    let is_item = matches!(app.rss_page.selection, RssSelection::Item(_));
    let is_folder = session.is_folder(path);
    let has_feeds = session.feeds_under(path).next().is_some();
    let rss = |m: RssMessage| Some(Message::Rss(m));
    let mut list = vec![
        Entry::with_icon(Icon::Refresh, "更新", "F5", if has_feeds { rss(RssMessage::RefreshSelected) } else { None }),
        Entry::with_icon(
            Icon::Check,
            "標為已讀",
            "",
            if session.unread_count(path) > 0 { rss(RssMessage::MarkRead) } else { None },
        ),
        Entry::Separator,
    ];
    if is_item {
        list.push(Entry::with_icon(Icon::Pencil, "重新命名…", "F2", rss(RssMessage::Rename)));
        // qBittorrent 用拖放搬移；選單項目讓鍵盤也能做到。
        list.push(Entry::with_icon(Icon::Move, "移到資料夾…", "", rss(RssMessage::MoveTo)));
        list.push(Entry::with_icon(Icon::Trash, "刪除…", "Delete", rss(RssMessage::Delete)));
        list.push(Entry::Separator);
    }
    if is_folder {
        list.push(Entry::with_icon(Icon::Folder, "新增資料夾…", "", rss(RssMessage::NewFolder)));
    }
    list.push(Entry::with_icon(Icon::Plus, "新增訂閱…", "", rss(RssMessage::NewFeed)));
    if is_item && !is_folder {
        list.push(Entry::Separator);
        list.push(Entry::with_icon(Icon::Settings, "Feed 選項…", "", rss(RssMessage::FeedOptions)));
        list.push(Entry::with_icon(Icon::Copy, "複製 feed 網址", "", rss(RssMessage::CopyFeedUrl)));
    }
    if !is_item {
        list.push(Entry::Separator);
        list.push(Entry::with_icon(
            Icon::Refresh,
            "全部更新",
            "",
            if has_feeds { rss(RssMessage::RefreshAll) } else { None },
        ));
    }
    list
}

/// RSS 文章的右鍵選單：下載 torrent、開啟新聞網址（各自在文章有對應連結時才能按）。
fn rss_article_entries(app: &App) -> Vec<Entry> {
    let Some((feed, article)) = app.rss_current_article() else {
        return vec![Entry::Note("沒有選取的文章".into())];
    };
    let can_open = article.link.starts_with("http://") || article.link.starts_with("https://");
    vec![
        Entry::with_icon(
            Icon::ArrowDown,
            "下載 torrent",
            "Enter",
            (!article.torrent_url.is_empty())
                .then(|| Message::Rss(RssMessage::DownloadArticle(feed.uid.clone(), article.id.clone()))),
        ),
        Entry::with_icon(
            Icon::Globe,
            "開啟新聞網址",
            "",
            can_open.then(|| Message::Rss(RssMessage::OpenLink(article.link.clone()))),
        ),
    ]
}

/// 列表的右鍵選單，項目對照 qBittorrent 的 `TransferListWidget::displayListMenu()`。
/// 後端不支援的操作直接停用。
fn torrent_entries(app: &App) -> Vec<Entry> {
    let caps = app.capabilities;
    let any = !app.selection.is_empty();
    let on = |action: Action, enabled: bool| (any && enabled).then(|| Message::Do(action));
    let can_start = app.selection_any(|t| t.stopped);
    let can_stop = app.selection_any(|t| !t.stopped);
    let has_tags = app.selection_any(|t| !t.tags.is_empty());
    let has_category = app.selection_any(|t| !t.category.is_empty());
    // 同 qBittorrent：選取的 torrent 裡有任何一個有該版本的雜湊值才能複製。
    let has_v1 = app.selection_any(|t| t.info_hash_v1.is_some());
    let has_v2 = app.selection_any(|t| t.info_hash_v2.is_some());
    let count = app.selection.len();

    let mut list = Vec::new();
    if count > 1 {
        list.push(Entry::Note(format!("已選取 {count} 個 torrent")));
        list.push(Entry::Separator);
    }
    list.extend([
        Entry::with_icon(Icon::Play, "開始", "Ctrl+S", on(Action::Start, can_start)),
        Entry::with_icon(Icon::Pause, "停止", "Ctrl+P", on(Action::Stop, can_stop)),
        Entry::with_icon(Icon::Zap, "強制開始", "Ctrl+M", on(Action::ForceStart, caps.force_start)),
        Entry::Separator,
        Entry::with_icon(Icon::Trash, "移除…", "Delete", on(Action::Remove, true)),
        Entry::Separator,
        Entry::with_icon(Icon::Move, "搬移儲存位置…", "", on(Action::Move, caps.move_storage)),
        Entry::with_icon(Icon::Pencil, "重新命名…", "F2", on(Action::Rename, count == 1)),
        Entry::with_icon(Icon::Folder, "設定新分類…", "", on(Action::NewCategory, true)),
        Entry::with_icon(Icon::Close, "取消分類", "", on(Action::SetCategory(String::new()), has_category)),
        Entry::with_icon(Icon::Tag, "新增標籤…", "", on(Action::AddTag, true)),
        Entry::with_icon(Icon::Close, "移除所有標籤", "", on(Action::RemoveAllTags, has_tags)),
        Entry::Separator,
        // 同 qBittorrent：在分類、標籤之後。
        Entry::with_icon(Icon::Settings, "Torrent 選項…", "", on(Action::TorrentOptions, true)),
        Entry::with_icon(Icon::ArrowDown, "限制下載速率…", "", on(Action::LimitDownload, caps.per_torrent_limits)),
        Entry::with_icon(Icon::ArrowUp, "限制上傳速率…", "", on(Action::LimitUpload, caps.per_torrent_limits)),
        Entry::with_icon(Icon::Gauge, "分享限制…", "", on(Action::ShareLimits, caps.share_limits)),
        Entry::Separator,
        Entry::with_icon(Icon::Refresh, "強制重新檢查", "Ctrl+R", on(Action::Recheck, caps.recheck)),
        Entry::with_icon(Icon::Tracker, "強制重新宣告", "", on(Action::Reannounce, caps.reannounce)),
        Entry::Separator,
    ]);
    // 不一致時顯示沒勾，按下去全部開啟。
    let auto = any && !app.selection_any(|t| !t.auto_managed);
    list.push(Entry::check("自動 torrent 管理", auto, Message::Do(Action::SetAutoManaged(!auto))));
    // 同 qBittorrent `TransferListWidget::displayListMenu`：選取的裡面有還沒下載完的才顯示；
    // 勾選狀態看那些還沒下載完的（qBittorrent 不一致時顯示半勾，這裡顯示沒勾，按下去全部開啟）。
    let unfinished: Vec<_> = app.selection_unfinished().collect();
    if caps.piece_order && !unfinished.is_empty() {
        let sequential = unfinished.iter().all(|t| t.sequential);
        let first_last = unfinished.iter().all(|t| t.first_last_piece);
        list.extend([
            Entry::check("依順序下載", sequential, Message::Do(Action::SetSequential(!sequential))),
            Entry::check("先下載第一和最後一塊", first_last, Message::Do(Action::SetFirstLastPiece(!first_last))),
            Entry::Separator,
        ]);
    }
    // 同 qBittorrent：選取的全部都下載完、且有 metadata 時才顯示「超級做種模式」。
    if caps.super_seeding && count > 0 && unfinished.is_empty() && app.selection_any(|t| t.has_metadata) {
        let on_all = app.selection.iter().filter_map(|id| app.torrent(id)).all(|t| t.super_seeding);
        list.extend([
            Entry::check("超級做種模式", on_all, Message::Do(Action::SetSuperSeeding(!on_all))),
            Entry::Separator,
        ]);
    }
    list.extend([
        Entry::with_icon(Icon::Copy, "複製名稱", "", on(Action::CopyName, true)),
        Entry::with_icon(Icon::Copy, "複製資訊雜湊值 v1", "", on(Action::CopyHash, has_v1)),
        Entry::with_icon(Icon::Copy, "複製資訊雜湊值 v2", "", on(Action::CopyHashV2, has_v2)),
        Entry::with_icon(Icon::Copy, "複製儲存路徑", "", on(Action::CopySavePath, true)),
        // 同 qBittorrent：最後一項，要有 metadata（磁力連結還在找 metadata 時不能匯出）。
        Entry::with_icon(
            Icon::Copy,
            "匯出 .torrent…",
            "",
            on(Action::ExportTorrent, app.selection_any(|t| t.has_metadata)),
        ),
    ]);
    list
}

/// 從 `from` 往前或往後找下一個鍵盤可以停的項目（循環）；沒有就回傳 `None`。
pub fn next_focusable(entries: &[Entry], from: Option<usize>, forward: bool) -> Option<usize> {
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let mut index = match (from, forward) {
        (None, true) => n - 1,
        (None, false) => 0,
        (Some(i), _) => i.min(n - 1),
    };
    for _ in 0..n {
        index = if forward { (index + 1) % n } else { (index + n - 1) % n };
        if entries[index].is_focusable() {
            return Some(index);
        }
    }
    None
}

// ───────────────────────────── 位置計算 ─────────────────────────────

/// 根項目的寬度：文字估計寬度＋左右內距。用固定寬度，下拉選單才能精確對齊在根項目正下方。
pub fn root_width(menu: MenuId) -> f32 {
    (text_width(menu.title(), size::TEXT_TABLE, false) + size::SPACE_2 * 2.0).ceil()
}

/// 下拉選單左上角的 x 座標（視窗座標）。
pub fn dropdown_x(menu: MenuId) -> f32 {
    size::SPACE_1 + MenuId::ALL[..menu.index()].iter().map(|m| root_width(*m)).sum::<f32>()
}

/// 選單裡第 `index` 項上緣距離選單內容頂端的位置。
pub fn entry_offset(entries: &[Entry], index: usize) -> f32 {
    entries[..index.min(entries.len())].iter().map(Entry::height).sum()
}

/// 選單面板的大小（含上下內距）。
pub fn panel_size(entries: &[Entry]) -> Size {
    Size::new(size::MENU_WIDTH, entry_offset(entries, entries.len()) + size::SPACE_1 * 2.0)
}

/// 用鍵盤開啟的右鍵選單放在哪裡（左上角，視窗座標）。`row` 是目前列在視窗裡的範圍。
/// 放在列的下方、從列的左邊往右縮一格；下面放不下就改放在列的上方，兩邊都放不下就貼齊視窗
/// 底部；不會超出視窗左右兩邊。
pub fn place_below_row(row: Rectangle, menu: Size, window: Size) -> (f32, f32) {
    let x = (row.x + size::SPACE_4).min(window.width - menu.width).max(0.0);
    let below = row.y + row.height;
    let y = if below + menu.height <= window.height {
        below
    } else if row.y - menu.height >= 0.0 {
        row.y - menu.height
    } else {
        (window.height - menu.height).max(0.0)
    };
    (x, y)
}

/// 目前列（鍵盤游標所在，沒有就用第一個選取的）在視窗裡的範圍。列捲出畫面時，夾在列表的
/// 可見範圍內。還不知道列表位置時（還沒收到捲動回報），用選單列下方當作列表的頂端。
fn current_row_bounds(app: &App) -> Rectangle {
    let view = app.table_viewport.unwrap_or(Rectangle {
        x: 0.0,
        y: size::MENU_BAR_HEIGHT + size::HEADER_HEIGHT,
        width: app.window_size.width,
        height: (app.window_size.height - size::MENU_BAR_HEIGHT - size::HEADER_HEIGHT).max(size::ROW_HEIGHT),
    });
    let index = app
        .cursor
        .as_ref()
        .filter(|id| app.selection.contains(*id))
        .or_else(|| app.order.iter().find(|id| app.selection.contains(*id)))
        .and_then(|id| app.order.iter().position(|o| o == id))
        .unwrap_or(0);
    let top = view.y + index as f32 * size::ROW_HEIGHT - app.scroll.y;
    let top = top.clamp(view.y, (view.y + view.height - size::ROW_HEIGHT).max(view.y));
    Rectangle { x: view.x, y: top, width: view.width, height: size::ROW_HEIGHT }
}

/// 滑鼠右鍵開啟的選單：左上角在游標，放不下就往左、往上移。
pub fn place_at(at: Point, menu: Size, window: Size) -> (f32, f32) {
    ((at.x).min(window.width - menu.width).max(0.0), (at.y).min(window.height - menu.height).max(0.0))
}

/// 視窗放不下的選單，鍵盤停的那一項看不到時要捲到哪裡。
pub fn scroll_to_show(list: &[Entry], state: &MenuState, window: Size) -> Option<f32> {
    let view = window.height - size::SPACE_1 * 2.0;
    let index = state.highlight.filter(|_| panel_size(list).height > window.height && state.sub.is_none())?;
    let (top, bottom) = (entry_offset(list, index), entry_offset(list, index + 1));
    if top < state.scroll {
        Some(top)
    } else if bottom > state.scroll + view {
        Some(bottom - view)
    } else {
        None
    }
}

/// 側欄裡選取的分類那一列的位置（側欄沒有記錄捲動位置，假設沒有捲動），照 `ui::root` 與
/// `ui::sidebar` 的版面：選單列、工具列、分頁列（各加 1px 分隔線），再來是「狀態」標題與 14 項、
/// 「分類」標題，最後是分類區段的第幾項。
fn category_row_bounds(app: &App) -> Rectangle {
    let index = match app.filter.category.as_deref() {
        None => 0,
        Some("") => 1,
        Some(c) => 2 + app.counts.categories.iter().position(|(name, _)| name == c).unwrap_or(0),
    };
    sidebar_row_bounds(app, 2, crate::model::StatusFilter::ALL.len() + index)
}

/// 側欄裡選取的標籤那一列（在狀態、分類兩區下面）。
fn tag_row_bounds(app: &App) -> Rectangle {
    let index = match app.filter.tag.as_deref() {
        None => 0,
        Some("") => 1,
        Some(t) => 2 + app.counts.tags.iter().position(|(name, _)| name == t).unwrap_or(0),
    };
    let rows_before = crate::model::StatusFilter::ALL.len() + 2 + app.counts.categories.len();
    sidebar_row_bounds(app, 3, rows_before + index)
}

/// 側欄第 `rows` 列（從第一區的第一列起算），上面有 `sections` 個區段標題。
fn sidebar_row_bounds(app: &App, sections: usize, rows: usize) -> Rectangle {
    let mut top = size::MENU_BAR_HEIGHT + 1.0;
    if app.settings.show_toolbar {
        top += size::TOOLBAR_HEIGHT + 1.0;
    }
    if app.rss.settings.show_widget || app.search_widget {
        top += size::TAB_BAR_HEIGHT;
    }
    // 區段標題：上下內距＋一行小字（iced 預設行高 1.3），再加列與列之間的 1px。
    let section = size::SPACE_3 + size::TEXT_SMALL * 1.3 + size::SPACE_1 + 1.0;
    let pitch = size::SIDEBAR_ITEM_HEIGHT + 1.0;
    top += section * sections as f32 + rows as f32 * pitch;
    let top = top.min(app.window_size.height - size::SIDEBAR_ITEM_HEIGHT);
    Rectangle { x: 0.0, y: top, width: size::SIDEBAR_WIDTH, height: size::SIDEBAR_ITEM_HEIGHT }
}

/// RSS 列表裡目前項目所在的列（鍵盤開啟右鍵選單時放在它下面）。`viewport` 是列表的位置與捲動量，
/// `index` 是第幾列，`row_height` 含列與列之間的 1px 間距。
fn rss_row_bounds(viewport: Option<(Rectangle, f32)>, index: usize, row_height: f32, window: Size) -> Rectangle {
    let (view, offset) = viewport
        .unwrap_or((Rectangle { x: 0.0, y: window.height / 3.0, width: window.width, height: row_height }, 0.0));
    let top = view.y + size::SPACE_1 + index as f32 * row_height - offset;
    let top = top.clamp(view.y, (view.y + view.height - row_height).max(view.y));
    Rectangle { x: view.x, y: top, width: view.width, height: row_height }
}

// ───────────────────────────── 畫面 ─────────────────────────────

/// 選單列。開著選單時，滑鼠移到別的根項目就直接切換過去（桌面選單的慣例）。
pub fn view(app: &App) -> Element<'_, Message> {
    let open = app.menu.map(|m| m.root);
    let mut bar: Row<'_, Message> = row![].align_y(Alignment::Center);
    for menu in MenuId::ALL {
        let is_open = open == Some(menu);
        let root = button(container(label(menu.title())).center_x(Length::Fill))
            .width(Length::Fixed(root_width(menu)))
            .height(Length::Fixed(size::MENU_BAR_HEIGHT - size::SPACE_1))
            .padding(0)
            .style(if is_open { theme::menu_root_open } else { theme::menu_root })
            .on_press(if is_open { Message::MenuClose } else { Message::MenuOpen(menu) });
        let root = mouse_area(root).on_enter(Message::MenuHover(menu));
        bar = bar.push(described(root, Info::new(Role::MenuItem)));
    }
    container(bar)
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_BAR_HEIGHT))
        .padding([0.0, size::SPACE_1])
        .center_y(Length::Fixed(size::MENU_BAR_HEIGHT))
        .style(theme::surface(theme::Surface::Base))
        .into()
}

/// 開著的下拉選單（含子選單），已經放在正確的位置上；由 `ui::root` 疊在最上層。
pub fn dropdown(app: &App, state: MenuState) -> Element<'_, Message> {
    let list = entries(app, state.root);
    let (x, y) = if let Some(at) = state.at {
        place_at(at, panel_size(&list), app.window_size)
    } else if state.root == MenuId::Columns {
        let header = app.table_viewport.map_or(0.0, |view| view.y);
        place_at(Point::new(current_row_bounds(app).x + size::SPACE_4, header), panel_size(&list), app.window_size)
    } else if state.root == MenuId::Torrent {
        place_below_row(current_row_bounds(app), panel_size(&list), app.window_size)
    } else if state.root == MenuId::RssFeed {
        let mut order = vec![RssSelection::All, RssSelection::Unread];
        order.extend(app.rss.session.tree_order().into_iter().map(|(p, _)| RssSelection::Item(p)));
        let index = order.iter().position(|s| *s == app.rss_page.selection).unwrap_or(0);
        let row = rss_row_bounds(app.rss_page.feed_viewport, index, size::SIDEBAR_ITEM_HEIGHT + 1.0, app.window_size);
        place_below_row(row, panel_size(&list), app.window_size)
    } else if state.root == MenuId::Category {
        // 鍵盤開啟：放在側欄裡選取的分類那一列下面（側欄沒有記錄捲動位置，用列的順序估計）。
        place_below_row(category_row_bounds(app), panel_size(&list), app.window_size)
    } else if state.root == MenuId::Tag {
        place_below_row(tag_row_bounds(app), panel_size(&list), app.window_size)
    } else if state.root == MenuId::Peers {
        // 鍵盤開啟：放在選取的那個使用者下面。詳細面板沒有記錄自己的位置，用列表的位置往下推：
        // 列表底下是水平捲軸與分隔線，再來是分頁列與表頭（使用者表格沒有記錄捲動位置，假設沒有捲動）。
        let view = app.table_viewport.unwrap_or(Rectangle {
            x: 0.0,
            y: app.window_size.height * 0.4,
            width: app.window_size.width,
            height: 0.0,
        });
        let index = app.detail.peers.iter().position(|p| app.peer_list.selected.contains(&p.address())).unwrap_or(0);
        let first_row = view.y + view.height + size::SCROLLBAR + 2.0 + size::TAB_BAR_HEIGHT + size::HEADER_HEIGHT;
        let top = (first_row + index as f32 * size::ROW_HEIGHT).min(app.window_size.height - size::ROW_HEIGHT);
        let row = Rectangle { x: view.x, y: top, width: view.width, height: size::ROW_HEIGHT };
        place_below_row(row, panel_size(&list), app.window_size)
    } else if state.root == MenuId::Trackers {
        // 同上：Tracker 分頁選取的那一列下面。
        let view = app.table_viewport.unwrap_or(Rectangle {
            x: 0.0,
            y: app.window_size.height * 0.4,
            width: app.window_size.width,
            height: 0.0,
        });
        let keys = app.tracker_keys();
        let index = app
            .tracker_list
            .anchor
            .as_ref()
            .and_then(|a| keys.iter().position(|k| k == a))
            .or_else(|| keys.iter().position(|k| app.tracker_list.selected.contains(k)))
            .unwrap_or(0);
        let first_row = view.y + view.height + size::SCROLLBAR + 2.0 + size::TAB_BAR_HEIGHT + size::HEADER_HEIGHT;
        let top = (first_row + index as f32 * size::ROW_HEIGHT).min(app.window_size.height - size::ROW_HEIGHT);
        let row = Rectangle { x: view.x, y: top, width: view.width, height: size::ROW_HEIGHT };
        place_below_row(row, panel_size(&list), app.window_size)
    } else if state.root == MenuId::Log {
        // 鍵盤開啟：放在目前那一列下面。執行紀錄分頁：分頁列、紀錄的分頁列、表頭，再來是紀錄。
        let mut top = size::MENU_BAR_HEIGHT + 1.0 + size::TAB_BAR_HEIGHT * 2.0 + 1.0 + size::HEADER_HEIGHT + 1.0;
        if app.settings.show_toolbar {
            top += size::TOOLBAR_HEIGHT + 1.0;
        }
        let log = &app.log_page;
        let index = log.cursor.and_then(|c| log.rows().iter().position(|r| r.id == c)).unwrap_or(0);
        let y = (top + index as f32 * size::ROW_HEIGHT - log.scroll_y)
            .clamp(top, (app.window_size.height - size::ROW_HEIGHT).max(top));
        let row = Rectangle { x: 0.0, y, width: app.window_size.width, height: size::ROW_HEIGHT };
        place_below_row(row, panel_size(&list), app.window_size)
    } else if state.root == MenuId::RssArticle {
        let index = app
            .rss_visible_articles()
            .iter()
            .position(|(f, a)| app.rss_page.article.as_ref().is_some_and(|(u, i)| *u == f.uid && *i == a.id))
            .unwrap_or(0);
        let row = rss_row_bounds(app.rss_page.article_viewport, index, size::ROW_HEIGHT + 1.0, app.window_size);
        place_below_row(row, panel_size(&list), app.window_size)
    } else {
        (dropdown_x(state.root), size::MENU_BAR_HEIGHT)
    };

    let too_tall = panel_size(&list).height > app.window_size.height - y;
    // 右邊留給捲軸，才不會蓋住快捷鍵。
    let bar_width = if too_tall { size::SCROLLBAR } else { 0.0 };
    let x = x.min(app.window_size.width - size::MENU_WIDTH - bar_width).max(0.0);
    let menu = panel(&list, state.highlight, state.sub.map(|s| s.0), false, bar_width);
    let menu: Element<'_, Message> = if too_tall {
        let bar = scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0);
        let menu = scrollable(menu)
            .id(MENU_SCROLL_ID)
            .direction(scrollable::Direction::Vertical(bar))
            .on_scroll(|view| Message::MenuScrolled(view.absolute_offset().y))
            .style(theme::scrollbar);
        mouse_area(menu).on_move(|_| Message::MenuPointerMoved).into()
    } else {
        menu
    };
    let (mut x, mut layers) = (x, row![menu]);
    if let Some((index, sub_highlight)) = state.sub {
        if let Some(Entry::Submenu { entries: sub, .. }) = list.get(index) {
            // 子選單接在父選單右邊（放不下就放左邊），上緣對齊觸發的那一項，不超出視窗底部。
            let lowest = app.window_size.height - panel_size(sub).height - y;
            let top = (entry_offset(&list, index) - state.scroll).min(lowest).max(0.0);
            let sub = container(panel(sub, sub_highlight, None, true, 0.0)).padding(Padding { top, ..Padding::ZERO });
            if x + size::MENU_WIDTH * 2.0 > app.window_size.width && x >= size::MENU_WIDTH {
                x -= size::MENU_WIDTH;
                layers = row![sub].push(layers);
            } else {
                layers = layers.push(sub);
            }
        }
    }
    container(layers).padding(Padding { top: y, left: x, ..Padding::ZERO }).into()
}

/// 一個選單面板。
fn panel<'a>(
    list: &[Entry],
    highlight: Option<usize>,
    open_sub: Option<usize>,
    is_sub: bool,
    bar_width: f32,
) -> Element<'a, Message> {
    let mut items: Col<'a, Message> = column![];
    for (index, entry) in list.iter().enumerate() {
        let active = highlight == Some(index) || open_sub == Some(index);
        items = items.push(item(entry.clone(), index, active, is_sub));
    }
    let menu = container(items)
        .width(Length::Fixed(size::MENU_WIDTH + bar_width))
        .padding(Padding { right: bar_width, ..Padding::ZERO.vertical(size::SPACE_1) })
        .style(theme::elevated);
    described(menu, Info::new(Role::Menu)).into()
}

/// 項目左邊固定留一格給勾號或圖示，文字才會對齊。勾號是圖示，不只靠顏色表示狀態。
fn check_slot<'a>(checked: bool, glyph: Option<Icon>, enabled: bool) -> Element<'a, Message> {
    match (checked, glyph) {
        (true, _) => icon(Icon::Check, size::ICON_SMALL, IconTone::Primary).into(),
        (false, Some(glyph)) => {
            icon(glyph, size::ICON_SMALL, if enabled { IconTone::Secondary } else { IconTone::Disabled }).into()
        }
        (false, None) => space().width(Length::Fixed(size::ICON_SMALL)).into(),
    }
}

fn item<'a>(entry: Entry, index: usize, active: bool, is_sub: bool) -> Element<'a, Message> {
    // 滑鼠移到子選單項目上就直接展開（桌面選單的慣例）。
    let hover = match (&entry, is_sub) {
        (_, true) => Message::MenuSubHighlight(index),
        (Entry::Submenu { .. }, false) => Message::MenuSubOpen(index),
        _ => Message::MenuHighlight(index),
    };
    let checked = matches!(&entry, Entry::Action { checked: Some(_), .. });
    let info = Info {
        checked: if let Entry::Action { checked, .. } = &entry { *checked } else { None },
        disabled: matches!(&entry, Entry::Action { message: None, .. }),
        current: active,
        ..Info::new(if checked { Role::MenuItemCheckBox } else { Role::MenuItem })
    };
    let (content, on_press): (Element<'a, Message>, Option<Message>) = match entry {
        Entry::Separator => {
            return container(hline()).padding([size::SPACE_1, size::SPACE_2]).into();
        }
        Entry::Note(note) => {
            return container(small(note).style(theme::text_secondary))
                .padding([0.0, size::SPACE_2])
                .height(Length::Fixed(size::MENU_ITEM_HEIGHT))
                .center_y(Length::Fixed(size::MENU_ITEM_HEIGHT))
                .into();
        }
        Entry::Action { title, shortcut, message, checked, icon: glyph } => (
            row![
                check_slot(checked == Some(true), glyph, message.is_some()),
                label(title).width(Length::Fill),
                small(crate::platform::shortcuts(shortcut)).style(theme::text_secondary),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .into(),
            message.map(|m| Message::MenuPick(Box::new(m))),
        ),
        Entry::Submenu { title, .. } => (
            row![
                check_slot(false, None, true),
                label(title).width(Length::Fill),
                icon(Icon::ChevronRight, size::ICON_SMALL, IconTone::Secondary),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .into(),
            Some(Message::MenuSubOpen(index)),
        ),
    };
    let item = button(content)
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_ITEM_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .style(if active { theme::menu_item_active } else { theme::menu_item })
        .on_press_maybe(on_press);
    described(mouse_area(item).on_enter(hover), info).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Entry> {
        vec![
            Entry::action("a", "", Some(Message::Noop)),
            Entry::Separator,
            Entry::action("停用", "", None),
            Entry::Submenu { title: "sub", entries: vec![] },
        ]
    }

    #[test]
    fn keyboard_skips_separators_and_disabled_items() {
        let list = sample();
        assert_eq!(next_focusable(&list, None, true), Some(0));
        assert_eq!(next_focusable(&list, Some(0), true), Some(3));
        assert_eq!(next_focusable(&list, Some(3), true), Some(0), "循環回第一項");
        assert_eq!(next_focusable(&list, None, false), Some(3), "往上從最後一項開始");
        assert_eq!(next_focusable(&[Entry::Separator], None, true), None);
        assert_eq!(next_focusable(&[], None, true), None);
    }

    #[test]
    fn positions_line_up_with_the_bar() {
        assert_eq!(dropdown_x(MenuId::File), size::SPACE_1);
        assert_eq!(dropdown_x(MenuId::Edit), size::SPACE_1 + root_width(MenuId::File));
        let list = sample();
        assert_eq!(entry_offset(&list, 0), 0.0);
        assert_eq!(entry_offset(&list, 3), size::MENU_ITEM_HEIGHT * 2.0 + SEPARATOR_HEIGHT);
    }

    #[test]
    fn keyboard_menu_goes_below_the_row_or_above_when_it_does_not_fit() {
        let window = Size::new(1000.0, 800.0);
        let menu = Size::new(size::MENU_WIDTH, 300.0);
        let row = |y| Rectangle { x: 220.0, y, width: 700.0, height: size::ROW_HEIGHT };
        assert_eq!(place_below_row(row(100.0), menu, window), (220.0 + size::SPACE_4, 100.0 + size::ROW_HEIGHT));
        assert_eq!(place_below_row(row(600.0), menu, window), (220.0 + size::SPACE_4, 300.0), "放在列的上方");
        let tall = Size::new(size::MENU_WIDTH, 790.0);
        assert_eq!(place_below_row(row(300.0), tall, window).1, 10.0, "上下都放不下：貼齊視窗底部");
        let narrow = Size::new(300.0, 800.0);
        assert_eq!(place_below_row(row(100.0), menu, narrow).0, 300.0 - size::MENU_WIDTH, "不超出視窗右邊");
    }

    #[test]
    fn a_right_click_menu_stays_in_the_window() {
        let (window, menu) = (Size::new(1000.0, 800.0), Size::new(size::MENU_WIDTH, 300.0));
        assert_eq!(place_at(Point::new(100.0, 200.0), menu, window), (100.0, 200.0));
        assert_eq!(place_at(Point::new(990.0, 790.0), menu, window), (1000.0 - size::MENU_WIDTH, 500.0));
        assert_eq!(place_at(Point::new(10.0, 10.0), Size::new(size::MENU_WIDTH, 900.0), window), (10.0, 0.0));
    }

    #[test]
    fn a_menu_taller_than_the_window_follows_the_keyboard() {
        let list: Vec<Entry> = (0..40).map(|_| Entry::action("a", "", Some(Message::Noop))).collect();
        let window = Size::new(800.0, 400.0);
        let show = |highlight, scroll| {
            scroll_to_show(&list, &MenuState { highlight, scroll, ..MenuState::new(MenuId::Columns) }, window)
        };
        assert_eq!(show(Some(3), 0.0), None);
        assert_eq!(show(Some(39), 0.0), Some(40.0 * size::MENU_ITEM_HEIGHT - 392.0));
        assert_eq!(show(Some(0), 500.0), Some(0.0));
        assert_eq!(scroll_to_show(&list[..5], &MenuState::new(MenuId::Edit), window), None, "放得下");
    }

    #[test]
    fn notes_take_space_but_not_focus() {
        let list = vec![
            Entry::Note("已選取 2 個 torrent".into()),
            Entry::Separator,
            Entry::action("a", "", Some(Message::Noop)),
        ];
        assert_eq!(next_focusable(&list, None, true), Some(2));
        assert_eq!(entry_offset(&list, 2), size::MENU_ITEM_HEIGHT + SEPARATOR_HEIGHT);
        assert_eq!(panel_size(&list).height, size::MENU_ITEM_HEIGHT * 2.0 + SEPARATOR_HEIGHT + size::SPACE_1 * 2.0);
    }

    #[test]
    fn step_wraps_around() {
        assert_eq!(MenuId::File.step(false), MenuId::Help);
        assert_eq!(MenuId::Help.step(true), MenuId::File);
        assert_eq!(MenuId::Edit.step(true), MenuId::View);
        assert_eq!(MenuId::Torrent.step(true), MenuId::Torrent, "右鍵選單不會切到選單列");
    }
}
