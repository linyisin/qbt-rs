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

use iced::widget::{button, column, container, mouse_area, row, space, Column as Col, Row};
use iced::{Alignment, Element, Length, Padding};

use crate::app::{Action, App, Dialog, MenuState, Message, ThemePref};
use crate::format::UnitSystem;
use crate::theme::{self, size, IconTone};

use super::icons::{icon, Icon};
use super::widgets::{hline, label, small, text_width};

/// 選單列上的五個選單。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    File,
    Edit,
    View,
    Tools,
    Help,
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
        }
    }

    pub fn index(self) -> usize {
        MenuId::ALL.iter().position(|m| *m == self).unwrap_or(0)
    }

    /// 往左右切換選單（循環）。
    pub fn step(self, forward: bool) -> MenuId {
        let n = MenuId::ALL.len();
        let i = self.index();
        MenuId::ALL[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }
}

/// 選單裡的一個項目。
#[derive(Clone, Debug)]
pub enum Entry {
    /// 一般項目。`message` 為 `None` 時停用；`checked` 為 `Some` 時是可勾選的項目。
    Action { title: &'static str, shortcut: &'static str, message: Option<Message>, checked: Option<bool> },
    Submenu { title: &'static str, entries: Vec<Entry> },
    Separator,
}

impl Entry {
    fn action(title: &'static str, shortcut: &'static str, message: Option<Message>) -> Entry {
        Entry::Action { title, shortcut, message, checked: None }
    }

    fn check(title: &'static str, checked: bool, message: Message) -> Entry {
        Entry::Action { title, shortcut: "", message: Some(message), checked: Some(checked) }
    }

    /// 鍵盤可以停在這一項嗎（分隔線與停用的項目跳過）。
    pub fn is_focusable(&self) -> bool {
        match self {
            Entry::Action { message, .. } => message.is_some(),
            Entry::Submenu { .. } => true,
            Entry::Separator => false,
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
            Entry::action("新增 torrent 檔案…", "Ctrl+O", Some(Message::OpenDialog(app.new_add_dialog(false)))),
            Entry::action("新增 torrent 連結…", "Ctrl+Shift+O", Some(Message::OpenDialog(app.new_add_dialog(true)))),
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
                    Entry::check("二進位（KiB、MiB、GiB）", settings.units == UnitSystem::Binary, Message::SetUnits(UnitSystem::Binary)),
                    Entry::check("十進位（KB、MB、GB）", settings.units == UnitSystem::Decimal, Message::SetUnits(UnitSystem::Decimal)),
                ],
            },
            Entry::check("減少動態效果", settings.reduce_motion, Message::SetReduceMotion(!settings.reduce_motion)),
        ],
        MenuId::Tools => vec![
            Entry::action("設定…", "Alt+O", Some(Message::OpenDialog(app.new_settings_dialog()))),
            Entry::Separator,
            Entry::action("全域下載速率限制…", "", Some(Message::OpenGlobalLimit { upload: false })),
            Entry::action("全域上傳速率限制…", "", Some(Message::OpenGlobalLimit { upload: true })),
            Entry::Action {
                title: "替代速率限制",
                shortcut: "",
                message: caps.alt_speed.then_some(Message::ToggleAltSpeed),
                checked: Some(app.session.alt_speed_enabled),
            },
        ],
        MenuId::Help => vec![Entry::action("關於 qbt-rs", "", Some(Message::OpenDialog(Dialog::About)))],
    }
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
        bar = bar.push(mouse_area(root).on_enter(Message::MenuHover(menu)));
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
    let x = dropdown_x(state.root);
    let y = size::MENU_BAR_HEIGHT;

    let mut layers: Row<'_, Message> = row![panel(&list, state.highlight, state.sub.map(|s| s.0), false)];
    if let Some((index, sub_highlight)) = state.sub {
        if let Some(Entry::Submenu { entries: sub, .. }) = list.get(index) {
            // 子選單接在父選單右邊，上緣對齊觸發的那一項。
            let top = entry_offset(&list, index);
            layers = layers.push(
                container(panel(sub, sub_highlight, None, true))
                    .padding(Padding { top, ..Padding::ZERO }),
            );
        }
    }
    container(layers).padding(Padding { top: y, left: x, ..Padding::ZERO }).into()
}

/// 一個選單面板。
fn panel<'a>(list: &[Entry], highlight: Option<usize>, open_sub: Option<usize>, is_sub: bool) -> Element<'a, Message> {
    let mut items: Col<'a, Message> = column![];
    for (index, entry) in list.iter().enumerate() {
        let active = highlight == Some(index) || open_sub == Some(index);
        items = items.push(item(entry.clone(), index, active, is_sub));
    }
    container(items)
        .width(Length::Fixed(size::MENU_WIDTH))
        .padding([size::SPACE_1, 0.0])
        .style(theme::elevated)
        .into()
}

/// 項目左邊固定留一格給勾號，文字才會對齊。勾號是圖示，不只靠顏色表示狀態。
fn check_slot<'a>(checked: bool) -> Element<'a, Message> {
    if checked {
        icon(Icon::Check, size::ICON_SMALL, IconTone::Primary).into()
    } else {
        space().width(Length::Fixed(size::ICON_SMALL)).into()
    }
}

fn item<'a>(entry: Entry, index: usize, active: bool, is_sub: bool) -> Element<'a, Message> {
    // 滑鼠移到子選單項目上就直接展開（桌面選單的慣例）。
    let hover = match (&entry, is_sub) {
        (_, true) => Message::MenuSubHighlight(index),
        (Entry::Submenu { .. }, false) => Message::MenuSubOpen(index),
        _ => Message::MenuHighlight(index),
    };
    let (content, on_press): (Element<'a, Message>, Option<Message>) = match entry {
        Entry::Separator => {
            return container(hline()).padding([size::SPACE_1, size::SPACE_2]).into();
        }
        Entry::Action { title, shortcut, message, checked } => (
            row![
                check_slot(checked == Some(true)),
                label(title).width(Length::Fill),
                small(shortcut).style(theme::text_secondary),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .into(),
            message.map(|m| Message::MenuPick(Box::new(m))),
        ),
        Entry::Submenu { title, .. } => (
            row![
                check_slot(false),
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
    mouse_area(item).on_enter(hover).into()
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
    fn step_wraps_around() {
        assert_eq!(MenuId::File.step(false), MenuId::Help);
        assert_eq!(MenuId::Help.step(true), MenuId::File);
        assert_eq!(MenuId::Edit.step(true), MenuId::View);
    }
}
