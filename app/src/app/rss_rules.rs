// qbt-rs — RSS 下載器（自動下載規則編輯器）的狀態與更新邏輯
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent src/gui/rss/automatedrssdownloader.cpp（2026-11-17 版）：
//   Copyright (C) 2017-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2010  Christophe Dumez <chris@qbittorrent.org>
//   GNU General Public License version 2 or later.
// - 規則清單依名稱排序，每條規則前面的勾選框是「啟用」。
// - 編輯中的規則在換到別條規則、新增／刪除／改名／複製規則、關閉對話框時存檔（`saveEditedRule`），
//   存檔後對所有未讀文章重新套用規則（`AutoDownloader::setRule` → `resetProcessingQueue`）。
// - 複製的規則預設停用，並清掉已下載的集數與上次符合的時間（`AutoDownloader::cloneRule`）。
// - 右邊即時預覽目前的規則會符合哪些文章（`updateMatchingArticles`）。
// 和原版的差異：
// - 一次只能選一條規則（原版可以多選後一起勾選 feed、一起刪除）。
// - 輸入名稱與刪除確認放在對話框裡面的一列（iced 一次只顯示一個對話框，不能再疊一個）。
// - 開啟時先選第一條規則（原版不選，右邊的欄位是停用的）。
// - 還沒有匯入／匯出規則。

use iced::Task;

use super::{App, Dialog, Message};
use crate::rss::rule::Rule;
use crate::rss::Rss;

/// 對話框裡的名稱輸入列或確認列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleInline {
    New(String),
    Rename(String),
    Clone(String),
    ConfirmDelete,
    ConfirmClearEpisodes,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleEditor {
    /// 編輯中的規則（依名稱排序）。存檔時才寫回 `Rss`。
    pub rules: Vec<Rule>,
    pub selected: Option<usize>,
    /// 數字欄位的文字（輸入中可能暫時不是數字）。
    pub priority: String,
    pub ignore_days: String,
    pub inline: Option<RuleInline>,
    /// 名稱輸入列的錯誤說明。
    pub inline_error: Option<String>,
    /// 符合的文章預覽：（feed 名稱, 文章標題）。
    pub preview: Vec<(String, Vec<String>)>,
    /// 鍵盤焦點在「套用到這些 feed」（`true`）或規則清單；`feed_cursor` 是 feed 清單裡的第幾項。
    pub focus_feeds: bool,
    pub feed_cursor: usize,
}

#[derive(Clone, Debug)]
pub enum RuleMessage {
    Select(usize),
    ToggleEnabled(usize, bool),
    /// 鍵盤上下鍵換規則。
    Step(bool),
    Add,
    Rename,
    Clone,
    Delete,
    ClearEpisodes,
    InlineValue(String),
    InlineSubmit,
    InlineCancel,
    Priority(String),
    UseRegex(bool),
    MustContain(String),
    MustNotContain(String),
    EpisodeFilter(String),
    SmartFilter(bool),
    IgnoreDays(String),
    Category(String),
    SavePath(String),
    AddStopped(Option<bool>),
    ToggleFeed(String, bool),
    /// 鍵盤：在規則清單與 feed 清單之間切換焦點。
    FocusFeeds(bool),
    /// 鍵盤：在 feed 清單裡移動。
    FeedCursor(bool),
    /// 鍵盤（空白鍵）：勾選或取消有焦點的項目。
    ToggleFocused,
    Close,
}

/// feed 清單的順序（依名稱，同畫面）：（名稱, 網址）。
pub fn editor_feeds(rss: &Rss) -> Vec<(String, String)> {
    let mut feeds: Vec<(String, String)> = rss
        .session
        .feeds()
        .map(|(path, f)| (crate::rss::session::relative_name(path).to_string(), f.url.clone()))
        .collect();
    feeds.sort();
    feeds
}

/// 忽略天數的上限（同原版的 spinIgnorePeriod）。
pub const MAX_IGNORE_DAYS: i32 = 365;
/// 優先度的範圍（原版是 QSpinBox 的預設範圍 0–99）。
pub const MAX_PRIORITY: i32 = 99;

impl RuleEditor {
    pub fn new(rss: &Rss) -> Self {
        let mut rules = rss.rules.clone();
        rules.sort_by(|a, b| a.name.cmp(&b.name));
        let mut editor = RuleEditor {
            rules,
            selected: None,
            priority: String::new(),
            ignore_days: String::new(),
            inline: None,
            inline_error: None,
            preview: Vec::new(),
            focus_feeds: false,
            feed_cursor: 0,
        };
        editor.select(if editor.rules.is_empty() { None } else { Some(0) }, rss);
        editor
    }

