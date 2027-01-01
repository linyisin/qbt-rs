// qbt-rs — 主視窗版面：選單列／工具列／側欄＋列表＋詳細面板／狀態列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面結構以 qBittorrent 為準（src/gui/mainwindow.ui）：
// 側欄篩選在左，右邊上面是 torrent 列表、下面是詳細分頁，最下面是狀態列。

use iced::widget::{button, column, container, mouse_area, opaque, pane_grid, row, space, text, Stack};
use iced::{Alignment, Element, Length};

use crate::a11y::tree::{Info, Role};
use crate::app::{App, FocusArea, Message, Page, PaneKind, DIALOG};
use crate::theme::{self, size, IconTone, Surface};

use super::focusable::{described, focusable, shield, Kind};
use super::icons::{icon, Icon};
use super::widgets::{body, hline, vline};
use super::{details, dialogs, menu_bar, rss, sidebar, status_bar, toolbar, torrent_table};

pub fn view(app: &App) -> Element<'_, Message> {
    if app.locked {
        return lock_screen(app);
    }
    let mut layout = column![menu_bar::view(app), hline()];

    if app.settings.show_toolbar {
        layout = layout.push(toolbar::view(app)).push(hline());
    }
    // RSS 閱讀器開啟時才有分頁列（qBittorrent 的 HidableTabWidget：只有一個分頁時隱藏分頁列）。
    if app.rss.settings.show_widget || app.search_widget || app.log_page.enabled {
        layout = layout.push(rss::page_tabs(app));
    }
    if app.page == Page::Rss && app.rss.settings.show_widget {
        layout = layout.push(container(rss::view(app)).height(Length::Fill));
        return finish(app, layout);
    }
    if app.page == Page::Log && app.log_page.enabled {
        layout =
            layout.push(container(super::log::view(app)).height(Length::Fill).style(theme::surface(Surface::List)));
        return finish(app, layout);
    }
    if app.page == Page::Search && app.search_widget {
        layout = layout.push(container(super::search::view(app)).height(Length::Fill));
        return finish(app, layout);
    }

    let table = container(torrent_table::view(app))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::focus_frame(Surface::List, app.area_focused(FocusArea::Table)));

    let main: Element<'_, Message> = if app.settings.show_details {
        // 上下分隔用 pane_grid，可以拖曳調整列表與詳細面板的比例。
        pane_grid(&app.panes, move |_pane, kind, _maximized| {
            pane_grid::Content::new(match kind {
                PaneKind::Table => Element::from(
                    container(torrent_table::view(app))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(theme::focus_frame(Surface::List, app.area_focused(FocusArea::Table))),
                ),
                PaneKind::Details => Element::from(
                    container(details::view(app))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(theme::focus_frame(Surface::Panel, app.area_focused(FocusArea::Details))),
                ),
            })
        })
        .spacing(size::DIVIDER)
        .min_size(size::HEADER_HEIGHT + size::ROW_HEIGHT * 2.0)
        .on_resize(size::SPACE_2, Message::PaneResized)
        .style(theme::pane_grid)
        .into()
    } else {
        table.into()
    };

    let mut content = row![];
    if app.settings.show_sidebar {
        content = content
            .push(
                container(sidebar::view(app))
                    .width(Length::Fixed(size::SIDEBAR_WIDTH))
                    .height(Length::Fill)
                    .style(theme::focus_frame(Surface::Sidebar, app.area_focused(FocusArea::Sidebar))),
            )
            .push(vline());
    }
    content = content.push(main);
    layout = layout.push(container(content).height(Length::Fill).style(theme::divider_background));

    finish(app, layout)
}

