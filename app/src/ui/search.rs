// qbt-rs — 搜尋分頁
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面照 qBittorrent src/gui/search/searchwidget.ui 與 searchjobwidget.ui：上面一列是關鍵字、分類、
// 來源、搜尋／停止、搜尋來源…；下面是每次搜尋的結果分頁（可以關閉），每個分頁有篩選列、
// 結果表格（名稱、大小、種子、下載者、搜尋引擎、發布時間，點表頭排序）與「下載」「開啟說明頁」。
// 數字欄位靠右、用等寬數字（CLAUDE.md §6）；搜尋狀態用圖示＋文字，不只靠顏色。

use iced::widget::{
    button, checkbox, column, container, mouse_area, pick_list, row, scrollable, space, text_input, tooltip, Column,
    Row,
};
use iced::{Alignment, Element, Length};

use crate::a11y::tree::Info;
use crate::app::{App, JobStatus, Message, SearchColumn, SearchJob, SearchMessage, SEARCH_QUERY_ID};
use crate::format;
use crate::model::StatusGroup;
use crate::search::category_name;
use crate::theme::{self, size, IconTone, Surface};

use super::focusable::{described, focusable, group, named, Kind};
use super::icons::{icon, Icon};
use super::widgets::{body, ellipsize, icon_button, label, note, number, primary_button, secondary_button, small, tip};

fn msg(m: SearchMessage) -> Message {
    Message::Search(m)
}

pub fn view(app: &App) -> Element<'_, Message> {
    let mut page: Column<'_, Message> = column![top_bar(app)];
    if let Err(reason) = app.search_engine.readiness() {
        page = page.push(notice(reason));
    } else if !app.search_engine.sources.iter().any(|s| s.enabled) {
        page = page.push(notice("沒有啟用的搜尋來源。按「搜尋來源…」加入 Jackett、Prowlarr，或匯入設定檔。".into()));
    }
    let body: Element<'_, Message> = if app.search_page.jobs.is_empty() {
        empty()
    } else {
        column![job_tabs(app), job_view(app)].height(Length::Fill).into()
    };
    page.push(container(body).height(Length::Fill).style(theme::surface(Surface::List))).into()
}

fn notice<'a>(text: String) -> Element<'a, Message> {
    container(
        row![icon(Icon::Info, size::ICON, IconTone::Secondary), body(text).width(Length::Fill)]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
    )
    .padding([size::SPACE_1, size::SPACE_3])
    .width(Length::Fill)
    .style(theme::surface(Surface::Panel))
    .into()
}

fn top_bar(app: &App) -> Element<'_, Message> {
    let page = &app.search_page;
    let running = page.current().is_some_and(|j| j.status == JobStatus::Running);
    let categories = app.search_categories();
    let selected_category =
        categories.iter().find(|c| c.0 == page.category).cloned().or_else(|| categories.first().cloned());
    let query = text_input("搜尋 torrent…（用雙引號包住詞組，例如 \"big buck bunny\"）", &page.query)
        .id(SEARCH_QUERY_ID)
        .on_input(|t| msg(SearchMessage::QueryChanged(t)))
        .on_submit(msg(SearchMessage::Start))
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fill)
        .style(theme::text_field);
    let query = named("搜尋 torrent", query);
    let category_value = selected_category.as_ref().map(ToString::to_string).unwrap_or_default();
    let pick = |w: f32| {
        (w, theme::pick_list as fn(&iced::Theme, iced::widget::pick_list::Status) -> iced::widget::pick_list::Style)
    };
    let (cw, cs) = pick(140.0);
    let (pw, ps) = pick(180.0);
    let action: Element<'_, Message> = if running {
        secondary_button("停止", Some(msg(SearchMessage::Stop)))
    } else {
        primary_button("搜尋", (!page.query.trim().is_empty()).then(|| msg(SearchMessage::Start)))
    };
    container(
        row![
            tip(query, crate::platform::shortcuts("按 Enter 開始搜尋（Ctrl+F 跳到這裡）"), tooltip::Position::Bottom),
            // 搜尋紀錄（qBittorrent 用輸入框的自動完成；iced 沒有，改成下拉選單，新的在上）。
            tip(
                focusable(
                    pick_list(app.search_history.iter().rev().cloned().collect::<Vec<_>>(), None::<String>, |p| msg(
                        SearchMessage::History(p)
                    ),)
                    .placeholder(if app.search_history.is_empty() { "沒有搜尋紀錄" } else { "最近的搜尋" })
                    .text_size(size::TEXT_TABLE)
                    .font(theme::FONT_UI)
                    .width(Length::Fixed(cw))
                    .style(cs)
                    .menu_style(theme::pick_list_menu),
                    Kind::Choice
                )
                .name("最近的搜尋"),
                "最近的搜尋",
                tooltip::Position::Bottom,
            ),
            tip(
                focusable(
                    pick_list(categories, selected_category, |c| msg(SearchMessage::Category(c)))
                        .text_size(size::TEXT_TABLE)
                        .font(theme::FONT_UI)
                        .width(Length::Fixed(cw))
                        .style(cs)
                        .menu_style(theme::pick_list_menu),
                    Kind::Choice
                )
                .name("分類")
                .value(category_value),
                crate::platform::shortcuts("分類（鍵盤：Ctrl+↑／↓）"),
                tooltip::Position::Bottom,
            ),
            tip(
                focusable(
                    pick_list(app.search_source_choices(), Some(page.sources.clone()), |p| msg(
                        SearchMessage::Sources(p)
                    ))
                    .text_size(size::TEXT_TABLE)
                    .font(theme::FONT_UI)
                    .width(Length::Fixed(pw))
                    .style(ps)
                    .menu_style(theme::pick_list_menu),
                    Kind::Choice
                )
                .name("搜尋來源")
                .value(page.sources.to_string()),
                crate::platform::shortcuts("搜尋來源（鍵盤：Ctrl+Shift+↑／↓）"),
                tooltip::Position::Bottom,
            ),
            action,
            secondary_button("搜尋來源…", Some(msg(SearchMessage::OpenSources))),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_2, size::SPACE_3])
    .width(Length::Fill)
    .style(theme::surface(Surface::Base))
    .into()
}

