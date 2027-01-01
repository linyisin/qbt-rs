// qbt-rs — 詳細面板：一般／Tracker／使用者／HTTP 來源／內容／速度
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（ref commit d9aae7f7，2026-11-17）：
//   src/gui/properties/propertieswidget.ui   「一般」分頁的欄位與順序（傳輸、資訊兩個區塊）
//   src/gui/trackerlist/trackerlistmodel.h   Tracker 欄位（TrackerListColumn）
//   src/gui/properties/peerlistwidget.h      使用者欄位（PeerListColumns）
//   src/gui/properties/proptabbar.cpp        分頁順序與快捷鍵（HTTP 來源＝Alt+B）
//   src/gui/torrentcontentmodelitem.h        內容欄位（TreeItemColumns）
//
// 和 qBittorrent 不同、刻意省略的地方：
//   - Tracker 分頁沒有 DHT／PEX／LSD 三列固定列（StickyRow）：後端還沒有這些資料。
//   - 使用者分頁沒有國旗欄（需要 GeoIP 資料庫）、「下載中的分塊」與「貢獻」欄（librqbit 沒有）。
//   - 內容分頁先用平面清單（依路徑排序），資料夾樹之後再做。
//   - HTTP 來源分頁：qBittorrent 只列網址；這裡多了狀態、已下載與訊息三欄（引擎有這些資料），
//     還沒有「新增／移除來源」（fork 只讀 .torrent 的 url-list）。

use iced::widget::canvas::{self, Canvas, Frame, Geometry};
use iced::widget::{
    button, column, container, pick_list, progress_bar, row, scrollable, space, text_input, tooltip, Column as Col, Row,
};
use iced::{mouse, Alignment, Element, Length, Rectangle, Renderer, Size, Theme};

use crate::a11y::tree::Info;
use crate::app::{App, DetailTab, Message, WebSeedMessage, WEB_SEED_INPUT_ID};
use crate::format::{self, UnitSystem};
use crate::model::{DownloadPriority, FileColumn, FileSort, StatusGroup, TorrentSnapshot, TrackerState, WebSeedState};
use crate::theme::{self, size, IconTone, Surface, Tokens};

use super::focusable::{described, focusable, group, Kind};
use super::icons::{icon, Icon};
use super::speed_graph;
use super::widgets::{
    ellipsize, file_header_cell, hline, icon_button, label, number, primary_button, secondary_button, small, tip,
};

/// 「一般」分頁裡欄位名稱的寬度。
const FIELD_LABEL_WIDTH: f32 = 112.0;

pub fn view(app: &App) -> Element<'_, Message> {
    let body: Element<'_, Message> = match (app.active_tab, app.current()) {
        // 速度圖是整個 session 的速率（同 qBittorrent 的 SpeedWidget），不需要選取。
        (DetailTab::Speed, _) => speed_graph::view(app),
        (_, None) => empty("選取一個 torrent 就能在這裡看到它的詳細資料"),
        (DetailTab::General, Some(t)) => general(app, t),
        (DetailTab::Trackers, Some(t)) => trackers(app, t),
        (DetailTab::Peers, Some(_)) => peers(app),
        (DetailTab::HttpSources, Some(_)) => http_sources(app),
        (DetailTab::Content, Some(_)) => content(app),
    };
    column![tab_bar(app), hline(), container(body).width(Length::Fill).height(Length::Fill)].into()
}

// ───────────────────────────── 分頁列 ─────────────────────────────

fn tab_meta(tab: DetailTab) -> (Icon, &'static str) {
    match tab {
        DetailTab::General => (Icon::Info, "Alt+G"),
        DetailTab::Trackers => (Icon::Tracker, "Alt+C"),
        DetailTab::Peers => (Icon::Users, "Alt+R"),
        DetailTab::HttpSources => (Icon::Link, "Alt+B"),
        DetailTab::Content => (Icon::FileText, "Alt+Z"),
        DetailTab::Speed => (Icon::ChartLine, "Alt+D"),
    }
}

