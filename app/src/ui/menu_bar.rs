// qbt-rs — 選單列（iced_aw::MenuBar）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 選單結構與快捷鍵對照 qBittorrent 的 src/gui/mainwindow.ui 與 mainwindow.cpp。
// 還沒有實作的功能（搜尋引擎、RSS、Torrent 建立器等）先不放進選單，不顯示按了沒反應的項目。

use iced::widget::{button, container, row, space};
use iced::{Alignment, Element, Length, Renderer, Theme};
use iced_aw::menu::{Item, Menu, MenuBar};

use crate::app::{Action, App, Dialog, Message, ThemePref};
use crate::format::UnitSystem;
use crate::theme::{self, size, IconTone};

use super::icons::{icon, Icon};
use super::widgets::{hline, label, small};

type MenuItem<'a> = Item<'a, Message, Theme, Renderer>;

pub fn view(app: &App) -> Element<'_, Message> {
    let has_selection = !app.selection.is_empty();
    let on = |action: Action| has_selection.then(|| Message::Do(action));
    let caps = app.capabilities;
    let settings = app.settings;

    let file = root(
        "檔案",
        vec![
            item("新增 torrent 檔案…", "Ctrl+O", Some(Message::OpenDialog(app.new_add_dialog(false)))),
            item("新增 torrent 連結…", "Ctrl+Shift+O", Some(Message::OpenDialog(app.new_add_dialog(true)))),
            separator(),
            item("結束", "Ctrl+Q", Some(Message::Exit)),
        ],
    );

    let edit = root(
        "編輯",
        vec![
            item("開始", "Ctrl+S", on(Action::Start)),
            item("停止", "Ctrl+P", on(Action::Stop)),
            item("強制開始", "Ctrl+M", on(Action::ForceStart).filter(|_| caps.force_start)),
            separator(),
            item("移除…", "Delete", on(Action::Remove)),
            item("強制重新檢查", "Ctrl+R", on(Action::Recheck).filter(|_| caps.recheck)),
            item("強制重新宣告", "", on(Action::Reannounce).filter(|_| caps.reannounce)),
            separator(),
            item("移到佇列頂端", "Ctrl+Shift++", on(Action::QueueTop).filter(|_| caps.queue)),
            item("佇列上移", "Ctrl++", on(Action::QueueUp).filter(|_| caps.queue)),
            item("佇列下移", "Ctrl+-", on(Action::QueueDown).filter(|_| caps.queue)),
            item("移到佇列底端", "Ctrl+Shift+-", on(Action::QueueBottom).filter(|_| caps.queue)),
            separator(),
            item("全選", "Ctrl+A", Some(Message::Do(Action::SelectAll))),
        ],
    );

    let view = root(
        "檢視",
        vec![
            check_item("工具列", settings.show_toolbar, Message::ToggleToolbar),
            check_item("狀態列", settings.show_status_bar, Message::ToggleStatusBar),
            check_item("篩選側欄", settings.show_sidebar, Message::ToggleSidebar),
            check_item("詳細面板", settings.show_details, Message::ToggleDetails),
            separator(),
            submenu(
                "主題",
                vec![
                    check_item("跟隨系統", settings.theme == ThemePref::System, Message::SetTheme(ThemePref::System)),
                    check_item("淺色", settings.theme == ThemePref::Light, Message::SetTheme(ThemePref::Light)),
                    check_item("深色", settings.theme == ThemePref::Dark, Message::SetTheme(ThemePref::Dark)),
                ],
            ),
            submenu(
                "單位",
                vec![
                    check_item("二進位（KiB、MiB、GiB）", settings.units == UnitSystem::Binary, Message::SetUnits(UnitSystem::Binary)),
                    check_item("十進位（KB、MB、GB）", settings.units == UnitSystem::Decimal, Message::SetUnits(UnitSystem::Decimal)),
                ],
            ),
            check_item("減少動態效果", settings.reduce_motion, Message::SetReduceMotion(!settings.reduce_motion)),
        ],
    );

    let tools = root(
        "工具",
        vec![
            item("設定…", "Alt+O", Some(Message::OpenDialog(Dialog::Settings))),
            separator(),
            item("全域下載速率限制…", "", Some(Message::OpenGlobalLimit { upload: false })),
            item("全域上傳速率限制…", "", Some(Message::OpenGlobalLimit { upload: true })),
            check_item("替代速率限制", app.session.alt_speed_enabled, Message::ToggleAltSpeed),
        ],
    );

    let help = root("說明", vec![item("關於 qbt-rs", "", Some(Message::OpenDialog(Dialog::About)))]);

    let bar = MenuBar::new(vec![file, edit, view, tools, help])
        .height(Length::Fixed(size::MENU_BAR_HEIGHT))
        .spacing(size::SPACE_1 / 2.0)
        .padding([0.0, size::SPACE_1])
        .style(theme::menu_bar);

    container(bar).width(Length::Fill).style(theme::surface(theme::Surface::Base)).into()
}

fn menu(items: Vec<MenuItem<'_>>) -> Menu<'_, Message, Theme, Renderer> {
    Menu::new(items).max_width(size::MENU_WIDTH).offset(size::SPACE_1).spacing(0.0).padding(size::SPACE_1)
}

/// 選單列上的根項目。
fn root<'a>(title: &'a str, items: Vec<MenuItem<'a>>) -> MenuItem<'a> {
    Item::with_menu(
        button(container(label(title)).center_y(Length::Fill))
            .height(Length::Fixed(size::MENU_BAR_HEIGHT - size::SPACE_1))
            .padding([0.0, size::SPACE_2])
            .style(theme::menu_root)
            .on_press(Message::Noop),
        menu(items),
    )
}

/// 項目左邊固定留一格給勾號，文字才會對齊。
fn check_slot<'a>(checked: bool) -> Element<'a, Message> {
    if checked {
        icon(Icon::Check, size::ICON_SMALL, IconTone::Primary).into()
    } else {
        space().width(Length::Fixed(size::ICON_SMALL)).into()
    }
}

fn entry<'a>(checked: bool, title: &'a str, trailing: Element<'a, Message>, message: Option<Message>) -> MenuItem<'a> {
    Item::new(
        button(
            row![check_slot(checked), label(title).width(Length::Fill), trailing]
                .spacing(size::SPACE_2)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_ITEM_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .style(theme::menu_item)
        .on_press_maybe(message),
    )
}

/// 一般項目；`message` 為 `None` 時停用。
pub fn item<'a>(title: &'a str, shortcut: &'a str, message: Option<Message>) -> MenuItem<'a> {
    entry(false, title, small(shortcut).style(theme::text_secondary).into(), message)
}

/// 可勾選的項目。勾號是圖示，不是只靠顏色表示狀態。
pub fn check_item<'a>(title: &'a str, checked: bool, message: Message) -> MenuItem<'a> {
    entry(checked, title, space().width(Length::Shrink).into(), Some(message))
}

/// 子選單。
fn submenu<'a>(title: &'a str, items: Vec<MenuItem<'a>>) -> MenuItem<'a> {
    Item::with_menu(
        button(
            row![
                check_slot(false),
                label(title).width(Length::Fill),
                icon(Icon::ChevronRight, size::ICON_SMALL, IconTone::Secondary),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(size::MENU_ITEM_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .style(theme::menu_item)
        .on_press(Message::Noop),
        menu(items),
    )
}

pub fn separator<'a>() -> MenuItem<'a> {
    Item::new(container(hline()).padding([size::SPACE_1, 0.0]))
}
