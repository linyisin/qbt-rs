// qbt-rs — RSS 分頁的狀態與更新邏輯
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent src/gui/rss/rsswidget.cpp、feedlistwidget.cpp、articlelistwidget.cpp（2026-11-17 版）：
// - feed 列表最上面固定「全部」與「未讀」兩項，預設選取「未讀」。
// - 文章列表依 feed 裡的順序，可以用標題篩選（不分大小寫）；選「未讀」時只列未讀的文章。
// - 換到別篇文章時，把前一篇標為已讀（`handleCurrentArticleItemChanged`）。
// - 雙擊文章（或按 Enter）下載它的 torrent；這裡開啟「新增 torrent 連結」對話框，填好網址。
// - F2 重新命名、Delete 刪除選取的 feed 或資料夾（刪除前確認）。

use iced::{Point, Task};

use super::{App, Dialog, Message, PromptKind};
use crate::backend::{AddRequest, AddSource, BackendError, Command};
use crate::rss::fetch::{self, FetchError};
use crate::rss::session::{self, Article, Feed};
use crate::rss::store::RssSettings;
use crate::rss::AutoAdd;
use crate::ui::drag_list::{DragEvent, Spot};

/// 主視窗的分頁（qBittorrent 的「傳輸」與「RSS」）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Transfers,
    Search,
    Rss,
    /// 執行紀錄（qBittorrent「檢視 → 執行紀錄」打開的分頁）。
    Log,
}

/// feed 列表選到的項目。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RssSelection {
    /// 固定的「全部」。
    All,
    /// 固定的「未讀」。
    #[default]
    Unread,
    /// 資料夾或 feed 的路徑。
    Item(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RssPageState {
    pub selection: RssSelection,
    /// 目前顯示的文章：（feed uid, 文章識別碼）。
    pub article: Option<(String, String)>,
    pub filter: String,
    /// 鍵盤焦點在 feed 列表（`true`）或文章列表。
    pub focus_feeds: bool,
    /// feed 列表與文章列表在視窗裡的位置與垂直捲動量（鍵盤開啟右鍵選單時用來放選單）。
    pub feed_viewport: Option<(iced::Rectangle, f32)>,
    pub article_viewport: Option<(iced::Rectangle, f32)>,
    /// 新增、改名、刪除對話框要處理的路徑。
    target: String,
    /// 正在拖曳 feed 列表的項目。
    pub drag: Option<FeedDrag>,
}

/// 拖曳資料夾或 feed，搬到別的資料夾（qBittorrent `FeedListWidget`）。
#[derive(Clone, Debug, PartialEq)]
pub struct FeedDrag {
    pub path: String,
    pub over: Spot,
    /// 滑鼠在視窗裡的位置。
    pub position: Point,
}

#[derive(Clone, Debug)]
pub enum RssMessage {
    Select(RssSelection),
    SelectArticle(String, String),
    /// 下載文章的 torrent（開啟新增對話框）。
    DownloadArticle(String, String),
    OpenLink(String),
    FilterChanged(String),
    NewFeed,
    NewFolder,
    Rename,
    Delete,
    RefreshSelected,
    RefreshAll,
    MarkRead,
    CopyFeedUrl,
    /// 「Feed 選項…」：網址與更新間隔。
    FeedOptions,
    /// 「移到資料夾…」。
    MoveTo,
    ToggleWidget,
    /// 開啟 RSS 下載器（規則編輯器）。
    OpenDownloader,
    Fetched(String, Result<Vec<u8>, FetchError>),
    /// 網站圖示下載完成（feed uid, 內容）。
    IconFetched(String, Result<Vec<u8>, String>),
    /// Menu 鍵／Shift+F10：先查有焦點的列表在哪裡，再開啟它的右鍵選單。
    OpenContextMenu,
    /// 查到列表的位置與捲動量（`None`：沒找到，選單放在預設位置）。
    ListLocated(bool, Option<(iced::Rectangle, f32)>),
    /// 拖曳 feed 列表的項目。
    Drag(DragEvent),
    /// 設定對話框裡的 RSS 欄位。
    Setting(RssSettingChange),
}

/// 設定對話框的 RSS 區塊（對照 qBittorrent「選項 → RSS」）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RssForm {
    pub processing_enabled: bool,
    pub refresh_interval: String,
    pub max_articles: String,
    pub auto_download: bool,
    pub download_repacks: bool,
}