    pub fn current(&self) -> Option<&Rule> {
        self.selected.and_then(|i| self.rules.get(i))
    }

    fn current_mut(&mut self) -> Option<&mut Rule> {
        self.selected.and_then(|i| self.rules.get_mut(i))
    }

    fn select(&mut self, index: Option<usize>, rss: &Rss) {
        self.selected = index.filter(|i| *i < self.rules.len());
        let (priority, ignore) = self.current().map_or((String::new(), String::new()), |r| {
            (r.priority.to_string(), r.ignore_days.to_string())
        });
        self.priority = priority;
        self.ignore_days = ignore;
        self.refresh_preview(rss);
    }

    fn refresh_preview(&mut self, rss: &Rss) {
        self.preview = self.current().map(|r| rss.matching_articles(r)).unwrap_or_default();
    }

    fn has_name(&self, name: &str) -> bool {
        self.rules.iter().any(|r| r.name == name)
    }

    /// 加入或改名之後重新排序，並選取那條規則。
    fn resort_and_select(&mut self, name: &str, rss: &Rss) {
        self.rules.sort_by(|a, b| a.name.cmp(&b.name));
        let index = self.rules.iter().position(|r| r.name == name);
        self.select(index, rss);
    }

    /// 名稱輸入列按下確定。成功時回傳 `true`（要存檔）。
    fn submit_inline(&mut self, rss: &Rss) -> Result<bool, String> {
        let Some(inline) = self.inline.clone() else {
            return Ok(false);
        };
        let name = match &inline {
            RuleInline::New(n) | RuleInline::Rename(n) | RuleInline::Clone(n) => n.trim().to_string(),
            _ => String::new(),
        };
        match inline {
            RuleInline::New(_) | RuleInline::Rename(_) | RuleInline::Clone(_) if name.is_empty() => {
                return Err("規則名稱不能是空白，請輸入名稱".into());
            }
            RuleInline::Rename(_) if self.current().is_some_and(|r| r.name == name) => {}
            RuleInline::New(_) | RuleInline::Rename(_) | RuleInline::Clone(_) if self.has_name(&name) => {
                return Err("已經有同名的規則，請換一個名稱".into());
            }
            RuleInline::New(_) => {
                self.rules.push(Rule::new(name.clone()));
                self.resort_and_select(&name, rss);
            }
            RuleInline::Rename(_) => {
                if let Some(rule) = self.current_mut() {
                    rule.name = name.clone();
                }
                self.resort_and_select(&name, rss);
            }
            RuleInline::Clone(_) => {
                let Some(mut clone) = self.current().cloned() else {
                    return Ok(false);
                };
                // 同原版：複製的規則預設停用，清掉已下載的集數與上次符合的時間。
                clone.name = name.clone();
                clone.enabled = false;
                clone.previously_matched.clear();
                clone.last_match = None;
                self.rules.push(clone);
                self.resort_and_select(&name, rss);
            }
            RuleInline::ConfirmDelete => {
                if let Some(index) = self.selected {
                    self.rules.remove(index);
                    let next = if self.rules.is_empty() { None } else { Some(index.min(self.rules.len() - 1)) };
                    self.select(next, rss);
                }
            }
            RuleInline::ConfirmClearEpisodes => {
                if let Some(rule) = self.current_mut() {
                    rule.previously_matched.clear();
                }
                self.refresh_preview(rss);
            }
        }
        self.inline = None;
        self.inline_error = None;
        Ok(true)
    }
}

impl App {
    fn rule_editor(&mut self) -> Option<&mut RuleEditor> {
        match &mut self.dialog {
            Some(Dialog::RssDownloader(editor)) => Some(editor),
            _ => None,
        }
    }

    pub(super) fn open_rule_editor(&mut self) -> Task<Message> {
        let editor = RuleEditor::new(&self.rss);
        self.open_dialog(Dialog::RssDownloader(Box::new(editor)))
    }

    /// 把編輯中的規則寫回並存檔，然後對未讀文章重新套用。
    fn save_rules_from_editor(&mut self) {
        let Some(rules) = self.rule_editor().map(|e| e.rules.clone()) else {
            return;
        };
        if rules == self.rss.rules_sorted_by_name() {
            return;
        }
        if let Err(error) = self.rss.set_rules(rules) {
            self.report(&error);
        }
        self.rss_process_unread();
    }