/// 版面的下半部（訊息列、狀態列）與疊在最上層的選單、對話框，兩個分頁共用。
fn finish<'a>(app: &'a App, mut layout: iced::widget::Column<'a, Message>) -> Element<'a, Message> {
    if let Some(notice) = &app.notice {
        layout = layout.push(hline()).push(notice_bar(notice));
    }
    if app.settings.show_status_bar {
        layout = layout.push(hline()).push(status_bar::view(app));
    }

    let base = container(layout).width(Length::Fill).height(Length::Fill).style(theme::surface(Surface::Base));

    // 選單與對話框開著時，底下的主畫面不收鍵盤。
    let covered = app.menu.is_some() || app.dialog.is_some();
    let on_press = app.widget_focus.then_some(Message::WidgetFocus(false));
    let mut layers: Vec<Element<'_, Message>> = vec![shield(base, covered, on_press.clone()).into()];

    // 下拉選單：選單列以下鋪一層透明的點擊區，點選單外面就關閉；選單列本身不蓋住，
    // 滑鼠移到別的根項目時才能直接切換。用鍵盤開啟的右鍵選單不屬於選單列，整個視窗都蓋住。
    if let Some(state) = app.menu {
        let top = if state.root.is_context_menu() { 0.0 } else { size::MENU_BAR_HEIGHT };
        layers.push(
            column![
                space().height(Length::Fixed(top)),
                mouse_area(container(space()).width(Length::Fill).height(Length::Fill))
                    .on_press(Message::MenuClose)
                    .on_right_press(Message::MenuClose),
            ]
            .into(),
        );
        layers.push(menu_bar::dropdown(app, state));
    }

    if let Some(dialog) = &app.dialog {
        let layer = opaque(
            mouse_area(
                container(opaque(dialogs::view_with_pick_error(app, dialog)))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .id(DIALOG)
                    .style(theme::scrim),
            )
            .on_press(Message::CloseDialog),
        );
        layers.push(shield(layer, false, on_press).into());
    }

    layers.extend(rss::drag_hint(app));
    if let Some(hint) = app.drop_hint() {
        layers.push(drop_zone(hint));
    }

    // 只有一層也用 Stack：外層的元件種類變了，iced 會丟掉底下元件的狀態（捲動位置、按著的列）。
    Stack::with_children(layers).width(Length::Fill).height(Length::Fill).into()
}

/// 從其他程式拖東西到視窗上時的說明。
fn drop_zone(hint: &str) -> Element<'_, Message> {
    let card = row![icon(Icon::FilePlus, size::ICON, IconTone::Accent), super::widgets::heading(hint)]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center);
    container(container(card).padding(size::SPACE_6).style(theme::dialog))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::drop_zone)
        .into()
}

/// 錯誤或提示訊息列：圖示＋文字（不只靠顏色），可以用按鈕或 Esc 關閉。
fn notice_bar(notice: &str) -> Element<'_, Message> {
    let bar = container(
        row![
            icon(Icon::Warning, size::ICON, IconTone::Status(crate::model::StatusGroup::Error)),
            body(notice).width(Length::Fill),
            focusable(
                button(text("關閉").size(size::TEXT_SMALL).font(theme::FONT_UI))
                    .padding([size::SPACE_1, size::SPACE_3])
                    .style(theme::secondary_button)
                    .on_press(Message::DismissNotice),
                Kind::Button,
            ),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_1, size::SPACE_3])
    .width(Length::Fill)
    .style(theme::surface(Surface::Panel));
    described(bar, Info::new(Role::Alert)).into()
}

/// 鎖定畫面（qBittorrent 鎖住時把視窗藏起來，再打開要先輸入密碼）：整個視窗只剩密碼輸入框，
/// 看不到 torrent 列表與任何操作。
fn lock_screen(app: &App) -> Element<'_, Message> {
    use iced::widget::text_input;
    let field = text_input("", &app.unlock_input)
        .id(crate::app::UNLOCK_INPUT_ID)
        .on_input(Message::UnlockInput)
        .on_submit(Message::Unlock)
        .secure(!app.unlock_show)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    let mut card = column![
        row![icon(Icon::Lock, size::ICON, IconTone::Accent), super::widgets::heading("qbt-rs 已鎖定")]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
        body("輸入鎖定密碼以解鎖。下載與做種會在背景繼續。"),
        column![super::widgets::small("密碼").style(theme::text_secondary), field].spacing(size::SPACE_1),
    ]
    .spacing(size::SPACE_3);
    if let Some(error) = &app.unlock_error {
        card = card.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(crate::model::status_group::StatusGroup::Error)),
                super::widgets::small(error.as_str())
                    .style(theme::status_text(crate::model::status_group::StatusGroup::Error)),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    }
    card = card.push(
        focusable(
            iced::widget::checkbox(app.unlock_show)
                .label("顯示密碼")
                .on_toggle(Message::ShowLockPassword)
                .size(size::ICON)
                .text_size(size::TEXT_BODY)
                .font(theme::FONT_UI)
                .spacing(size::SPACE_2)
                .style(theme::check),
            Kind::Check,
        )
        .checked(app.unlock_show),
    );
    let unlock = (!app.unlock_input.is_empty()).then_some(Message::Unlock);
    card = card.push(row![space().width(Length::Fill), super::widgets::primary_button("解鎖", unlock)]);
    container(container(card).width(Length::Fixed(size::LOCK_CARD_WIDTH)).padding(size::SPACE_6).style(theme::dialog))
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::surface(Surface::Base))
        .into()
}