fn tab_bar(app: &App) -> Element<'_, Message> {
    let mut tabs: Row<'_, Message> = row![].spacing(0.0);
    for tab in DetailTab::ALL {
        let selected = app.active_tab == tab;
        let (glyph, shortcut) = tab_meta(tab);
        let tone = if selected { IconTone::Accent } else { IconTone::Secondary };
        let caption = if selected { label(tab.label()).font(theme::FONT_UI_MEDIUM) } else { label(tab.label()) };
        let face = button(
            row![icon(glyph, size::ICON_SMALL, tone), caption]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .height(Length::Fixed(size::TAB_BAR_HEIGHT - size::FOCUS_RING))
        .padding([0.0, size::SPACE_3])
        .style(theme::tab_button(selected))
        .on_press(Message::TabSelected(tab));
        // 選取中的分頁：下方 2px accent 指示線＋Medium 字重＋accent 圖示，不只靠顏色。
        let indicator = container(space())
            .width(Length::Fill)
            .height(Length::Fixed(size::FOCUS_RING))
            .style(theme::tab_indicator(selected));
        let hint = format!("{}（{shortcut}）", tab.label());
        let face = tip(column![face, indicator].width(Length::Shrink), hint, tooltip::Position::Top);
        tabs = tabs.push(
            focusable(face, Kind::Button)
                .selected(selected)
                .tab()
                .current(selected && app.area_focused(crate::app::FocusArea::Details))
                .ring_inside(),
        );
    }
    group(tabs)
        .width(Length::Fill)
        .height(Length::Fixed(size::TAB_BAR_HEIGHT))
        .padding([0.0, size::SPACE_1])
        .style(theme::tab_bar)
        .into()
}

/// 沒有資料時的說明文字。
fn empty(message: &str) -> Element<'_, Message> {
    container(
        row![icon(Icon::Info, size::ICON, IconTone::Secondary), small(message).style(theme::text_secondary)]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
    )
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

fn vscroll<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(bar()))
        .style(theme::scrollbar)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn bar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0)
}

// ───────────────────────────── 一般 ─────────────────────────────

/// 一個「名稱：值」欄位。數字用等寬字型。
fn field<'a>(name: &'a str, value: String, numeric: bool) -> Element<'a, Message> {
    let value: Element<'a, Message> = if numeric {
        number(value).into()
    } else {
        label(value).wrapping(iced::widget::text::Wrapping::WordOrGlyph).into()
    };
    row![
        container(small(name).style(theme::text_secondary)).width(Length::Fixed(FIELD_LABEL_WIDTH)),
        container(value).width(Length::Fill),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Start)
    .into()
}

/// 三欄排列的欄位（同 propertieswidget.ui 的格線）。
fn grid<'a>(cells: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let mut rows: Col<'a, Message> = column![].spacing(size::SPACE_1 + 2.0);
    let mut cells = cells.into_iter().peekable();
    while cells.peek().is_some() {
        let mut line: Row<'a, Message> = row![].spacing(size::SPACE_6);
        for _ in 0..3 {
            match cells.next() {
                Some(cell) => line = line.push(container(cell).width(Length::FillPortion(1))),
                None => line = line.push(space().width(Length::FillPortion(1))),
            }
        }
        rows = rows.push(line);
    }
    rows.into()
}

fn section<'a>(title: &'a str, body: Element<'a, Message>) -> Element<'a, Message> {
    column![small(title).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary), hline(), body]
        .spacing(size::SPACE_2)
        .into()
}

/// 「值（括號裡的補充）」：例如「12.4 MiB/s（平均 3.1 MiB/s）」。
fn with_note(value: String, note: String) -> String {
    format!("{value}（{note}）")
}

