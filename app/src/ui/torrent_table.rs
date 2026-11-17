// qbt-rs — torrent 列表
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 為什麼不用 iced_table／iced_table2：
//   已讀過 iced_table 0.14.0 與 iced_table2 0.14.2 的原始碼（src/lib.rs），兩者的 body 都是
//   `column(rows.iter()…)`，每一幀會為「所有」列建立元件，沒有只畫可見列的機制；
//   on_scroll 也只回報水平位移。CLAUDE.md 要求大量 torrent 時只畫看得見的列，
//   所以這裡自己組：表頭與內容各一個 scrollable，水平位移同步（做法參考 iced_table），
//   內容只建立可見範圍內的列，上下用等高的空白撐出捲動範圍。
//
// 欄位、對齊、預設顯示、排序規則都來自 `model::Column`（翻譯自 qBittorrent）。

use iced::widget::text::Wrapping;
use iced::widget::{
    button, checkbox, column, container, mouse_area, progress_bar, row, scrollable, space, tooltip, Column as Col, Row,
};
use iced::{mouse, Alignment, Color, Element, Length, Padding};
use iced_aw::ContextMenu;

use crate::app::{Action, App, ColumnState, Message, TABLE_BODY_ID, TABLE_HEADER_ID};
use crate::model::{Align, Column, StatusGroup, TorrentSnapshot};
use crate::theme::{self, size, IconTone, Surface};

use super::icons::{icon, Icon};
use super::widgets::{ellipsize, hline, label, number, small, tip, vline};

pub fn view(app: &App) -> Element<'_, Message> {
    let columns: Vec<ColumnState> = app.visible_columns().copied().collect();
    let table_width: f32 = columns.iter().map(|c| c.width).sum();

    let header = header(app, &columns);

    if app.order.is_empty() {
        return column![header, hline(), empty_state(app)].into();
    }

    let range = app.visible_rows();
    let top = range.start as f32 * size::ROW_HEIGHT;
    let bottom = (app.order.len() - range.end) as f32 * size::ROW_HEIGHT;

    let mut rows: Col<'_, Message> = column![space().width(Length::Fixed(table_width)).height(Length::Fixed(top))];
    for id in &app.order[range] {
        if let Some(torrent) = app.torrent(id) {
            rows = rows.push(table_row(app, torrent, &columns, table_width));
        }
    }
    rows = rows.push(space().width(Length::Fixed(table_width)).height(Length::Fixed(bottom)));

    let bar = || scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0);
    let body = scrollable(rows)
        .id(TABLE_BODY_ID)
        .direction(scrollable::Direction::Both { vertical: bar(), horizontal: bar() })
        .on_scroll(Message::TableScrolled)
        .style(theme::scrollbar)
        .width(Length::Fill)
        .height(Length::Fill);

    let body = ContextMenu::new(body, move || context_menu(app)).style(theme::context_menu);

    column![header, hline(), body].into()
}

// ───────────────────────────── 表頭 ─────────────────────────────

fn header<'a>(app: &'a App, columns: &[ColumnState]) -> Element<'a, Message> {
    let mut cells: Row<'a, Message> = row![];
    for state in columns {
        cells = cells.push(header_cell(app, *state));
    }
    // 內容區右邊有垂直捲軸，表頭補上同樣的寬度才會對齊。
    cells = cells.push(space().width(Length::Fixed(size::SCROLLBAR + 4.0)));

    let strip = scrollable(cells)
        .id(TABLE_HEADER_ID)
        .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::hidden()))
        .width(Length::Fill)
        .height(Length::Fixed(size::HEADER_HEIGHT));

    let strip = container(strip).width(Length::Fill).style(theme::surface(Surface::Header));

    // 在表頭按右鍵：選擇要顯示的欄位。
    ContextMenu::new(strip, move || column_menu(app)).style(theme::context_menu).into()
}