    pub(super) fn update_rule_editor(&mut self, message: RuleMessage) -> Task<Message> {
        // 規則的內容變了：預覽要重算。
        let mut edited = false;
        match message {
            RuleMessage::Close => {
                self.save_rules_from_editor();
                self.dialog = None;
                return Task::none();
            }
            RuleMessage::Select(index) => {
                self.save_rules_from_editor();
                let rss = &self.rss;
                if let Some(Dialog::RssDownloader(editor)) = &mut self.dialog {
                    editor.inline = None;
                    editor.select(Some(index), rss);
                }
                return Task::none();
            }
            RuleMessage::Step(forward) => {
                let Some(editor) = self.rule_editor() else { return Task::none() };
                if editor.inline.is_some() || editor.rules.is_empty() {
                    return Task::none();
                }
                let last = editor.rules.len() - 1;
                let next = match (editor.selected, forward) {
                    (None, _) => 0,
                    (Some(i), true) => (i + 1).min(last),
                    (Some(i), false) => i.saturating_sub(1),
                };
                return self.update_rule_editor(RuleMessage::Select(next));
            }
            RuleMessage::ToggleEnabled(index, enabled) => {
                if let Some(rule) = self.rule_editor().and_then(|e| e.rules.get_mut(index)) {
                    rule.enabled = enabled;
                }
            }
            RuleMessage::Add => {
                if let Some(editor) = self.rule_editor() {
                    editor.inline = Some(RuleInline::New(String::new()));
                    editor.inline_error = None;
                }
                return iced::widget::operation::focus(iced::widget::Id::new(super::DIALOG_INPUT_ID));
            }
            RuleMessage::Rename | RuleMessage::Clone => {
                if let Some(editor) = self.rule_editor() {
                    if let Some(name) = editor.current().map(|r| r.name.clone()) {
                        editor.inline = Some(if matches!(message, RuleMessage::Rename) {
                            RuleInline::Rename(name)
                        } else {
                            RuleInline::Clone(name)
                        });
                        editor.inline_error = None;
                    }
                }
                return iced::widget::operation::focus(iced::widget::Id::new(super::DIALOG_INPUT_ID));
            }
            RuleMessage::Delete => {
                if let Some(editor) = self.rule_editor().filter(|e| e.selected.is_some()) {
                    editor.inline = Some(RuleInline::ConfirmDelete);
                }
            }
            RuleMessage::ClearEpisodes => {
                if let Some(editor) = self.rule_editor().filter(|e| e.selected.is_some()) {
                    editor.inline = Some(RuleInline::ConfirmClearEpisodes);
                }
            }
            RuleMessage::InlineValue(text) => {
                if let Some(editor) = self.rule_editor() {
                    if let Some(RuleInline::New(v) | RuleInline::Rename(v) | RuleInline::Clone(v)) = &mut editor.inline {
                        *v = text;
                    }
                }
            }
            RuleMessage::FocusFeeds(on) => {
                if let Some(editor) = self.rule_editor() {
                    editor.focus_feeds = on && editor.selected.is_some();
                }
            }
            RuleMessage::FeedCursor(forward) => {
                let count = editor_feeds(&self.rss).len();
                if let Some(editor) = self.rule_editor() {
                    if count > 0 {
                        editor.feed_cursor =
                            if forward { (editor.feed_cursor + 1).min(count - 1) } else { editor.feed_cursor.saturating_sub(1) };
                    }
                }
            }
            RuleMessage::ToggleFocused => {
                let feeds = editor_feeds(&self.rss);
                let Some(editor) = self.rule_editor() else { return Task::none() };
                let (focus_feeds, cursor, selected) = (editor.focus_feeds, editor.feed_cursor, editor.selected);
                let Some(rule) = editor.current() else { return Task::none() };
                let next = if focus_feeds {
                    feeds.get(cursor).map(|(_, url)| RuleMessage::ToggleFeed(url.clone(), !rule.feed_urls.contains(url)))
                } else {
                    selected.map(|i| RuleMessage::ToggleEnabled(i, !rule.enabled))
                };
                return match next {
                    Some(m) => self.update_rule_editor(m),
                    None => Task::none(),
                };
            }
            RuleMessage::InlineCancel => {
                if let Some(editor) = self.rule_editor() {
                    editor.inline = None;
                    editor.inline_error = None;
                }
            }
            RuleMessage::InlineSubmit => {
                // 先存目前的規則，再新增／改名／刪除（同原版：這些操作都會先存檔）。
                let rss = &self.rss;
                let outcome = match &mut self.dialog {
                    Some(Dialog::RssDownloader(editor)) => editor.submit_inline(rss),
                    _ => return Task::none(),
                };
                match outcome {
                    Ok(true) => self.save_rules_from_editor(),
                    Ok(false) => {}
                    Err(message) => {
                        if let Some(editor) = self.rule_editor() {
                            editor.inline_error = Some(message);
                        }
                    }
                }
                return Task::none();
            }
            RuleMessage::Priority(text) => {
                if let Some(editor) = self.rule_editor() {
                    if let Ok(value) = text.trim().parse::<i32>() {
                        if let Some(rule) = editor.current_mut() {
                            rule.priority = value.clamp(0, MAX_PRIORITY);
                        }
                    }
                    editor.priority = text;
                }
            }
            RuleMessage::IgnoreDays(text) => {
                if let Some(editor) = self.rule_editor() {
                    let value = if text.trim().is_empty() { Some(0) } else { text.trim().parse::<i32>().ok() };
                    if let (Some(value), Some(rule)) = (value, editor.current_mut()) {
                        rule.ignore_days = value.clamp(0, MAX_IGNORE_DAYS);
                    }
                    editor.ignore_days = text;
                    edited = true;
                }
            }
            other => {
                if let Some(rule) = self.rule_editor().and_then(RuleEditor::current_mut) {
                    match other {
                        RuleMessage::UseRegex(v) => rule.use_regex = v,
                        RuleMessage::MustContain(v) => rule.must_contain = v,
                        RuleMessage::MustNotContain(v) => rule.must_not_contain = v,
                        RuleMessage::EpisodeFilter(v) => rule.episode_filter = v,
                        RuleMessage::SmartFilter(v) => rule.smart_filter = v,
                        RuleMessage::Category(v) => rule.category = v,
                        RuleMessage::SavePath(v) => rule.save_path = v,
                        RuleMessage::AddStopped(v) => rule.add_stopped = v,
                        RuleMessage::ToggleFeed(url, on) => {
                            rule.feed_urls.retain(|u| *u != url);
                            if on {
                                rule.feed_urls.push(url);
                            }
                        }
                        _ => {}
                    }
                    edited = true;
                }
            }
        }
        if edited {
            let rss = &self.rss;
            if let Some(Dialog::RssDownloader(editor)) = &mut self.dialog {
                editor.refresh_preview(rss);
            }
        }
        Task::none()
    }