fn general<'a>(app: &'a App, t: &'a TorrentSnapshot) -> Element<'a, Message> {
    let u = app.settings.units;
    let details = app.detail.details.as_ref();
    let group = StatusGroup::of(t.state);

    // 進度：分塊圖＋百分比。沒有分塊資料（例如還沒有 metadata）時用一般進度條。
    let pieces: Element<'a, Message> = match details.filter(|d| !d.pieces.is_empty()) {
        Some(d) => Canvas::new(PiecesBar { pieces: &d.pieces, group })
            .width(Length::Fill)
            .height(Length::Fixed(size::SPACE_3))
            .into(),
        None => progress_bar(0.0..=1.0, t.progress as f32)
            .girth(Length::Fixed(size::SPACE_3))
            .length(Length::Fill)
            .style(theme::progress(group))
            .into(),
    };
    let progress_line = row![
        container(small("進度").style(theme::text_secondary)).width(Length::Fixed(FIELD_LABEL_WIDTH)),
        pieces,
        container(number(format::format_progress(t.progress))).width(Length::Fixed(64.0)).align_x(Alignment::End),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);
    let availability_line =
        field("可得性", t.availability.map(|a| format!("{a:.3}")).unwrap_or_else(|| format::NO_DATA.to_string()), true);

    // 平均速率＝總量 ÷ 啟用時間（同 propertieswidget.cpp）。
    let average = |total: u64| {
        let secs = t.active_time_secs.max(1);
        format::format_speed(Some(total / secs), u)
    };
    let mut active = format::format_duration(t.active_time_secs);
    if t.seeding_time_secs > 0 {
        active = with_note(active, format!("做種 {}", format::format_duration(t.seeding_time_secs)));
    }
    let connections = match details {
        Some(d) => match d.connections_limit {
            Some(limit) => with_note(d.connections.to_string(), format!("上限 {limit}")),
            None => d.connections.to_string(),
        },
        None => format::NO_DATA.to_string(),
    };
    let peers_line =
        |connected: u32, total: Option<u32>| format::format_connected_total(connected as u64, total.map(u64::from));

    let transfer = grid(vec![
        field("啟用時間", active, true),
        field("剩餘時間", format::format_eta(Some(t.eta_secs)), true),
        field("連線數", connections, true),
        field(
            "已下載",
            with_note(
                format::format_size(Some(t.total_downloaded), u),
                format!("本次 {}", format::format_size(Some(t.session_downloaded), u)),
            ),
            true,
        ),
        field(
            "已上傳",
            with_note(
                format::format_size(Some(t.total_uploaded), u),
                format!("本次 {}", format::format_size(Some(t.session_uploaded), u)),
            ),
            true,
        ),
        field("種子", peers_line(t.seeds_connected, t.seeds_total), true),
        field(
            "下載速率",
            with_note(format::format_speed(Some(t.download_rate), u), format!("平均 {}", average(t.total_downloaded))),
            true,
        ),
        field(
            "上傳速率",
            with_note(format::format_speed(Some(t.upload_rate), u), format!("平均 {}", average(t.total_uploaded))),
            true,
        ),
        field("下載者", peers_line(t.leechers_connected, t.leechers_total), true),
        field("下載限制", format::format_speed_limit(t.download_limit, u), true),
        field("上傳限制", format::format_speed_limit(t.upload_limit, u), true),
        field("浪費", format::format_size(details.map(|d| d.wasted), u), true),
        field("分享率", format::format_ratio(Some(t.ratio)), true),
        field(
            "下次宣告",
            format::format_duration(details.map(|d| d.reannounce_in_secs).unwrap_or(t.next_announce_secs)),
            true,
        ),
        field("最後完整出現", format::format_timestamp(t.last_seen_complete), true),
        field("人氣", format!("{:.2}", t.popularity), true),
    ]);

    let pieces_text = match details {
        Some(d) if d.piece_count > 0 => {
            format!("{} × {}（已有 {}）", d.piece_count, format::format_size(Some(d.piece_length), u), d.pieces_have)
        }
        _ => format::NO_DATA.to_string(),
    };
    let text_or_none = |s: &str| if s.is_empty() { format::NO_DATA.to_string() } else { s.to_string() };

    let information = column![
        grid(vec![
            field("總大小", format::format_size(t.has_metadata.then_some(t.total_size), u), true),
            field("分塊", pieces_text, true),
            field(
                "建立者",
                details.map(|d| text_or_none(&d.created_by)).unwrap_or_else(|| format::NO_DATA.to_string()),
                false
            ),
            field("新增於", format::format_timestamp(t.added_on), true),
            field("完成於", format::format_timestamp(t.completed_on), true),
            field("建立於", format::format_timestamp(t.created_on), true),
            field(
                "私有",
                if !t.has_metadata {
                    format::NO_DATA.to_string()
                } else if t.is_private {
                    "是".into()
                } else {
                    "否".into()
                },
                false
            ),
        ]),
        field("資訊雜湊值 v1", t.info_hash_v1.clone().unwrap_or_else(|| format::NO_DATA.to_string()), true),
        field("資訊雜湊值 v2", t.info_hash_v2.clone().unwrap_or_else(|| format::NO_DATA.to_string()), true),
        field("儲存路徑", text_or_none(&t.save_path), false),
        field("註解", details.map(|d| text_or_none(&d.comment)).unwrap_or_else(|| format::NO_DATA.to_string()), false),
    ]
    .spacing(size::SPACE_1 + 2.0);

    let mut page: Col<'a, Message> = column![progress_line, availability_line].spacing(size::SPACE_2);
    if !t.error_message.is_empty() {
        page = page.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                label(t.error_message.as_str()).style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    page = page.push(section("傳輸", transfer)).push(section("資訊", information.into()));
    vscroll(container(page.spacing(size::SPACE_4)).padding(size::SPACE_3))
}