fn empty<'a>() -> Element<'a, Message> {
    container(
        column![
            row![icon(Icon::Search, size::ICON, IconTone::Secondary), body("輸入關鍵字，按 Enter 開始搜尋")]
                .spacing(size::SPACE_2)
                .align_y(Alignment::Center),
            note("每次搜尋會開一個結果分頁。請遵守所在地的著作權法，只下載你有權利取得的內容。")
                .align_x(Alignment::Center),
        ]
        .spacing(size::SPACE_2)
        .align_x(Alignment::Center)
        .max_width(420.0),
    )
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

fn status_icon(job: &SearchJob) -> (Icon, IconTone) {
    match job.status {
        JobStatus::Running => (Icon::Refresh, IconTone::Status(StatusGroup::Checking)),
        JobStatus::Finished => (Icon::Check, IconTone::Secondary),
        JobStatus::Aborted => (Icon::Pause, IconTone::Secondary),
        JobStatus::Partial(_) => (Icon::Warning, IconTone::Status(StatusGroup::Stalled)),
        JobStatus::Failed(_) => (Icon::Warning, IconTone::Status(StatusGroup::Error)),
    }
}

/// 搜尋結果的分頁列：狀態圖示＋關鍵字＋結果數，右邊有關閉按鈕。
fn job_tabs(app: &App) -> Element<'_, Message> {
    let mut tabs: Row<'_, Message> = row![];
    for (index, job) in app.search_page.jobs.iter().enumerate() {
        let selected = index == app.search_page.active;
        let (glyph, tone) = status_icon(job);
        let (pattern, _) = ellipsize(&job.pattern, 160.0, size::TEXT_TABLE, false);
        let caption = format!("{pattern}（{}）", job.results.len());
        let text = if selected { label(caption).font(theme::FONT_UI_MEDIUM) } else { label(caption) };
        let face = button(
            row![icon(glyph, size::ICON_SMALL, tone), text]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .height(Length::Fixed(size::TAB_BAR_HEIGHT - size::FOCUS_RING))
        .padding(iced::Padding { left: size::SPACE_3, right: size::SPACE_1, top: 0.0, bottom: 0.0 })
        .style(theme::tab_button(selected))
        .on_press(msg(SearchMessage::SelectTab(index)));
        let close = icon_button(Icon::Close, "關閉這個搜尋（Ctrl+W）", Some(msg(SearchMessage::CloseTab(index))));
        let indicator = container(space())
            .width(Length::Fill)
            .height(Length::Fixed(size::FOCUS_RING))
            .style(theme::tab_indicator(selected));
        let face = focusable(face, Kind::Button).selected(selected).tab().ring_inside();
        let tab = column![row![face, close].align_y(Alignment::Center), indicator].width(Length::Shrink);
        tabs = tabs.push(tip(tab, format!("{}：{}", job.pattern, job.status_text()), tooltip::Position::Bottom));
    }
    container(
        scrollable(group(tabs))
            .direction(scrollable::Direction::Horizontal(scrollable::Scrollbar::new().width(4.0).scroller_width(4.0))),
    )
    .width(Length::Fill)
    .height(Length::Fixed(size::TAB_BAR_HEIGHT + 4.0))
    .padding([0.0, size::SPACE_1])
    .style(theme::tab_bar)
    .into()
}

fn small_field<'a>(placeholder: &'a str, value: &'a str, on_input: fn(String) -> Message) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .font(theme::FONT_MONO)
        .size(size::TEXT_TABLE)
        .padding([size::SPACE_1, size::SPACE_2])
        .width(Length::Fixed(72.0))
        .style(theme::text_field)
        .into()
}

