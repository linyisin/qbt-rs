// qbt-rs — torrent 列表
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 為什麼不用 iced_table／iced_table2：
//   已讀過 iced_table 0.14.0 與 iced_table2 0.14.2 的原始碼（src/lib.rs），兩者的 body 都是
//   `column(rows.iter()…)`，每一幀會為「所有」列建立元件，沒有只畫可見列的機制；
//   on_scroll 也只回報水平位移。CLAUDE.md 要求大量 torrent 時只畫看得見的列，
//   所以這裡自己組：表頭與內容各一個 scrollable，水平位移同步（做法參考 iced_table），
//   內容只建立可見範圍內的列（torrent_rows.rs）。
//
// 欄位、對齊、預設顯示、排序規則都來自 `model::Column`（翻譯自 qBittorrent）。

use iced::widget::text::Wrapping;
use iced::widget::{
    button, checkbox, column, container, mouse_area, progress_bar, row, scrollable, space, tooltip, Column as Col, Row,
};
use iced::{mouse, Alignment, Color, Element, Length, Padding};
use iced_aw::ContextMenu;

use crate::app::{App, ColumnState, Message, TABLE_BODY_ID, TABLE_HEADER_ID};
use crate::model::{Align, Column, StatusGroup, TorrentSnapshot};
use crate::theme::{self, size, IconTone, Surface};

use super::focusable::{focusable, group, quiet, Kind};
use super::icons::{icon, Icon};
use super::torrent_rows::{Look, Shared, TorrentRows};
use super::widgets::{ellipsize, hline, label, number, small, tip, vline};

pub fn view(app: &App) -> Element<'_, Message> {
    let columns: Vec<ColumnState> = app.visible_columns().copied().collect();

    let header = header(app, &columns);

    if app.order.is_empty() {
        return column![header, hline(), empty_state(app)].into();
    }

    let range = app.visible_rows();
    let look = |torrent: &TorrentSnapshot| Look {
        selected: app.selection.contains(&torrent.id),
        is_cursor: app.cursor.as_ref() == Some(&torrent.id) && app.area_focused(crate::app::FocusArea::Table),
        alpha: app.fade(&torrent.id),
    };
    let rows = TorrentRows {
        shared: Shared { columns, units: app.settings.units, dark: app.is_dark() },
        total: app.order.len(),
        first: range.start,
        rows: app.order[range].iter().filter_map(|id| app.torrent(id)).map(|t| (t, look(t))).collect(),
        build: table_row,
    };

    let bar = || scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0);
    let body = scrollable(rows)
        .id(TABLE_BODY_ID)
        .direction(scrollable::Direction::Both { vertical: bar(), horizontal: bar() })
        .on_scroll(Message::TableScrolled)
        .style(theme::scrollbar)
        .width(Length::Fill)
        .height(Length::Fill);

    // 右鍵選單的內容和鍵盤開啟的版本是同一份資料（`menu_bar::entries(app, MenuId::Torrent)`）。
    let body = ContextMenu::new(body, move || super::menu_bar::context_panel(app)).style(theme::context_menu);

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

    let strip = scrollable(group(cells))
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
    let text_width =
        state.width - handle - size::CELL_PADDING * 2.0 - if sorted { size::ICON_SMALL + 4.0 } else { 0.0 };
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
    let grip =
        mouse_area(
            container(vline()).width(Length::Fixed(handle)).height(Length::Fixed(size::HEADER_HEIGHT)).padding(
                Padding { top: size::SPACE_1, right: 0.0, bottom: size::SPACE_1, left: handle - size::DIVIDER },
            ),
        )
        .interaction(mouse::Interaction::ResizingHorizontally)
        .on_press(Message::ColumnResizeStart(column));

    row![focusable(sort_button, Kind::Button).name(column.title()).selected(sorted).ring_inside(), grip].into()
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
    let menu = container(
        scrollable(list)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
            ))
            .style(theme::scrollbar),
    )
    .width(Length::Fixed(size::MENU_WIDTH))
    .max_height(420.0)
    .style(theme::elevated);
    quiet(menu).into()
}

// ───────────────────────────── 內容 ─────────────────────────────

/// 只能用參數裡的資料：參數沒變時會沿用上次的結果（見 torrent_rows.rs）。
fn table_row(shared: &Shared, torrent: &TorrentSnapshot, look: Look) -> Element<'static, Message> {
    let table_width: f32 = shared.columns.iter().map(|c| c.width).sum();
    let mut cells: Row<'static, Message> = row![].height(Length::Fill);
    for state in &shared.columns {
        cells = cells.push(cell(shared, torrent, look.alpha, *state));
    }

    let id = torrent.id.clone();
    mouse_area(
        button(cells)
            .width(Length::Fixed(table_width))
            .height(Length::Fixed(size::ROW_HEIGHT))
            .padding(0)
            .style(theme::table_row(look.selected, look.is_cursor))
            .on_press(Message::RowPressed(id.clone())),
    )
    .on_right_press(Message::RowRightPressed(id.clone()))
    .on_double_click(Message::RowDoubleClicked(id))
    .into()
}

fn cell(shared: &Shared, torrent: &TorrentSnapshot, alpha: f32, state: ColumnState) -> Element<'static, Message> {
    let column = state.column;
    let tokens = theme::Tokens::for_dark(shared.dark);
    let group = StatusGroup::of(torrent.state);
    let inner = state.width - size::CELL_PADDING * 2.0;

    let content: Element<'static, Message> = match column {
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
                tip(stacked, torrent.name.clone(), tooltip::Position::FollowCursor)
            } else {
                stacked.into()
            }
        }
        // 狀態：圖示＋文字＋顏色，三者都有。
        Column::Status => {
            let full = column.display(torrent, shared.units);
            let text_width = inner - size::ICON_SMALL - size::SPACE_1 - 2.0;
            let (shown, cut) = ellipsize(&full, text_width, size::TEXT_TABLE, false);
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
            let full = column.display(torrent, shared.units);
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
            small(crate::platform::shortcuts(hint)).style(theme::text_secondary),
        ]
        .spacing(size::SPACE_2)
        .align_x(Alignment::Center),
    )
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}