/// 分塊圖：每個像素欄依那一段分塊的完成比例畫出深淺（同 qBittorrent 的 PieceAvailabilityBar 概念）。
struct PiecesBar<'a> {
    pieces: &'a [bool],
    group: StatusGroup,
}

impl canvas::Program<Message> for PiecesBar<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let t = Tokens::of(theme);
        let mut frame = Frame::new(renderer, bounds.size());
        frame.fill_rectangle(iced::Point::ORIGIN, bounds.size(), t.bg_track);
        let fill = t.status(self.group).icon;
        for (x, width, ratio) in piece_runs(self.pieces, bounds.width.floor().max(1.0) as usize) {
            if ratio > 0.0 {
                let color = iced::Color { a: fill.a * ratio, ..fill };
                frame.fill_rectangle(iced::Point::new(x as f32, 0.0), Size::new(width as f32, bounds.height), color);
            }
        }
        vec![frame.into_geometry()]
    }
}

/// 把分塊壓縮成 `columns` 個像素欄，相鄰且比例相同的欄合併成一段：(起點, 寬度, 完成比例)。
pub fn piece_runs(pieces: &[bool], columns: usize) -> Vec<(usize, usize, f32)> {
    let n = pieces.len();
    if n == 0 || columns == 0 {
        return Vec::new();
    }
    let mut runs: Vec<(usize, usize, f32)> = Vec::new();
    for x in 0..columns {
        let start = x * n / columns;
        let end = ((x + 1) * n / columns).max(start + 1).min(n);
        let have = pieces[start..end].iter().filter(|p| **p).count();
        // 量化成 1/16，相鄰欄才容易合併，畫的矩形數量才不會隨寬度暴增。
        let ratio = ((have as f32 / (end - start) as f32) * 16.0).round() / 16.0;
        match runs.last_mut() {
            Some(last) if last.2 == ratio && last.0 + last.1 == x => last.1 += 1,
            _ => runs.push((x, 1, ratio)),
        }
    }
    runs
}

// ───────────────────────────── 表格（Tracker／使用者／內容共用） ─────────────────────────────

#[derive(Clone, Copy)]
struct Col_ {
    title: &'static str,
    width: f32,
    right: bool,
}

const fn col(title: &'static str, width: f32, right: bool) -> Col_ {
    Col_ { title, width, right }
}

fn header_row<'a>(columns: &[Col_]) -> Element<'a, Message> {
    let mut cells: Row<'a, Message> = row![];
    for c in columns {
        let title = small(c.title).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary);
        let cell = container(title)
            .width(Length::Fixed(c.width))
            .height(Length::Fixed(size::HEADER_HEIGHT))
            .padding([0.0, size::CELL_PADDING])
            .align_y(Alignment::Center);
        cells = cells.push(if c.right { cell.align_x(Alignment::End) } else { cell });
    }
    container(cells).style(theme::surface(Surface::Header)).into()
}

/// 一格文字：超出欄寬用省略號截斷，並用 tooltip 顯示全文。
fn text_cell<'a>(c: Col_, value: String, numeric: bool) -> Element<'a, Message> {
    let inner = c.width - size::CELL_PADDING * 2.0;
    let (shown, cut) = ellipsize(&value, inner, size::TEXT_TABLE, numeric);
    let shown = shown.into_owned();
    let text: Element<'a, Message> = if numeric { number(shown).into() } else { label(shown).into() };
    let content = if cut { tip(text, value, tooltip::Position::FollowCursor) } else { text };
    cell(c, content)
}

fn cell<'a>(c: Col_, content: Element<'a, Message>) -> Element<'a, Message> {
    let cell = container(content)
        .width(Length::Fixed(c.width))
        .height(Length::Fixed(size::ROW_HEIGHT))
        .padding([0.0, size::CELL_PADDING])
        .align_y(Alignment::Center)
        .clip(true);
    if c.right {
        cell.align_x(Alignment::End).into()
    } else {
        cell.into()
    }
}