#[derive(Clone, Debug)]
pub enum RssSettingChange {
    ProcessingEnabled(bool),
    RefreshInterval(String),
    MaxArticles(String),
    AutoDownload(bool),
    DownloadRepacks(bool),
}

impl Default for RssForm {
    fn default() -> Self {
        RssForm::from_settings(&RssSettings::default())
    }
}

impl RssForm {
    pub fn from_settings(s: &RssSettings) -> Self {
        RssForm {
            processing_enabled: s.processing_enabled,
            refresh_interval: s.refresh_interval_min.to_string(),
            max_articles: s.max_articles.to_string(),
            auto_download: s.auto_download,
            download_repacks: s.download_repacks,
        }
    }

    /// 套用到設定；數字欄位格式不對時回傳錯誤。
    pub fn apply(&self, base: &RssSettings) -> Result<RssSettings, BackendError> {
        let refresh: u32 = self
            .refresh_interval
            .trim()
            .parse()
            .ok()
            .filter(|v| *v >= 1)
            .ok_or_else(|| BackendError::new("RSS 更新間隔必須是 1 以上的整數", "請輸入分鐘數，例如 30"))?;
        let max: u32 = self
            .max_articles
            .trim()
            .parse()
            .map_err(|_| BackendError::new("每個 feed 保留的文章數必須是 0 以上的整數", "請輸入數字，例如 50"))?;
        Ok(RssSettings {
            processing_enabled: self.processing_enabled,
            refresh_interval_min: refresh,
            max_articles: max,
            auto_download: self.auto_download,
            download_repacks: self.download_repacks,
            ..base.clone()
        })
    }
}

/// 找出指定 Id 的 scrollable，回傳它在視窗裡的範圍與垂直捲動量。
/// iced 0.14 沒有現成的「查元件位置」操作，scrollable 會在 `Operation::scrollable` 回報這些資訊。
struct LocateScrollable {
    target: iced::widget::Id,
    found: Option<(iced::Rectangle, f32)>,
}

impl LocateScrollable {
    fn new(id: &'static str) -> Self {
        LocateScrollable { target: iced::widget::Id::new(id), found: None }
    }
}

impl iced::advanced::widget::Operation<Option<(iced::Rectangle, f32)>> for LocateScrollable {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<Option<(iced::Rectangle, f32)>>),
    ) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: iced::Rectangle,
        _content_bounds: iced::Rectangle,
        translation: iced::Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.target) {
            self.found = Some((bounds, translation.y));
        }
    }

    fn finish(&self) -> iced::advanced::widget::operation::Outcome<Option<(iced::Rectangle, f32)>> {
        iced::advanced::widget::operation::Outcome::Some(self.found)
    }
}

/// 目前時間（Unix 毫秒）。
pub fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// 用系統預設的程式開啟網址（瀏覽器）。只接受 http(s)，避免開到本機檔案或其他協定。
fn open_url(url: &str) -> Result<(), BackendError> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(BackendError::new("這個連結不是網頁網址", "只能開啟 http:// 或 https:// 開頭的連結"));
    }
    crate::platform::open_url(url)
        .map_err(|e| BackendError::new("沒辦法開啟瀏覽器", "請複製連結，自己貼到瀏覽器開啟").with_detail(e.to_string()))
}

impl App {
    /// 選到的項目的路徑；「全部」與「未讀」是根資料夾。
    pub fn rss_selected_path(&self) -> &str {
        match &self.rss_page.selection {
            RssSelection::Item(path) => path,
            _ => "",
        }
    }

    /// feed 列表的第幾列是哪一項：「全部」、「未讀」，接著是整棵樹。
    fn rss_row(&self, row: usize) -> Option<RssSelection> {
        match row {
            0 => Some(RssSelection::All),
            1 => Some(RssSelection::Unread),
            _ => self.rss.session.tree_order().into_iter().nth(row - 2).map(|(path, _)| RssSelection::Item(path)),
        }
    }