fn job_view(app: &App) -> Element<'_, Message> {
    let Some(job) = app.search_page.current() else { return space().into() };
    let visible = job.visible();

    let (glyph, tone) = status_icon(job);
    let failed = matches!(job.status, JobStatus::Failed(_));
    let status_text = small(job.status_text());
    let status_text = if failed {
        status_text.style(theme::status_text(StatusGroup::Error))
    } else {
        status_text.style(theme::text_secondary)
    };
    let filters = row![
        row![icon(glyph, size::ICON_SMALL, tone), status_text].spacing(size::SPACE_1).align_y(Alignment::Center),
        small(format!("結果：顯示 {} 筆，共 {} 筆", visible.len(), job.results.len())).style(theme::text_secondary),
        space().width(Length::Fill),
        tip(
            focusable(
                checkbox(job.filter.names_only)
                    .label("只看名稱符合的")
                    .on_toggle(|v| msg(SearchMessage::NamesOnly(v)))
                    .size(size::ICON)
                    .text_size(size::TEXT_TABLE)
                    .font(theme::FONT_UI)
                    .style(theme::check),
                Kind::Check
            )
            .checked(job.filter.names_only),
            "有些搜尋引擎也會比對說明文字；勾選後只顯示名稱包含每個關鍵字的結果",
            tooltip::Position::Bottom,
        ),
        small("種子至少").style(theme::text_secondary),
        small_field("0", &job.filter.min_seeds, |v| msg(SearchMessage::MinSeeds(v))),
        small("大小（MiB）").style(theme::text_secondary),
        small_field("0", &job.filter.min_size, |v| msg(SearchMessage::MinSize(v))),
        small("到").style(theme::text_secondary),
        small_field("∞", &job.filter.max_size, |v| msg(SearchMessage::MaxSize(v))),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);

    let selected = job.selected;
    let actions = row![
        primary_button("下載", selected.map(|i| msg(SearchMessage::Download(i)))),
        secondary_button(
            "開啟說明頁",
            selected
                .filter(|&i| job.results.get(i).is_some_and(|r| !r.desc_link.is_empty()))
                .map(|i| msg(SearchMessage::OpenDescription(i))),
        ),
        note("雙擊結果或按 Enter 也可以下載。"),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);

    column![
        container(filters).padding([size::SPACE_2, size::SPACE_3]),
        results_header(job),
        results(app, job, &visible),
        container(actions)
            .padding([size::SPACE_2, size::SPACE_3])
            .style(theme::surface(Surface::Panel))
            .width(Length::Fill),
    ]
    .height(Length::Fill)
    .into()
}

const COLUMNS: [(SearchColumn, &str, f32); 6] = [
    (SearchColumn::Name, "名稱", 0.0),
    (SearchColumn::Size, "大小", 96.0),
    (SearchColumn::Seeders, "種子", 72.0),
    (SearchColumn::Leechers, "下載者", 72.0),
    (SearchColumn::Engine, "搜尋引擎", 150.0),
    (SearchColumn::Published, "發布時間", 140.0),
];

fn width(w: f32) -> Length {
    if w == 0.0 {
        Length::Fill
    } else {
        Length::Fixed(w)
    }
}