/// 表頭固定、內容可上下捲動、整體可左右捲動的表格。
fn table<'a>(columns: &[Col_], rows: Vec<Element<'a, Message>>, empty_message: &'a str) -> Element<'a, Message> {
    table_with_header(header_row(columns), columns, rows, empty_message)
}

fn table_with_header<'a>(
    header: Element<'a, Message>,
    columns: &[Col_],
    rows: Vec<Element<'a, Message>>,
    empty_message: &'a str,
) -> Element<'a, Message> {
    let width: f32 = columns.iter().map(|c| c.width).sum();
    let body: Element<'a, Message> = if rows.is_empty() {
        container(small(empty_message).style(theme::text_secondary))
            .padding(size::SPACE_3)
            .width(Length::Fixed(width))
            .into()
    } else {
        scrollable(Col::with_children(rows).width(Length::Fixed(width)))
            .direction(scrollable::Direction::Vertical(bar()))
            .style(theme::scrollbar)
            .height(Length::Fill)
            .into()
    };
    scrollable(column![header, hline(), body].width(Length::Fixed(width + size::SCROLLBAR + 4.0)))
        .direction(scrollable::Direction::Horizontal(bar()))
        .style(theme::scrollbar)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn table_row<'a>(cells: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    container(Row::with_children(cells)).style(theme::surface(Surface::Panel)).into()
}

fn count(value: Option<u32>) -> String {
    format::format_count(value.map(u64::from))
}

// ───────────────────────────── Tracker ─────────────────────────────

const TRACKER_COLUMNS: [Col_; 10] = [
    col("網址", 300.0, false),
    col("層級", 56.0, true),
    col("狀態", 128.0, false),
    col("使用者", 72.0, true),
    col("種子", 64.0, true),
    col("下載者", 72.0, true),
    col("已下載次數", 88.0, true),
    col("訊息", 240.0, false),
    col("下次宣告", 88.0, true),
    col("最短宣告間隔", 104.0, true),
];

/// 沒有聯絡不是出了問題，要說明原因。
const SPARE_TRACKER: &str = "備用：目前的 tracker 失敗時才使用";

/// Tracker 狀態的圖示＋色調＋文字（不只靠顏色）。
fn tracker_status(state: TrackerState, updating: bool) -> (Icon, IconTone, &'static str) {
    if updating {
        return (Icon::Refresh, IconTone::Status(StatusGroup::Checking), "更新中…");
    }
    match state {
        TrackerState::NotContacted => (Icon::Clock, IconTone::Status(StatusGroup::Queued), state.label()),
        TrackerState::Working => (Icon::CircleCheck, IconTone::Status(StatusGroup::Seeding), state.label()),
        TrackerState::NotWorking | TrackerState::TrackerError | TrackerState::Unreachable => {
            (Icon::Warning, IconTone::Status(StatusGroup::Error), state.label())
        }
    }
}

fn trackers<'a>(app: &'a App, t: &'a TorrentSnapshot) -> Element<'a, Message> {
    let c = TRACKER_COLUMNS;
    let focused = app.area_focused(crate::app::FocusArea::Details);
    let rows = t
        .trackers
        .iter()
        .map(|tr| {
            let (glyph, tone, status) = tracker_status(tr.state, tr.updating);
            let status_text = match tone {
                IconTone::Status(group) => label(status).style(theme::status_text(group)),
                _ => label(status),
            };
            let status_cell = row![icon(glyph, size::ICON_SMALL, tone), status_text]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center);
            let secs = |s: Option<u64>| s.map(format::format_duration).unwrap_or_else(|| format::NO_DATA.to_string());
            // 可以選取（多選同 qBittorrent）；右鍵先選取，再由外層的 ContextMenu 開選單。
            let key = tr.url.clone();
            let selected = app.tracker_list.selected.contains(&key);
            let cursor = focused && app.tracker_list.anchor.as_ref() == Some(&key);
            let cells = vec![
                text_cell(c[0], tr.url.clone(), false),
                text_cell(c[1], tr.tier.to_string(), true),
                cell(c[2], status_cell.into()),
                text_cell(c[3], count(tr.num_peers), true),
                text_cell(c[4], count(tr.num_seeds), true),
                text_cell(c[5], count(tr.num_leeches), true),
                text_cell(c[6], count(tr.num_downloaded), true),
                text_cell(
                    c[7],
                    if t.is_spare_tracker(tr) { SPARE_TRACKER.to_string() } else { tr.message.clone() },
                    false,
                ),
                text_cell(c[8], secs(tr.next_announce_secs), true),
                text_cell(c[9], secs(tr.min_announce_secs), true),
            ];
            let row = iced::widget::mouse_area(
                button(Row::with_children(cells))
                    .padding(0)
                    .style(theme::table_row(selected, cursor))
                    .on_press(Message::TrackerPressed(key.clone())),
            )
            .on_right_press(Message::TrackerRightPressed(key));
            described(row, Info::row(selected, cursor)).into()
        })
        .collect();
    let body = table(&c, rows, "這個 torrent 沒有 tracker（只靠 DHT／PEX 尋找使用者）。按右鍵可以新增。");
    iced_aw::ContextMenu::new(body, move || {
        super::menu_bar::context_panel_for(app, crate::ui::menu_bar::MenuId::Trackers)
    })
    .style(theme::context_menu)
    .into()
}