fn header_cell<'a>(app: &'a App, state: ColumnState) -> Element<'a, Message> {
    let column = state.column;
    let sorted = app.sort.column == column;
    let handle = size::RESIZE_HANDLE;
    let text_width = state.width - handle - size::CELL_PADDING * 2.0 - if sorted { size::ICON_SMALL + 4.0 } else { 0.0 };
    let (title, cut) = ellipsize(column.title(), text_width, size::TEXT_SMALL, false);
    let title = small(title.into_owned()).font(theme::FONT_UI_MEDIUM);

    // 排序方向用箭頭圖示表示（不只靠顏色）。
    let arrow: Option<Element<'a, Message>> = sorted.then(|| {
        icon(
            if app.sort.descending { Icon::ChevronDown } else { Icon::ChevronUp },
            size::ICON_SMALL,
            IconTone::Secondary,
        )
        .into()
    });

    let mut content: Row<'a, Message> = row![].spacing(size::SPACE_1).align_y(Alignment::Center).height(Length::Fill);
    match column.align() {
        Align::Left => {
            content = content.push(title).push(space().width(Length::Fill));
            if let Some(arrow) = arrow {
                content = content.push(arrow);
            }
        }
        Align::Right => {
            if let Some(arrow) = arrow {
                content = content.push(arrow);
            }
            content = content.push(space().width(Length::Fill)).push(title);
        }
    }

    let sort_button = button(content)
        .width(Length::Fixed(state.width - handle))
        .height(Length::Fixed(size::HEADER_HEIGHT))
        .padding([0.0, size::CELL_PADDING])
        .style(theme::header_cell)
        .on_press(Message::Sort(column));

    let hint = match (column.header_tooltip(), cut) {
        (Some(hint), _) => Some(hint),
        (None, true) => Some(column.title()),
        (None, false) => None,
    };
    let sort_button: Element<'a, Message> = match hint {
        Some(hint) => tip(sort_button, hint, tooltip::Position::Bottom),
        None => sort_button.into(),
    };

    // 欄與欄之間的分隔線同時是調整寬度的把手。
    let grip = mouse_area(
        container(vline())
            .width(Length::Fixed(handle))
            .height(Length::Fixed(size::HEADER_HEIGHT))
            .padding(Padding { top: size::SPACE_1, right: 0.0, bottom: size::SPACE_1, left: handle - size::DIVIDER }),
    )
    .interaction(mouse::Interaction::ResizingHorizontally)
    .on_press(Message::ColumnResizeStart(column));

    row![sort_button, grip].into()
}

/// 表頭右鍵選單：38 個欄位的顯示開關。
fn column_menu<'a>(app: &'a App) -> Element<'a, Message> {
    let mut list: Col<'a, Message> = column![].spacing(size::SPACE_1).padding(size::SPACE_2);
    for state in &app.columns {
        let column = state.column;
        let title = if column == Column::QueuePosition { "#（佇列位置）" } else { column.title() };
        let mut check = checkbox(state.visible)
            .label(title)
            .size(size::ICON_SMALL)
            .text_size(size::TEXT_TABLE)
            .font(theme::FONT_UI)
            .spacing(size::SPACE_2)
            .style(theme::check);
        // 名稱欄不能隱藏。
        if column.can_hide() {
            check = check.on_toggle(move |_| Message::ToggleColumn(column));
        }
        list = list.push(check);
    }
    container(
        scrollable(list)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
            ))
            .style(theme::scrollbar),
    )
    .width(Length::Fixed(size::MENU_WIDTH))
    .max_height(420.0)
    .style(theme::elevated)
    .into()
}

// ───────────────────────────── 內容 ─────────────────────────────

fn table_row<'a>(app: &'a App, torrent: &'a TorrentSnapshot, columns: &[ColumnState], table_width: f32) -> Element<'a, Message> {
    let selected = app.selection.contains(&torrent.id);
    let is_cursor = app.cursor.as_ref() == Some(&torrent.id) && app.focus == crate::app::FocusArea::Table;

    let mut cells: Row<'a, Message> = row![].height(Length::Fill);
    for state in columns {
        cells = cells.push(cell(app, torrent, *state));
    }

    let id = torrent.id.clone();
    mouse_area(
        button(cells)
            .width(Length::Fixed(table_width))
            .height(Length::Fixed(size::ROW_HEIGHT))
            .padding(0)
            .style(theme::table_row(selected, is_cursor))
            .on_press(Message::RowPressed(id.clone())),
    )
    .on_right_press(Message::RowRightPressed(id.clone()))
    .on_double_click(Message::RowDoubleClicked(id))
    .into()
}

