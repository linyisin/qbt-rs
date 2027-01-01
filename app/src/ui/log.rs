// qbt-rs — 執行紀錄分頁
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面對照 qBittorrent src/gui/executionlogwidget.ui：上面是「一般」「封鎖的 IP」兩個分頁，
// 下面是紀錄列表（最新的在最上面）。qBittorrent 每一列是「時間 - 訊息」，訊息依類型上色；這裡分成
// 時間、類型、訊息三欄，類型用圖示＋文字＋顏色（不只靠顏色，CLAUDE.md §1）。

use iced::widget::{button, column, container, mouse_area, row, scrollable, space, tooltip, Column as Col, Row};
use iced::{Alignment, Element, Length};
use iced_aw::ContextMenu;

use crate::a11y::tree::Info;
use crate::app::{App, LogMessage, LogRow, LogTab, Message};
use crate::log::MsgType;
use crate::model::StatusGroup;
use crate::theme::{self, size, IconTone};

use super::focusable::{described, focusable, group, Kind};
use super::icons::{icon, Icon};
use super::menu_bar::MenuId;
use super::widgets::{ellipsize, hline, label, number, small, tip};

/// 時間欄與類型欄的寬度。
const TIME_WIDTH: f32 = 168.0;
const TYPE_WIDTH: f32 = 72.0;

fn msg(m: LogMessage) -> Message {
    Message::Log(m)
}

pub fn view(app: &App) -> Element<'_, Message> {
    column![tabs(app), hline(), list(app)].height(Length::Fill).width(Length::Fill).into()
}

/// 「一般」「封鎖的 IP」兩個分頁（樣式同詳細面板的分頁列）。
fn tabs(app: &App) -> Element<'_, Message> {
    let log = &app.log_page;
    let mut bar: Row<'_, Message> = row![];
    for (tab, glyph, caption) in [
        (LogTab::General, Icon::FileText, format!("一般（{}）", log.messages.len())),
        (LogTab::Blocked, Icon::Lock, format!("封鎖的 IP（{}）", log.peers.len())),
    ] {
        let selected = log.tab == tab;
        let tone = if selected { IconTone::Accent } else { IconTone::Secondary };
        let text = if selected { label(caption).font(theme::FONT_UI_MEDIUM) } else { label(caption) };
        let face = button(
            row![icon(glyph, size::ICON_SMALL, tone), text]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .height(Length::Fixed(size::TAB_BAR_HEIGHT - size::FOCUS_RING))
        .padding([0.0, size::SPACE_3])
        .style(theme::tab_button(selected))
        .on_press(msg(LogMessage::SelectTab(tab)));
        let indicator = container(space())
            .width(Length::Fill)
            .height(Length::Fixed(size::FOCUS_RING))
            .style(theme::tab_indicator(selected));
        let face = column![face, indicator].width(Length::Shrink);
        bar = bar.push(focusable(face, Kind::Button).selected(selected).tab().ring_inside());
    }
    group(bar)
        .width(Length::Fill)
        .height(Length::Fixed(size::TAB_BAR_HEIGHT))
        .padding([0.0, size::SPACE_1])
        .style(theme::tab_bar)
        .into()
}

/// 類型的圖示、色調、文字顏色（一般用一般文字色；資訊用次要文字色；警告琥珀；嚴重紅）。
fn kind_style(kind: MsgType) -> (Option<Icon>, IconTone, Option<StatusGroup>) {
    match kind {
        MsgType::Normal => (None, IconTone::Secondary, None),
        MsgType::Info => (Some(Icon::Info), IconTone::Secondary, None),
        MsgType::Warning => (Some(Icon::Warning), IconTone::Status(StatusGroup::Stalled), Some(StatusGroup::Stalled)),
        MsgType::Critical => (Some(Icon::CircleX), IconTone::Status(StatusGroup::Error), Some(StatusGroup::Error)),
    }
}