// ───────────────────────────── HTTP 來源 ─────────────────────────────

// 操作按鈕（複製、編輯、移除）放在網址旁邊：訊息欄很寬，放最右邊常常被擠到看不見。
const WEB_SEED_COLUMNS: [Col_; 5] = [
    col("網址", 360.0, false),
    col("操作", 3.0 * (size::TOOLBAR_BUTTON + size::SPACE_1) + 2.0 * size::CELL_PADDING, false),
    col("狀態", 112.0, false),
    col("已下載", 104.0, true),
    col("訊息", 420.0, false),
];

/// HTTP 來源狀態的圖示＋色調＋文字（不只靠顏色）。
fn web_seed_status(state: WebSeedState) -> (Icon, IconTone) {
    match state {
        WebSeedState::Downloading => (Icon::ArrowDown, IconTone::Status(StatusGroup::Downloading)),
        WebSeedState::Idle => (Icon::Clock, IconTone::Status(StatusGroup::Queued)),
        WebSeedState::Error => (Icon::Warning, IconTone::Status(StatusGroup::Error)),
    }
}

fn http_sources(app: &App) -> Element<'_, Message> {
    let c = WEB_SEED_COLUMNS;
    let u = app.settings.units;
    let rows = app
        .detail
        .web_seeds
        .iter()
        .map(|s| {
            let (glyph, tone) = web_seed_status(s.state);
            let status_text = match tone {
                IconTone::Status(group) => label(s.state.label()).style(theme::status_text(group)),
                _ => label(s.state.label()),
            };
            let status_cell = row![icon(glyph, size::ICON_SMALL, tone), status_text]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center);
            let wsm = |m: WebSeedMessage| Some(Message::WebSeed(m));
            let actions = row![
                icon_button(Icon::Copy, "複製網址", wsm(WebSeedMessage::Copy(s.url.clone()))),
                icon_button(Icon::Pencil, "編輯網址", wsm(WebSeedMessage::Edit(s.url.clone()))),
                icon_button(Icon::Trash, "移除這個 HTTP 來源", wsm(WebSeedMessage::Remove(s.url.clone()))),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center);
            table_row(vec![
                text_cell(c[0], s.url.clone(), false),
                cell(c[1], actions.into()),
                cell(c[2], status_cell.into()),
                text_cell(c[3], format::format_size(Some(s.downloaded), u), true),
                text_cell(c[4], s.message.clone(), false),
            ])
        })
        .collect();
    column![web_seed_editor(app), table(&c, rows, "這個 torrent 沒有 HTTP 來源（web seed）")].into()
}

/// 表格上方的輸入列：新增 HTTP 來源，或編輯選中的那一個（qBittorrent 用對話框，這裡直接打在分頁裡）。
fn web_seed_editor(app: &App) -> Element<'_, Message> {
    let form = &app.web_seed_form;
    let editing = form.editing.is_some();
    let can_submit = !form.input.trim().is_empty();
    let submit = Message::WebSeed(WebSeedMessage::Submit);
    let mut line = row![
        small(if editing { "編輯網址" } else { "新增 HTTP 來源" }).style(theme::text_secondary),
        text_input("https://example.org/pub/", &form.input)
            .id(WEB_SEED_INPUT_ID)
            .on_input(|v| Message::WebSeed(WebSeedMessage::Input(v)))
            .on_submit(submit.clone())
            .font(theme::FONT_UI)
            .size(size::TEXT_TABLE)
            .padding([size::SPACE_1, size::SPACE_2])
            .width(Length::Fixed(size::WEB_SEED_INPUT_WIDTH))
            .style(theme::text_field),
        primary_button(if editing { "儲存" } else { "新增" }, can_submit.then_some(submit)),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);
    if editing {
        line = line.push(secondary_button("取消", Some(Message::WebSeed(WebSeedMessage::CancelEdit))));
    }
    container(line)
        .padding([size::SPACE_1, size::SPACE_2])
        .width(Length::Fill)
        .style(theme::surface(Surface::Panel))
        .into()
}