fn cell<'a>(app: &'a App, torrent: &'a TorrentSnapshot, state: ColumnState) -> Element<'a, Message> {
    let column = state.column;
    let tokens = app.tokens();
    let group = StatusGroup::of(torrent.state);
    let inner = state.width - size::CELL_PADDING * 2.0;

    let content: Element<'a, Message> = match column {
        // 名稱：狀態圖示＋名稱，下方是 4px 的進度條。
        Column::Name => {
            let text_width = inner - size::ICON_SMALL - size::SPACE_1 - 2.0;
            let (name, cut) = ellipsize(&torrent.name, text_width, size::TEXT_TABLE, false);
            let name_line = row![
                icon(Icon::from(group.icon()), size::ICON_SMALL, IconTone::Status(group)),
                label(name.into_owned()),
            ]
            .spacing(size::SPACE_1 + 2.0)
            .align_y(Alignment::Center);
            let bar = progress_bar(0.0..=1.0, torrent.progress as f32)
                .girth(Length::Fixed(size::PROGRESS_HEIGHT))
                .length(Length::Fill)
                .style(theme::progress(group));
            let stacked = column![name_line, bar].spacing(2.0);
            if cut {
                tip(stacked, torrent.name.as_str(), tooltip::Position::FollowCursor)
            } else {
                stacked.into()
            }
        }
        // 狀態：圖示＋文字＋顏色，三者都有。
        Column::Status => {
            let full = column.display(torrent, app.settings.units);
            let text_width = inner - size::ICON_SMALL - size::SPACE_1 - 2.0;
            let (shown, cut) = ellipsize(&full, text_width, size::TEXT_TABLE, false);
            let alpha = app.fade(&torrent.id);
            let status = tokens.status(group);
            let line = row![
                iced::widget::Svg::new(Icon::from(group.icon()).handle())
                    .width(Length::Fixed(size::ICON_SMALL))
                    .height(Length::Fixed(size::ICON_SMALL))
                    .style(move |_, _| iced::widget::svg::Style { color: Some(with_alpha(status.icon, alpha)) }),
                label(shown.into_owned()).color(with_alpha(status.text, alpha)),
            ]
            .spacing(size::SPACE_1 + 2.0)
            .align_y(Alignment::Center);
            if cut {
                tip(line, full, tooltip::Position::FollowCursor)
            } else {
                line.into()
            }
        }
        _ => {
            let full = column.display(torrent, app.settings.units);
            let numeric = column.is_numeric();
            let (shown, cut) = ellipsize(&full, inner, size::TEXT_TABLE, numeric);
            let shown = shown.into_owned();
            let mut text = if numeric { number(shown) } else { label(shown) };
            // 速度固定用語意色：下載＝status.downloading、上傳＝status.seeding；0 用次要文字色淡化。
            text = match column {
                Column::DlSpeed if torrent.download_rate > 0 => text.color(tokens.download().text),
                Column::UpSpeed if torrent.upload_rate > 0 => text.color(tokens.upload().text),
                Column::DlSpeed | Column::UpSpeed => text.style(theme::text_secondary),
                _ => text,
            };
            let text = text.wrapping(Wrapping::None);
            if cut && column.cell_has_tooltip() {
                tip(text, full, tooltip::Position::FollowCursor)
            } else {
                text.into()
            }
        }
    };

    let cell = container(content)
        .width(Length::Fixed(state.width))
        .height(Length::Fill)
        .padding([0.0, size::CELL_PADDING])
        .align_y(Alignment::Center)
        .clip(true);
    match column.align() {
        Align::Left => cell.align_x(Alignment::Start).into(),
        Align::Right => cell.align_x(Alignment::End).into(),
    }
}

fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: color.a * alpha, ..color }
}

/// 沒有任何列時的說明：講清楚原因與下一步。
fn empty_state(app: &App) -> Element<'_, Message> {
    let (title, hint) = if app.torrents.is_empty() {
        ("還沒有任何 torrent", "按 Ctrl+O 新增 .torrent 檔，或按 Ctrl+Shift+O 貼上磁力連結")
    } else if !app.search.trim().is_empty() {
        ("沒有名稱符合的 torrent", "按 Esc 清除篩選文字，或改用其他關鍵字")
    } else {
        ("沒有符合篩選條件的 torrent", "在左邊的側欄選擇「全部」可以看到所有 torrent")
    };
    container(
        column![
            icon(Icon::Funnel, size::SPACE_6, IconTone::Secondary),
            super::widgets::heading(title),
            small(hint).style(theme::text_secondary),
        ]
        .spacing(size::SPACE_2)
        .align_x(Alignment::Center),
    )
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