    /// 對話框開著時的按鍵；回傳 `None` 表示交給一般的對話框處理。
    pub(super) fn rule_editor_key(&mut self, key: &iced::keyboard::Key, ctrl: bool) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        let editor = self.rule_editor()?;
        let inline = editor.inline.is_some();
        let feeds = editor.focus_feeds;
        // 輸入框有焦點時，方向鍵、空白鍵、Delete 會被輸入框用掉，不會送到這裡。
        let message = match key.as_ref() {
            Key::Named(Named::Escape) if inline => RuleMessage::InlineCancel,
            Key::Named(Named::Escape) => RuleMessage::Close,
            Key::Named(Named::Enter) if inline => RuleMessage::InlineSubmit,
            Key::Named(Named::Enter) => return Some(Task::none()),
            _ if inline => return None,
            Key::Named(Named::ArrowDown) if feeds => RuleMessage::FeedCursor(true),
            Key::Named(Named::ArrowUp) if feeds => RuleMessage::FeedCursor(false),
            Key::Named(Named::ArrowDown) => RuleMessage::Step(true),
            Key::Named(Named::ArrowUp) => RuleMessage::Step(false),
            Key::Named(Named::ArrowRight) => RuleMessage::FocusFeeds(true),
            Key::Named(Named::ArrowLeft) => RuleMessage::FocusFeeds(false),
            Key::Named(Named::Space) => RuleMessage::ToggleFocused,
            Key::Named(Named::F2) => RuleMessage::Rename,
            Key::Named(Named::Delete) => RuleMessage::Delete,
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("n") => RuleMessage::Add,
            _ => return None,
        };
        Some(self.update_rule_editor(message))
    }
}