    /// 現在放開的話會搬到哪個資料夾（空字串是最上層）；`None`：不能放在這裡，或本來就在那裡。
    ///
    /// 同 qBittorrent，不能放在 feed 上；放在列表的空白處是最上層。這裡「全部」也是最上層：
    /// 列表很長時沒有空白處。
    pub fn rss_drop_folder(&self) -> Option<String> {
        let drag = self.rss_page.drag.as_ref()?;
        let folder = match drag.over {
            Spot::Blank => String::new(),
            Spot::Outside => return None,
            Spot::Row(row) => match self.rss_row(row)? {
                RssSelection::All => String::new(),
                RssSelection::Item(path) if self.rss.session.is_folder(&path) => path,
                _ => return None,
            },
        };
        let already_there = session::parent_path(&drag.path) == folder;
        let inside_itself = !folder.is_empty() && session::is_within(&folder, &drag.path);
        (!already_there && !inside_itself).then_some(folder)
    }

    fn on_feed_drag(&mut self, event: DragEvent) {
        match event {
            DragEvent::Started(row) => {
                self.rss_page.drag = match self.rss_row(row) {
                    Some(RssSelection::Item(path)) if self.dialog.is_none() => {
                        Some(FeedDrag { path, over: Spot::Row(row), position: Point::ORIGIN })
                    }
                    _ => None,
                };
            }
            DragEvent::Moved(over, position) => {
                if let Some(drag) = &mut self.rss_page.drag {
                    (drag.over, drag.position) = (over, position);
                }
            }
            DragEvent::Cancelled => self.rss_page.drag = None,
            DragEvent::Dropped => {
                let folder = self.rss_drop_folder();
                if let (Some(drag), Some(folder)) = (self.rss_page.drag.take(), folder) {
                    match self.rss.move_to_folder(&drag.path, &folder) {
                        Ok(dest) => self.rss_page.selection = RssSelection::Item(dest),
                        Err(error) => self.report(&error),
                    }
                }
            }
        }
    }

    /// 文章列表要顯示的文章。
    pub fn rss_visible_articles(&self) -> Vec<(&Feed, &Article)> {
        let unread_only = self.rss_page.selection == RssSelection::Unread;
        let filter = self.rss_page.filter.to_lowercase();
        self.rss
            .session
            .articles_under(self.rss_selected_path())
            .into_iter()
            .filter(|(_, a)| !(unread_only && a.read))
            .filter(|(_, a)| filter.is_empty() || a.title.to_lowercase().contains(&filter))
            .collect()
    }

    pub fn rss_current_article(&self) -> Option<(&Feed, &Article)> {
        let (uid, id) = self.rss_page.article.as_ref()?;
        let feed = self.rss.session.feed(uid)?;
        Some((feed, feed.article(id)?))
    }

    /// 每秒的 Tick：抓該更新的 feed。
    pub(crate) fn rss_tick(&mut self) -> Task<Message> {
        let due = self.rss.due_feeds(unix_ms());
        Task::batch(due.into_iter().map(|(uid, url)| {
            Task::perform(fetch::fetch(url), move |result| Message::Rss(RssMessage::Fetched(uid, result)))
        }))
    }

    /// 規則決定要新增的 torrent 交給後端。
    pub(super) fn run_auto_adds(&mut self, adds: Vec<AutoAdd>) {
        for add in adds {
            let request = AddRequest {
                source: AddSource::Url(add.url),
                save_path: add.save_path,
                auto_managed: None,
                category: add.category,
                tags: Vec::new(),
                stopped: add.add_stopped.unwrap_or(false),
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            };
            if let Err(error) = self.backend.execute(Command::Add(request)) {
                self.report(&BackendError::new(
                    format!("RSS 規則「{}」符合「{}」，但新增 torrent 失敗：{}", add.rule, add.title, error.what),
                    error.how,
                ));
            }
        }
    }

    fn report_result(&mut self, result: Result<(), BackendError>) {
        if let Err(error) = result {
            self.report(&error);
        }
    }