// ───────────────────────────── 右鍵選單 ─────────────────────────────

fn menu_entry<'a>(glyph: Icon, title: &'a str, shortcut: &'a str, message: Option<Message>) -> Element<'a, Message> {
    let tone = if message.is_some() { IconTone::Secondary } else { IconTone::Disabled };
    button(
        row![
            icon(glyph, size::ICON_SMALL, tone),
            label(title).width(Length::Fill),
            small(shortcut).style(theme::text_secondary),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(size::MENU_ITEM_HEIGHT))
    .padding([0.0, size::SPACE_2])
    .style(theme::menu_item)
    .on_press_maybe(message)
    .into()
}

fn menu_separator<'a>() -> Element<'a, Message> {
    container(hline()).padding([size::SPACE_1, 0.0]).into()
}

/// 列的右鍵選單，項目對照 qBittorrent 的 `TransferListWidget::displayListMenu()`。
/// 後端不支援的操作直接停用。
fn context_menu<'a>(app: &'a App) -> Element<'a, Message> {
    let caps = app.capabilities;
    let any = !app.selection.is_empty();
    let on = |action: Action, enabled: bool| (any && enabled).then(|| Message::Do(action));
    let can_start = app.selection_any(|t| t.stopped);
    let can_stop = app.selection_any(|t| !t.stopped);
    let has_tags = app.selection_any(|t| !t.tags.is_empty());
    let has_category = app.selection_any(|t| !t.category.is_empty());
    let count = app.selection.len();

    let mut list: Col<'a, Message> = column![].padding(size::SPACE_1);
    if count > 1 {
        list = list
            .push(container(small(format!("已選取 {count} 個 torrent")).style(theme::text_secondary)).padding([size::SPACE_1, size::SPACE_2]))
            .push(menu_separator());
    }
    list = list
        .push(menu_entry(Icon::Play, "開始", "Ctrl+S", on(Action::Start, can_start)))
        .push(menu_entry(Icon::Pause, "停止", "Ctrl+P", on(Action::Stop, can_stop)))
        .push(menu_entry(Icon::Zap, "強制開始", "Ctrl+M", on(Action::ForceStart, caps.force_start)))
        .push(menu_separator())
        .push(menu_entry(Icon::Trash, "移除…", "Delete", on(Action::Remove, true)))
        .push(menu_separator())
        .push(menu_entry(Icon::Move, "搬移儲存位置…", "", on(Action::Move, caps.move_storage)))
        .push(menu_entry(Icon::Pencil, "重新命名…", "F2", on(Action::Rename, count == 1)))
        .push(menu_entry(Icon::Folder, "設定新分類…", "", on(Action::NewCategory, true)))
        .push(menu_entry(Icon::Close, "取消分類", "", on(Action::SetCategory(String::new()), has_category)))
        .push(menu_entry(Icon::Tag, "新增標籤…", "", on(Action::AddTag, true)))
        .push(menu_entry(Icon::Close, "移除所有標籤", "", on(Action::RemoveAllTags, has_tags)))
        .push(menu_separator())
        .push(menu_entry(Icon::ArrowDown, "限制下載速率…", "", on(Action::LimitDownload, caps.per_torrent_limits)))
        .push(menu_entry(Icon::ArrowUp, "限制上傳速率…", "", on(Action::LimitUpload, caps.per_torrent_limits)))
        .push(menu_separator())
        .push(menu_entry(Icon::Refresh, "強制重新檢查", "Ctrl+R", on(Action::Recheck, caps.recheck)))
        .push(menu_entry(Icon::Tracker, "強制重新宣告", "", on(Action::Reannounce, caps.reannounce)))
        .push(menu_separator())
        .push(menu_entry(Icon::Copy, "複製名稱", "", on(Action::CopyName, true)))
        .push(menu_entry(Icon::Copy, "複製資訊雜湊值 v1", "", on(Action::CopyHash, true)))
        .push(menu_entry(Icon::Copy, "複製儲存路徑", "", on(Action::CopySavePath, true)));

    container(list).width(Length::Fixed(size::MENU_WIDTH)).style(theme::elevated).into()
}
