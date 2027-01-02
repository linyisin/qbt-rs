// qbt-rs — 主程式：鍵盤操作與選單
// SPDX-License-Identifier: GPL-3.0-or-later

use super::focus::Step;
use super::*;

/// 開著的下拉選單。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuState {
    pub root: MenuId,
    /// 鍵盤（或滑鼠）停在第幾項。
    pub highlight: Option<usize>,
    /// 展開的子選單：（父選單裡的第幾項, 子選單裡停在第幾項）。
    pub sub: Option<(usize, Option<usize>)>,
    /// 滑鼠右鍵按的位置；沒有就放在目前那一列下面。
    pub at: Option<Point>,
    /// 視窗放不下、可以捲動的選單捲了多少。
    pub scroll: f32,
    /// 剛用鍵盤捲動過：滑鼠沒有動，只是底下換了一項，不算滑鼠移到那一項上。
    pub by_keyboard: bool,
}

impl MenuState {
    pub fn new(root: MenuId) -> Self {
        MenuState { root, highlight: None, sub: None, at: None, scroll: 0.0, by_keyboard: false }
    }
}

/// 鍵盤焦點所在的區塊（有焦點的區塊會畫 2px 的 accent 焦點框）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusArea {
    Sidebar,
    Table,
    Details,
}