fn results_header(job: &SearchJob) -> Element<'_, Message> {
    let mut cells: Row<'_, Message> = row![];
    for (column, title, w) in COLUMNS {
        let sorted = job.sort.0 == column;
        let arrow: Element<'_, Message> = if sorted {
            icon(if job.sort.1 { Icon::ChevronDown } else { Icon::ChevronUp }, size::ICON_SMALL, IconTone::Primary)
                .into()
        } else {
            space().width(Length::Fixed(size::ICON_SMALL)).into()
        };
        let numeric = !matches!(column, SearchColumn::Name | SearchColumn::Engine | SearchColumn::Published);
        let caption =
            small(title).font(if sorted { theme::FONT_UI_MEDIUM } else { theme::FONT_UI }).style(theme::text_secondary);
        let content: Row<'_, Message> = if numeric {
            row![space().width(Length::Fill), arrow, caption]
        } else {
            row![caption, arrow, space().width(Length::Fill)]
        };
        let hint = format!(
            "依{title}排序{}",
            if sorted {
                if job.sort.1 {
                    "（目前由大到小）"
                } else {
                    "（目前由小到大）"
                }
            } else {
                ""
            }
        );
        let cell = tip(
            button(content.spacing(size::SPACE_1).align_y(Alignment::Center).height(Length::Fill))
                .width(width(w))
                .height(Length::Fixed(size::HEADER_HEIGHT))
                .padding([0.0, size::SPACE_2])
                .style(theme::header_cell)
                .on_press(msg(SearchMessage::SortBy(column))),
            hint,
            tooltip::Position::Bottom,
        );
        cells = cells.push(focusable(cell, Kind::Button).selected(sorted).ring_inside());
    }
    group(cells.push(space().width(Length::Fixed(size::SCROLLBAR))))
        .width(Length::Fill)
        .style(theme::surface(Surface::Header))
        .into()
}

fn results<'a>(app: &'a App, job: &'a SearchJob, visible: &[usize]) -> Element<'a, Message> {
    if visible.is_empty() {
        let text = match job.status {
            JobStatus::Running => "搜尋中，結果會陸續出現…",
            _ if job.results.is_empty() => "沒有找到結果。可以換個關鍵字、分類，或改用其他來源。",
            _ => "沒有符合篩選條件的結果，可以放寬上面的篩選。",
        };
        return container(
            row![icon(Icon::Info, size::ICON, IconTone::Secondary), small(text).style(theme::text_secondary)]
                .spacing(size::SPACE_2),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    }
    let units = app.settings.units;
    let name_width = 360.0;
    let mut list: Column<'_, Message> = column![];
    for &index in visible {
        let r = &job.results[index];
        let selected = job.selected == Some(index);
        let (name, cut) = ellipsize(&r.name, name_width, size::TEXT_TABLE, false);
        let count = |v: i64| if v < 0 { format::NO_DATA.to_string() } else { v.to_string() };
        let cells = row![
            label(name.into_owned()).width(Length::Fill),
            container(number(format::format_size((r.size >= 0).then_some(r.size as u64), units)))
                .width(Length::Fixed(96.0))
                .align_x(Alignment::End),
            container(number(count(r.seeders))).width(Length::Fixed(72.0)).align_x(Alignment::End),
            container(number(count(r.leechers))).width(Length::Fixed(72.0)).align_x(Alignment::End),
            container(label(ellipsize(&r.engine, 134.0, size::TEXT_TABLE, false).0.into_owned()))
                .width(Length::Fixed(150.0))
                .padding([0.0, size::SPACE_2]),
            container(number(format::format_timestamp(r.pub_date))).width(Length::Fixed(140.0)),
        ]
        .spacing(0.0)
        .align_y(Alignment::Center)
        .height(Length::Fill);
        let face = button(cells)
            .width(Length::Fill)
            .height(Length::Fixed(size::ROW_HEIGHT))
            .padding([0.0, size::SPACE_2])
            .style(theme::sidebar_item(selected))
            .on_press(msg(SearchMessage::SelectResult(index)));
        let row = mouse_area(face).on_double_click(msg(SearchMessage::Download(index)));
        let row = described(row, Info::row(selected, selected));
        list = list.push(if cut { tip(row, r.name.clone(), tooltip::Position::Bottom) } else { row.into() });
    }
    scrollable(list).height(Length::Fill).style(theme::scrollbar).into()
}

/// 分類名稱的中文（給來源對話框用）。
pub fn categories_text(categories: &[String]) -> String {
    if categories.is_empty() {
        "—".into()
    } else {
        categories.iter().map(|c| category_name(c)).collect::<Vec<_>>().join("、")
    }
}
