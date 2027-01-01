// qbt-rs — 工具列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 按鈕順序對照 qBittorrent 的 mainwindow.ui（toolBar）：
// 新增檔案、新增連結、移除｜開始、停止、佇列頂端／上移／下移／底端｜設定。
// 右邊是名稱篩選框（Ctrl+F／Ctrl+E）。

use iced::widget::{container, row, space, text_input};
use iced::{Alignment, Element, Length};

use crate::app::{Action, App, Message, SEARCH_ID};
use crate::theme::{self, size, Surface};

use super::focusable::{group, named};
use super::icons::Icon;
use super::widgets::{icon_button, vline};

pub fn view(app: &App) -> Element<'_, Message> {
    let has_selection = !app.selection.is_empty();
    let on = |action: Action, enabled: bool| (has_selection && enabled).then(|| Message::Do(action));
    let caps = app.capabilities;

    // 依選取內容決定按鈕是否可用：全部都已停止就不能再按「停止」。
    let can_start = app.selection_any(|t| t.stopped);
    let can_stop = app.selection_any(|t| !t.stopped);
    let can_queue = caps.queue && app.selection_any(|t| t.queue_position.is_some());

    let separator =
        || container(vline()).height(Length::Fixed(size::TOOLBAR_BUTTON - size::SPACE_2)).padding([0.0, size::SPACE_1]);

    let search = text_input("篩選 torrent 名稱…", &app.search)
        .id(SEARCH_ID)
        .on_input(Message::SearchChanged)
        .font(theme::FONT_UI)
        .size(size::TEXT_TABLE)
        .padding([size::SPACE_1 + 1.0, size::SPACE_2])
        .width(Length::Fixed(size::SEARCH_WIDTH))
        .style(theme::text_field);

    let buttons = group(
        row![
            icon_button(
                Icon::FilePlus,
                "新增 torrent 檔案（Ctrl+O）",
                Some(Message::OpenDialog(Box::new(app.new_add_dialog(false))))
            ),
            icon_button(
                Icon::Link,
                "新增 torrent 連結（Ctrl+Shift+O）",
                Some(Message::OpenDialog(Box::new(app.new_add_dialog(true))))
            ),
            icon_button(Icon::Trash, "移除（Delete）", on(Action::Remove, true)),
            separator(),
            icon_button(Icon::Play, "開始（Ctrl+S）", on(Action::Start, can_start)),
            icon_button(Icon::Pause, "停止（Ctrl+P）", on(Action::Stop, can_stop)),
            separator(),
            icon_button(Icon::ChevronsUp, "移到佇列頂端（Ctrl+Shift++）", on(Action::QueueTop, can_queue)),
            icon_button(Icon::ChevronUp, "佇列上移（Ctrl++）", on(Action::QueueUp, can_queue)),
            icon_button(Icon::ChevronDown, "佇列下移（Ctrl+-）", on(Action::QueueDown, can_queue)),
            icon_button(Icon::ChevronsDown, "移到佇列底端（Ctrl+Shift+-）", on(Action::QueueBottom, can_queue)),
            separator(),
            icon_button(
                Icon::Settings,
                "設定（Alt+O）",
                Some(Message::OpenDialog(Box::new(app.new_settings_dialog())))
            ),
            // qBittorrent 工具列的「鎖定」。
            icon_button(Icon::Lock, "鎖定 qbt-rs（Ctrl+L）", Some(Message::Lock)),
        ]
        .spacing(size::SPACE_1)
        .align_y(Alignment::Center),
    );

    container(row![buttons, space().width(Length::Fill), named("篩選 torrent 名稱", search)].align_y(Alignment::Center))
        .height(Length::Fixed(size::TOOLBAR_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .center_y(Length::Fixed(size::TOOLBAR_HEIGHT))
        .width(Length::Fill)
        .style(theme::surface(Surface::Base))
        .into()
}