fn list(app: &App) -> Element<'_, Message> {
    let log = &app.log_page;
    let rows = log.rows();
    let general = log.tab == LogTab::General;
    let header = {
        let cell = |caption: &'static str, width: Length| {
            container(small(caption).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary))
                .width(width)
                .height(Length::Fixed(size::HEADER_HEIGHT))
                .padding([0.0, size::CELL_PADDING])
                .align_y(Alignment::Center)
        };
        let mut h: Row<'_, Message> = row![cell("時間", Length::Fixed(TIME_WIDTH))];
        if general {
            h = h.push(cell("類型", Length::Fixed(TYPE_WIDTH)));
        }
        h.push(cell("訊息", Length::Fill))
    };

    if rows.is_empty() {
        let empty = if general {
            if log.messages.is_empty() {
                "目前沒有紀錄"
            } else {
                "沒有符合篩選的紀錄（在「檢視 → 執行紀錄」選擇要顯示的訊息類型）"
            }
        } else {
            "目前沒有被擋下或封鎖的 IP"
        };
        let body = container(small(empty).style(theme::text_secondary)).padding(size::SPACE_3);
        let body = ContextMenu::new(container(body).width(Length::Fill).height(Length::Fill), move || {
            super::menu_bar::context_panel_for(app, MenuId::Log)
        })
        .style(theme::context_menu);
        return column![header, hline(), body].into();
    }

    // 只畫看得見的列（最多 20000 筆）。
    let viewport = if log.viewport_height > 0.0 { log.viewport_height } else { app.window_size.height };
    let first = (log.scroll_y / size::ROW_HEIGHT).floor().max(0.0) as usize;
    let count = (viewport / size::ROW_HEIGHT).ceil() as usize + 2;
    let range = first.min(rows.len())..(first + count).min(rows.len());
    let message_width = (app.window_size.width
        - TIME_WIDTH
        - if general { TYPE_WIDTH } else { 0.0 }
        - size::SCROLLBAR
        - size::CELL_PADDING * 6.0)
        .max(80.0);

    let mut body: Col<'_, Message> = column![space().height(Length::Fixed(range.start as f32 * size::ROW_HEIGHT))];
    for r in &rows[range.clone()] {
        body = body.push(log_row(app, r, general, message_width));
    }
    body = body.push(space().height(Length::Fixed((rows.len() - range.end) as f32 * size::ROW_HEIGHT)));

    let bar = scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0);
    let body = scrollable(body)
        .direction(scrollable::Direction::Vertical(bar))
        .on_scroll(|v| msg(LogMessage::Scrolled(v)))
        .style(theme::scrollbar)
        .width(Length::Fill)
        .height(Length::Fill);
    let body =
        ContextMenu::new(body, move || super::menu_bar::context_panel_for(app, MenuId::Log)).style(theme::context_menu);
    column![header, hline(), body].into()
}

fn log_row<'a>(app: &'a App, r: &LogRow, general: bool, message_width: f32) -> Element<'a, Message> {
    let log = &app.log_page;
    let selected = log.selection.contains(&r.id);
    let cursor = log.cursor == Some(r.id);
    let cell = |content: Element<'a, Message>, width: Length| {
        container(content)
            .width(width)
            .height(Length::Fixed(size::ROW_HEIGHT))
            .padding([0.0, size::CELL_PADDING])
            .align_y(Alignment::Center)
            .clip(true)
    };
    let mut cells: Row<'a, Message> = row![cell(
        number(crate::app::log_time(r.timestamp)).style(theme::text_secondary).into(),
        Length::Fixed(TIME_WIDTH)
    )];
    let mut text_status = None;
    if general {
        let kind = r.kind.unwrap_or(MsgType::Normal);
        let (glyph, tone, status) = kind_style(kind);
        text_status = status;
        let tag = label(kind.tag());
        let tag = match status {
            Some(group) => tag.style(theme::status_text(group)),
            None => tag.style(theme::text_secondary),
        };
        let content: Element<'a, Message> = match glyph {
            Some(g) => {
                row![icon(g, size::ICON_SMALL, tone), tag].spacing(size::SPACE_1).align_y(Alignment::Center).into()
            }
            None => row![space().width(Length::Fixed(size::ICON_SMALL)), tag]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center)
                .into(),
        };
        cells = cells.push(cell(content, Length::Fixed(TYPE_WIDTH)));
    } else if r.blocked {
        text_status = Some(StatusGroup::Error);
    }
    let (shown, cut) = ellipsize(&r.text, message_width, size::TEXT_TABLE, false);
    let text = label(shown.into_owned());
    let text = match text_status {
        Some(group) => text.style(theme::status_text(group)),
        None => text,
    };
    let text: Element<'a, Message> =
        if cut { tip(text, r.text.clone(), tooltip::Position::FollowCursor) } else { text.into() };
    cells = cells.push(cell(text, Length::Fill));

    let id = r.id;
    let row = mouse_area(
        button(cells)
            .width(Length::Fill)
            .height(Length::Fixed(size::ROW_HEIGHT))
            .padding(0)
            .style(theme::table_row(selected, cursor))
            .on_press(msg(LogMessage::Pressed(id))),
    )
    .on_right_press(msg(LogMessage::RightPressed(id)));
    described(row, Info::row(selected, cursor)).into()
}