    pub(super) fn update_rss(&mut self, message: RssMessage) -> Task<Message> {
        match message {
            RssMessage::Select(selection) => {
                self.rss_page.focus_feeds = true;
                if self.rss_page.selection != selection {
                    self.leave_article();
                    self.rss_page.selection = selection;
                }
            }
            RssMessage::SelectArticle(uid, id) => {
                self.rss_page.focus_feeds = false;
                if self.rss_page.article.as_ref() != Some(&(uid.clone(), id.clone())) {
                    self.leave_article();
                    self.rss_page.article = Some((uid, id));
                }
            }
            RssMessage::DownloadArticle(uid, id) => {
                let url = self.rss.session.feed(&uid).and_then(|f| f.article(&id)).map(|a| a.torrent_url.clone());
                match url.filter(|u| !u.is_empty()) {
                    Some(url) => {
                        let mut dialog = self.new_add_dialog(true);
                        if let Dialog::AddLink(form) = &mut dialog {
                            form.source = url;
                        }
                        return self.open_dialog(dialog);
                    }
                    None => self.report(&BackendError::new("這篇文章沒有 torrent 連結", "請改開啟新聞網址看看")),
                }
            }
            RssMessage::OpenLink(url) => {
                let result = open_url(&url);
                self.report_result(result);
            }
            RssMessage::FilterChanged(text) => self.rss_page.filter = text,
            RssMessage::NewFeed => {
                // 選到資料夾就加在裡面，選到 feed 就加在同一層（同 qBittorrent `on_newFeedButton_clicked`）。
                self.rss_page.target = self.rss_target_folder();
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::RssNewFeed,
                    ids: Vec::new(),
                    value: String::new(),
                });
            }
            RssMessage::NewFolder => {
                self.rss_page.target = self.rss_target_folder();
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::RssNewFolder,
                    ids: Vec::new(),
                    value: String::new(),
                });
            }
            RssMessage::Rename => {
                if let RssSelection::Item(path) = &self.rss_page.selection {
                    self.rss_page.target = path.clone();
                    let value = session::relative_name(path).to_string();
                    return self.open_dialog(Dialog::Prompt { kind: PromptKind::RssRename, ids: Vec::new(), value });
                }
            }
            RssMessage::FeedOptions => {
                if let RssSelection::Item(path) = &self.rss_page.selection {
                    if let Some(crate::rss::session::Node::Feed(feed)) = self.rss.session.node(path) {
                        let dialog = Dialog::RssFeedOptions {
                            path: path.clone(),
                            url: feed.url.clone(),
                            interval: feed.refresh_interval.to_string(),
                        };
                        return self.open_dialog(dialog);
                    }
                }
            }
            RssMessage::MoveTo => {
                if let RssSelection::Item(path) = &self.rss_page.selection {
                    self.rss_page.target = path.clone();
                    let value = session::parent_path(path).to_string();
                    return self.open_dialog(Dialog::Prompt { kind: PromptKind::RssMove, ids: Vec::new(), value });
                }
            }
            RssMessage::Drag(event) => self.on_feed_drag(event),
            RssMessage::Delete => {
                if let RssSelection::Item(path) = &self.rss_page.selection {
                    self.rss_page.target = path.clone();
                    return self.open_dialog(Dialog::ConfirmRssRemove { path: path.clone() });
                }
            }
            RssMessage::RefreshSelected => {
                let path = self.rss_selected_path().to_string();
                self.rss.request_refresh(&path);
                return self.rss_tick();
            }
            RssMessage::RefreshAll => {
                self.rss.request_refresh("");
                return self.rss_tick();
            }
            RssMessage::MarkRead => {
                let path = self.rss_selected_path().to_string();
                let result = self.rss.mark_read(&path);
                self.report_result(result);
            }
            RssMessage::CopyFeedUrl => {
                let urls: Vec<String> =
                    self.rss.session.feeds_under(self.rss_selected_path()).map(|(_, f)| f.url.clone()).collect();
                if !urls.is_empty() {
                    return iced::clipboard::write(urls.join("\n"));
                }
            }
            RssMessage::OpenDownloader => return self.open_rule_editor(),
            RssMessage::ToggleWidget => {
                self.rss.settings.show_widget = !self.rss.settings.show_widget;
                if !self.rss.settings.show_widget {
                    self.page = Page::Transfers;
                }
                let result = self.rss.save_settings();
                self.report_result(result);
            }
            RssMessage::Fetched(uid, result) => {
                let ok = result.is_ok();
                let (adds, error) = self.rss.on_fetched(&uid, result, unix_ms());
                if let Some(error) = error {
                    self.report(&error);
                }
                self.run_auto_adds(adds);
                // 同 qBittorrent：feed 載入後如果還沒有圖示，就下載網站的 favicon。
                if ok {
                    if let Some(url) = self.rss.wants_icon(&uid) {
                        return Task::perform(crate::rss::icon::fetch_icon(url), move |r| {
                            Message::Rss(RssMessage::IconFetched(uid, r))
                        });
                    }
                }
            }
            RssMessage::IconFetched(uid, result) => match result {
                Ok(bytes) => self.rss.on_icon(&uid, &bytes),
                // 很多網站沒有 favicon；沒有就用預設圖示，不必通知使用者。
                Err(detail) => eprintln!("RSS 網站圖示下載失敗：{detail}"),
            },
            RssMessage::OpenContextMenu => {
                let feeds = self.rss_page.focus_feeds;
                if !feeds && self.rss_page.article.is_none() {
                    return Task::none(); // 文章列表沒有選取的文章
                }
                let id = if feeds { super::RSS_FEED_LIST_ID } else { super::RSS_ARTICLE_LIST_ID };
                return iced::advanced::widget::operate(LocateScrollable::new(id))
                    .map(move |found| Message::Rss(RssMessage::ListLocated(feeds, found)));
            }
            RssMessage::ListLocated(feeds, found) => {
                if feeds {
                    self.rss_page.feed_viewport = found;
                    self.open_menu_with_keyboard(crate::ui::menu_bar::MenuId::RssFeed);
                } else {
                    self.rss_page.article_viewport = found;
                    self.open_menu_with_keyboard(crate::ui::menu_bar::MenuId::RssArticle);
                }
            }
            RssMessage::Setting(change) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    match change {
                        RssSettingChange::ProcessingEnabled(v) => form.rss.processing_enabled = v,
                        RssSettingChange::RefreshInterval(v) => form.rss.refresh_interval = v,
                        RssSettingChange::MaxArticles(v) => form.rss.max_articles = v,
                        RssSettingChange::AutoDownload(v) => form.rss.auto_download = v,
                        RssSettingChange::DownloadRepacks(v) => form.rss.download_repacks = v,
                    }
                }
            }
        }
        Task::none()
    }

    /// 刪除確認對話框按下確定。
    pub(crate) fn rss_remove_item(&mut self, path: &str) -> Result<(), BackendError> {
        self.rss.remove(path)?;
        if self.rss_page.article.as_ref().is_some_and(|(uid, _)| self.rss.session.feed(uid).is_none()) {
            self.rss_page.article = None;
        }
        self.rss_page.selection = RssSelection::Unread;
        Ok(())
    }

    /// 離開目前的文章：標為已讀。
    fn leave_article(&mut self) {
        if let Some((uid, id)) = self.rss_page.article.take() {
            let result = self.rss.mark_article_read(&uid, &id);
            self.report_result(result);
        }
    }

    fn rss_target_folder(&self) -> String {
        let path = self.rss_selected_path();
        if self.rss.session.is_folder(path) {
            path.to_string()
        } else {
            session::parent_path(path).to_string()
        }
    }

    /// 新增訂閱、新增資料夾、重新命名對話框按下確定。
    pub(super) fn submit_rss_prompt(&mut self, kind: PromptKind, value: &str) -> Result<(), BackendError> {
        let target = std::mem::take(&mut self.rss_page.target);
        match kind {
            PromptKind::RssNewFeed => {
                let uid = self.rss.add_feed(value, &target)?;
                if let Some(path) = self.rss.session.path_of(&uid) {
                    self.rss_page.selection = RssSelection::Item(path.to_string());
                }
                Ok(())
            }
            PromptKind::RssNewFolder => {
                if value.is_empty() {
                    return Err(BackendError::new("資料夾名稱不能是空白", "請輸入資料夾名稱"));
                }
                let path = self.rss.add_folder(&target, value)?;
                self.rss_page.selection = RssSelection::Item(path);
                Ok(())
            }
            PromptKind::RssMove => {
                let dest = self.rss.move_to_folder(&target, value)?;
                self.rss_page.selection = RssSelection::Item(dest);
                Ok(())
            }
            PromptKind::RssRename => {
                if value.is_empty() {
                    return Err(BackendError::new("名稱不能是空白", "請輸入新的名稱"));
                }
                let dest = self.rss.rename(&target, value)?;
                self.rss_page.selection = RssSelection::Item(dest);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// 自動下載規則改變或開啟自動下載時，重新套用到所有未讀文章。
    pub(crate) fn rss_process_unread(&mut self) {
        let (adds, error) = self.rss.process_all_unread();
        if let Some(error) = error {
            self.report(&error);
        }
        self.run_auto_adds(adds);
    }

    /// feed 列表有焦點時，上下鍵、Home、End 換選取的項目。
    fn rss_feed_key(&mut self, key: &iced::keyboard::Key) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        let mut order = vec![RssSelection::All, RssSelection::Unread];
        order.extend(self.rss.session.tree_order().into_iter().map(|(p, _)| RssSelection::Item(p)));
        let current = order.iter().position(|s| *s == self.rss_page.selection).unwrap_or(1);
        let target = match key.as_ref() {
            Key::Named(Named::ArrowDown) => (current + 1).min(order.len() - 1),
            Key::Named(Named::ArrowUp) => current.saturating_sub(1),
            Key::Named(Named::Home) => 0,
            Key::Named(Named::End) => order.len() - 1,
            _ => return None,
        };
        let selection = order.swap_remove(target);
        Some(self.update_rss(RssMessage::Select(selection)))
    }

    /// RSS 分頁有焦點時的鍵盤操作；回傳 `None` 表示這個鍵不歸 RSS 管。
    pub(super) fn rss_key(&mut self, key: &iced::keyboard::Key) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        let articles: Vec<(String, String)> =
            self.rss_visible_articles().iter().map(|(f, a)| (f.uid.clone(), a.id.clone())).collect();
        let current = self.rss_page.article.as_ref().and_then(|cur| articles.iter().position(|a| a == cur));
        let step = |forward: bool| -> Option<usize> {
            match (current, forward) {
                _ if articles.is_empty() => None,
                (None, _) => Some(0),
                (Some(i), true) => Some((i + 1).min(articles.len() - 1)),
                (Some(i), false) => Some(i.saturating_sub(1)),
            }
        };
        if matches!(key.as_ref(), Key::Named(Named::F6)) {
            self.rss_page.focus_feeds = !self.rss_page.focus_feeds;
            return Some(Task::none());
        }
        if self.rss_page.focus_feeds {
            if let Some(task) = self.rss_feed_key(key) {
                return Some(task);
            }
        }
        let target = match key.as_ref() {
            Key::Named(Named::ArrowDown) => step(true),
            Key::Named(Named::ArrowUp) => step(false),
            Key::Named(Named::Home) => (!articles.is_empty()).then_some(0),
            Key::Named(Named::End) => articles.len().checked_sub(1),
            Key::Named(Named::Enter) => {
                let (uid, id) = self.rss_page.article.clone()?;
                return Some(self.update_rss(RssMessage::DownloadArticle(uid, id)));
            }
            Key::Named(Named::F2) => return Some(self.update_rss(RssMessage::Rename)),
            Key::Named(Named::Delete) => return Some(self.update_rss(RssMessage::Delete)),
            Key::Named(Named::F5) => return Some(self.update_rss(RssMessage::RefreshSelected)),
            _ => return None,
        };
        if let Some(index) = target {
            let (uid, id) = articles[index].clone();
            return Some(self.update_rss(RssMessage::SelectArticle(uid, id)));
        }
        Some(Task::none())
    }
}