// ───────────────────────────── 使用者 ─────────────────────────────

/// 第一欄「國家／地區」只在開啟「解析 peer 的國家」時顯示（同 qBittorrent `PeerListWidget`）。
const PEER_COLUMNS: [Col_; 13] = [
    col("國家／地區", 120.0, false),
    col("IP", 168.0, false),
    col("埠", 64.0, true),
    col("連線", 64.0, false),
    col("旗標", 64.0, false),
    col("用戶端", 168.0, false),
    col("Peer ID 用戶端", 136.0, false),
    col("進度", 72.0, true),
    col("下載速率", 104.0, true),
    col("上傳速率", 104.0, true),
    col("已下載", 96.0, true),
    col("已上傳", 96.0, true),
    col("相關性", 72.0, true),
];

fn peers(app: &App) -> Element<'_, Message> {
    let focused = app.area_focused(crate::app::FocusArea::Details);
    let country_col = PEER_COLUMNS[0];
    let c = &PEER_COLUMNS[1..];
    let columns = if app.resolve_countries { &PEER_COLUMNS[..] } else { c };
    let u = app.settings.units;
    let tokens = app.tokens();
    let rows = app
        .detail
        .peers
        .iter()
        .map(|p| {
            let flags = text_cell(c[3], p.flags.clone(), false);
            let flags = if p.flags_description.is_empty() {
                flags
            } else {
                tip(flags, p.flags_description.clone(), tooltip::Position::FollowCursor)
            };
            // 速度一律用語意色：下載＝downloading、上傳＝seeding（CLAUDE.md §1）；0 用次要文字色。
            let speed = |col: Col_, rate: u64, color: iced::Color| {
                let text = number(format::format_speed(Some(rate), u));
                let text = if rate > 0 { text.color(color) } else { text.style(theme::text_secondary) };
                cell(col, text.into())
            };
            let percent =
                |v: Option<f64>| v.map(format::format_progress).unwrap_or_else(|| format::NO_DATA.to_string());
            let mut cells = Vec::with_capacity(columns.len());
            if app.resolve_countries {
                // 名稱查不到時顯示代碼；沒有資料（區域網路、資料庫還沒下載）顯示「—」。
                let name = match crate::geoip::country_name(&p.country) {
                    Some(name) => name.to_string(),
                    None if p.country.is_empty() => format::NO_DATA.to_string(),
                    None => p.country.clone(),
                };
                cells.push(text_cell(country_col, name, false));
            }
            cells.extend([
                text_cell(c[0], p.ip.clone(), true),
                text_cell(c[1], p.port.to_string(), true),
                text_cell(c[2], p.connection.clone(), false),
                flags,
                text_cell(c[4], p.client.clone(), false),
                text_cell(c[5], p.peer_id_client.clone(), false),
                text_cell(c[6], percent(p.progress), true),
                speed(c[7], p.download_rate, tokens.download().text),
                speed(c[8], p.upload_rate, tokens.upload().text),
                text_cell(c[9], format::format_size(Some(p.total_downloaded), u), true),
                text_cell(c[10], format::format_size(Some(p.total_uploaded), u), true),
                text_cell(c[11], percent(p.relevance), true),
            ]);
            // 可以選取（同 qBittorrent 的 ExtendedSelection）；右鍵先選取，再由外層的 ContextMenu 開選單。
            let key = p.address();
            let selected = app.peer_list.selected.contains(&key);
            let cursor = focused && app.peer_list.anchor.as_ref() == Some(&key);
            let row = iced::widget::mouse_area(
                button(Row::with_children(cells))
                    .padding(0)
                    .style(theme::table_row(selected, cursor))
                    .on_press(Message::PeerPressed(key.clone())),
            )
            .on_right_press(Message::PeerRightPressed(key));
            described(row, Info::row(selected, cursor)).into()
        })
        .collect();
    let body = table(columns, rows, "目前沒有連線中的使用者");
    iced_aw::ContextMenu::new(body, move || super::menu_bar::context_panel_for(app, crate::ui::menu_bar::MenuId::Peers))
        .style(theme::context_menu)
        .into()
}

