// qbt-rs — 主視窗版面：選單列／工具列／側欄＋列表＋詳細面板／狀態列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面結構以 qBittorrent 為準（src/gui/mainwindow.ui）：
// 側欄篩選在左，右邊上面是 torrent 列表、下面是詳細分頁，最下面是狀態列。

use iced::widget::{button, column, container, mouse_area, opaque, pane_grid, row, space, text, Stack};
use iced::{Alignment, Element, Length};

use crate::app::{App, FocusArea, Message, Page, PaneKind};
use crate::theme::{self, size, IconTone, Surface};

use super::icons::{icon, Icon};
use super::widgets::{body, hline, vline};
use super::{details, dialogs, menu_bar, rss, sidebar, status_bar, toolbar, torrent_table};

pub fn view(app: &App) -> Element<'_, Message> {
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
        layout = layout.push(container(super::log::view(app)).height(Length::Fill).style(theme::surface(Surface::List)));
        return finish(app, layout);
    }
    if app.page == Page::Search && app.search_widget {
        layout = layout.push(container(super::search::view(app)).height(Length::Fill));
        return finish(app, layout);
    }

    let table = container(torrent_table::view(app))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::focus_frame(Surface::List, app.focus == FocusArea::Table));

    let main: Element<'_, Message> = if app.settings.show_details {
        // 上下分隔用 pane_grid，可以拖曳調整列表與詳細面板的比例。
        pane_grid(&app.panes, move |_pane, kind, _maximized| {
            pane_grid::Content::new(match kind {
                PaneKind::Table => Element::from(
                    container(torrent_table::view(app))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(theme::focus_frame(Surface::List, app.focus == FocusArea::Table)),
                ),
                PaneKind::Details => Element::from(
                    container(details::view(app))
                        .width(Length::Fill)
                        .height(Length::Fill)
                        .style(theme::focus_frame(Surface::Panel, app.focus == FocusArea::Details)),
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
                    .style(theme::focus_frame(Surface::Sidebar, app.focus == FocusArea::Sidebar)),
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

    let mut layers: Vec<Element<'_, Message>> = vec![base.into()];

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
        layers.push(
            opaque(
                mouse_area(
                    container(opaque(dialogs::view(app, dialog)))
                        .center_x(Length::Fill)
                        .center_y(Length::Fill)
                        .style(theme::scrim),
                )
                .on_press(Message::CloseDialog),
            ),
        );
    }

    if layers.len() == 1 {
        layers.pop().unwrap_or_else(|| space().into())
    } else {
        Stack::with_children(layers).width(Length::Fill).height(Length::Fill).into()
    }
}

/// 錯誤或提示訊息列：圖示＋文字（不只靠顏色），可以用按鈕或 Esc 關閉。
fn notice_bar(notice: &str) -> Element<'_, Message> {
    container(
        row![
            icon(Icon::Warning, size::ICON, IconTone::Status(crate::model::StatusGroup::Error)),
            body(notice).width(Length::Fill),
            button(text("關閉").size(size::TEXT_SMALL).font(theme::FONT_UI))
                .padding([size::SPACE_1, size::SPACE_3])
                .style(theme::secondary_button)
                .on_press(Message::DismissNotice),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_1, size::SPACE_3])
    .width(Length::Fill)
    .style(theme::surface(Surface::Panel))
    .into()
}