impl App {
    /// 執行紀錄分頁的按鍵：↑↓／Home／End／PageUp／PageDown 選取（Shift 延伸）、←→ 換分頁、Ctrl+C 複製、
    /// Menu 鍵或 Shift+F10 開右鍵選單。
    pub(super) fn log_key(&mut self, key: &Key, ctrl: bool, shift: bool) -> Option<Task<Message>> {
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

    pub(super) fn on_keyboard(&mut self, event: keyboard::Event) -> Task<Message> {
        match event {
            keyboard::Event::ModifiersChanged(modifiers) => {
                self.modifiers = modifiers;
                Task::none()
            }
            keyboard::Event::KeyPressed { key, modifiers, repeat, .. } => {
                self.modifiers = modifiers;
                // 按著不放時重複送來的不算：第一下開啟的對話框會馬上被確認。
                if repeat && matches!(key, Key::Named(Named::Enter | Named::Space)) {
                    return Task::none();
                }
                self.on_key(key, modifiers)
            }
            keyboard::Event::KeyReleased { modifiers, .. } => {
                self.modifiers = modifiers;
                Task::none()
            }
        }
    }

    pub(super) fn on_key(&mut self, key: Key, modifiers: Modifiers) -> Task<Message> {
        let (key, modifiers) = crate::platform::normalize_key(key, modifiers);
        // 鎖住時只有鎖定畫面的元件（Enter 由輸入框自己送出），快捷鍵都不作用。
        if self.locked {
            return match key {
                Key::Named(Named::Tab) => self.move_focus(if modifiers.shift() { Step::Previous } else { Step::Next }),
                _ => Task::none(),
            };
        }
        let ctrl = modifiers.command();
        let shift = modifiers.shift();
        let alt = modifiers.alt();

        // 正在拖曳 RSS 的項目：Esc 取消。
        if key == Key::Named(Named::Escape) && self.rss_page.drag.take().is_some() {
            return Task::none();
        }

        // 焦點在按鈕、核取方塊之類的元件上：方向鍵先在同一組裡移動。元件自己沒有用到的空白鍵不做別的事，
        // 不然會操作到看起來沒有焦點的列表；在主畫面，Enter 也一樣。
        if self.widget_focus && self.menu.is_none() && !ctrl && !alt {
            if let Key::Named(named) = key {
                if named == Named::Space || (named == Named::Enter && self.dialog.is_none()) {
                    return Task::none();
                }
                if let Some(task) = (!shift).then(|| self.move_in_group(named)).flatten() {
                    return task;
                }
            }
        }
        if let Some(task) = self.rule_editor_key(&key, ctrl) {
            return task;
        }
        if matches!(self.dialog, Some(Dialog::SearchSources(_))) {
            if let Some(task) = self.source_dialog_key(&key) {
                return task;
            }
        }
        // 對話框開啟時只處理 Esc、Enter 與移動焦點的鍵（見 focus.rs）。
        if self.dialog.is_some() {
            return match key {
                // 設定對話框：Ctrl+Tab／Ctrl+Shift+Tab 換頁（macOS 也是 Ctrl，⌘Tab 是切換程式）。
                Key::Named(Named::Tab) if modifiers.control() && matches!(self.dialog, Some(Dialog::Settings(_))) => {
                    if let Some(Dialog::Settings(form)) = &mut self.dialog {
                        form.page = form.page.step(!shift);
                    }
                    Task::none()
                }
                Key::Named(Named::Tab) => self.move_focus(if shift { Step::Previous } else { Step::Next }),
                Key::Named(Named::Escape) => self.close_dialog(),
                // 回到對話框裡的清單（RSS 規則、搜尋來源）。
                Key::Named(Named::F6) => self.leave_widget(),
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

        if !ctrl && !alt {
            if let Key::Named(named) = key {
                match named {
                    Named::Tab => return self.move_focus(if shift { Step::Previous } else { Step::Next }),
                    // 回到側欄、列表、詳細面板。Esc 先離開按鈕，再按一次才做別的。
                    Named::Escape if self.widget_focus => return self.leave_widget(),
                    Named::F6 => {
                        let leave = self.leave_widget();
                        return Task::batch([leave, self.switch_area(shift)]);
                    }
                    _ => {}
                }
            }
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

    /// F6：在有焦點的區塊之間切換。
    fn switch_area(&mut self, back: bool) -> Task<Message> {
        match self.page {
            Page::Rss => return self.rss_key(&Key::Named(Named::F6)).unwrap_or_else(Task::none),
            Page::Transfers => {}
            _ => return Task::none(),
        }
        self.focus = match (self.focus, back) {
            (FocusArea::Sidebar, false) | (FocusArea::Details, true) => FocusArea::Table,
            (FocusArea::Table, false) | (FocusArea::Sidebar, true) => FocusArea::Details,
            (FocusArea::Details, false) | (FocusArea::Table, true) => FocusArea::Sidebar,
        };
        Task::none()
    }

    /// 用鍵盤開啟列表的右鍵選單：只在列表有焦點、而且有選取的 torrent 時（不然每一項都是停用的）。
    /// Menu 鍵／Shift+F10：開啟有焦點的列表的右鍵選單。
    pub(super) fn open_context_menu(&mut self) -> Task<Message> {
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

    pub(super) fn open_torrent_menu(&mut self) {
        if self.focus == FocusArea::Table && !self.selection.is_empty() {
            self.open_menu_with_keyboard(MenuId::Torrent);
        }
    }

    /// 用鍵盤開啟選單：停在第一個可以選的項目。
    pub(super) fn open_menu_with_keyboard(&mut self, root: MenuId) {
        let list = menu_bar::entries(self, root);
        let highlight = menu_bar::next_focusable(&list, None, true);
        self.menu = Some(MenuState { highlight, ..MenuState::new(root) });
    }

    /// 選單開著時的鍵盤操作。其他快捷鍵在選單開著時都不作用。
    pub(super) fn on_menu_key(&mut self, state: MenuState, key: Key, alt: bool) -> Task<Message> {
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
                        return self.update(Message::MenuPick(Box::new(message)));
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
        let scroll = menu_bar::scroll_to_show(&list, &next, self.window_size);
        next.by_keyboard |= scroll.is_some();
        self.menu = Some(next);
        match scroll {
            Some(y) => {
                operation::scroll_to(menu_bar::MENU_SCROLL_ID, scrollable::AbsoluteOffset { x: None, y: Some(y) })
            }
            None => Task::none(),
        }
    }

    /// 側欄有焦點時，上下鍵在「狀態」篩選之間移動。
    pub(super) fn navigate_sidebar(&mut self, key: Named) -> Task<Message> {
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
    pub(super) fn navigate_tabs(&mut self, key: Named) -> Task<Message> {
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
}