// ───────────────────────────── 內容 ─────────────────────────────

/// 順序同 `FileColumn::ALL`。
const CONTENT_COLUMNS: [Col_; 6] = [
    col("名稱", 360.0, false),
    col("大小", 96.0, true),
    col("進度", 144.0, false),
    col("下載優先度", 120.0, false),
    col("剩餘", 96.0, true),
    col("可得性", 80.0, true),
];

/// 點表頭排序。
fn content_header(sort: FileSort) -> Element<'static, Message> {
    let cells = CONTENT_COLUMNS.iter().zip(FileColumn::ALL).map(|(c, column)| {
        file_header_cell(column, sort, Length::Fixed(c.width), size::CELL_PADDING, Message::SortFiles)
    });
    group(Row::with_children(cells)).style(theme::surface(Surface::Header)).into()
}

fn content(app: &App) -> Element<'_, Message> {
    let c = CONTENT_COLUMNS;
    let u: UnitSystem = app.settings.units;
    let editable = app.capabilities.file_priority;
    let rows = app
        .detail
        .files
        .iter()
        .map(|f| {
            let group = if f.progress >= 1.0 { StatusGroup::Completed } else { StatusGroup::Downloading };
            let progress = row![
                progress_bar(0.0..=1.0, f.progress as f32)
                    .girth(Length::Fixed(size::PROGRESS_HEIGHT))
                    .length(Length::Fill)
                    .style(theme::progress(group)),
                container(number(format::format_progress(f.progress)))
                    .width(Length::Fixed(52.0))
                    .align_x(Alignment::End),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center);
            let index = f.index;
            let priority: Element<'_, Message> = if editable && f.priority != DownloadPriority::Mixed {
                let pick =
                    pick_list(DownloadPriority::SELECTABLE, Some(f.priority), move |p| Message::FilePriority(index, p))
                        .on_open(Message::FileMenu(true))
                        .on_close(Message::FileMenu(false))
                        .text_size(size::TEXT_TABLE)
                        .font(theme::FONT_UI)
                        .padding([2.0, size::SPACE_2])
                        .width(Length::Fill)
                        .style(theme::pick_list)
                        .menu_style(theme::pick_list_menu);
                focusable(pick, Kind::ChoiceInList)
                    .name(format!("{}的下載優先度", f.path))
                    .value(f.priority.label())
                    .into()
            } else {
                label(f.priority.label()).into()
            };
            table_row(vec![
                text_cell(c[0], f.path.clone(), false),
                text_cell(c[1], format::format_size(Some(f.size), u), true),
                cell(c[2], progress.into()),
                cell(c[3], priority),
                text_cell(c[4], format::format_size(Some(f.remaining), u), true),
                text_cell(
                    c[5],
                    f.availability
                        .map(|a| format!("{:.1}%", (a * 100.0).min(100.0)))
                        .unwrap_or_else(|| format::NO_DATA.to_string()),
                    true,
                ),
            ])
        })
        .collect();
    group(table_with_header(content_header(app.file_sort), &c, rows, "還沒有檔案清單（正在下載 metadata）")).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_runs_merge_and_cover_every_column() {
        assert!(piece_runs(&[], 10).is_empty());
        assert!(piece_runs(&[true], 0).is_empty());

        let pieces = [true, true, true, true, false, false, false, false];
        let runs = piece_runs(&pieces, 4);
        assert_eq!(runs, vec![(0, 2, 1.0), (2, 2, 0.0)]);

        // 分塊比像素少：每個像素欄都要有對應的分塊，不能越界。
        let runs = piece_runs(&[true, false], 7);
        assert_eq!(runs.iter().map(|r| r.1).sum::<usize>(), 7);

        // 分塊比像素多：部分完成的欄用比例表示。
        let half: Vec<bool> = (0..100).map(|i| i % 2 == 0).collect();
        let runs = piece_runs(&half, 10);
        assert_eq!(runs, vec![(0, 10, 0.5)]);
    }
}
