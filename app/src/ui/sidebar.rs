// qbt-rs — 側欄篩選：狀態／分類／標籤／Tracker
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 的 src/gui/transferlistfilterswidget.cpp 與 statusfilterwidget.cpp：
// 四個區段，每個項目後面顯示符合的 torrent 數量。分類有右鍵選單（categoryfilterwidget.cpp）。

use iced::widget::{button, column, container, mouse_area, row, scrollable, space, Column};
use iced::{Alignment, Element, Length};
use iced_aw::ContextMenu;

use crate::a11y::tree::{Info, Role};
use crate::app::{App, FocusArea, Message};
use crate::model::{StatusFilter, StatusGroup};
use crate::theme::{self, size, IconTone};
use crate::ui::menu_bar::MenuId;

use super::focusable::{described, Focusable};
use super::icons::{icon, Icon};
use super::widgets::{ellipsize, label, small, small_number};

/// 狀態篩選的圖示與色調：和列表的狀態欄用同一套顏色＋圖示對照。
fn status_icon(filter: StatusFilter) -> (Icon, IconTone) {
    use IconTone::Status;
    match filter {
        StatusFilter::All => (Icon::List, IconTone::Secondary),
        StatusFilter::Downloading => (Icon::ArrowDown, Status(StatusGroup::Downloading)),
        StatusFilter::Seeding => (Icon::ArrowUp, Status(StatusGroup::Seeding)),
        StatusFilter::Completed => (Icon::Check, Status(StatusGroup::Completed)),
        StatusFilter::Running => (Icon::Play, IconTone::Secondary),
        StatusFilter::Stopped => (Icon::Pause, Status(StatusGroup::Paused)),
        StatusFilter::Active => (Icon::Activity, IconTone::Secondary),
        StatusFilter::Inactive => (Icon::CirclePause, IconTone::Secondary),
        StatusFilter::Stalled | StatusFilter::StalledUploading | StatusFilter::StalledDownloading => {
            (Icon::Clock, Status(StatusGroup::Stalled))
        }
        StatusFilter::Checking => (Icon::Refresh, Status(StatusGroup::Checking)),
        StatusFilter::Moving => (Icon::Move, Status(StatusGroup::Checking)),
        StatusFilter::Errored => (Icon::Warning, Status(StatusGroup::Error)),
    }
}

/// 一個篩選項目：圖示＋名稱＋數量。選取中的項目用 accent 淡底。
fn entry<'a>(
    glyph: Icon,
    tone: IconTone,
    title: &'a str,
    count: usize,
    selected: bool,
    indent: f32,
    message: Message,
) -> Focusable<'a> {
    // 名稱可用的寬度：側欄寬度扣掉內距、圖示、縮排與數量。
    let available = size::SIDEBAR_WIDTH - size::SPACE_2 * 4.0 - size::ICON_SMALL - indent - 44.0;
    let (shown, _) = ellipsize(title, available, size::TEXT_TABLE, false);

    let face = button(
        row![
            space().width(Length::Fixed(indent)),
            icon(glyph, size::ICON_SMALL, tone),
            label(shown.into_owned()).width(Length::Fill),
            small_number(count.to_string()).style(theme::text_secondary),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fixed(size::SIDEBAR_ITEM_HEIGHT))
    .padding([0.0, size::SPACE_2])
    .style(theme::sidebar_item(selected))
    .on_press(message);
    described(face, Info::row(selected, false)).name(format!("{title}，{count}"))
}

/// 右鍵先選取這一項（再由外層的 ContextMenu 開啟選單）。
fn right_click<'a>(face: Focusable<'a>, message: Message) -> Element<'a, Message> {
    mouse_area(face).on_right_press(message).into()
}

/// 螢幕閱讀器會先讀這一段的名稱。
fn listed<'a>(name: &str, rows: Column<'a, Message>) -> Element<'a, Message> {
    described(rows, Info::new(Role::ListBox)).name(name).into()
}

fn section<'a>(title: &'a str) -> Element<'a, Message> {
    container(small(title).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary))
        .padding(iced::Padding { top: size::SPACE_3, right: size::SPACE_2, bottom: size::SPACE_1, left: size::SPACE_2 })
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let counts = &app.counts;
    let filter = &app.filter;
    let mut list: Column<'_, Message> = column![].spacing(1.0).padding([0.0, size::SPACE_1]);

    // 狀態
    list = list.push(section("狀態"));
    let mut statuses: Column<'_, Message> = column![].spacing(1.0);
    for (index, status) in StatusFilter::ALL.iter().enumerate() {
        let (glyph, tone) = status_icon(*status);
        let row = entry(
            glyph,
            tone,
            status.label(),
            counts.status[index],
            filter.status == *status,
            0.0,
            Message::StatusFilterSelected(*status),
        );
        let current = filter.status == *status && app.area_focused(FocusArea::Sidebar);
        statuses = statuses.push(row.current(current));
    }
    list = list.push(listed("狀態", statuses));

    // 分類：右鍵先選取那一項，再開分類的右鍵選單（同 qBittorrent `CategoryFilterWidget`）。
    list = list.push(section("分類"));
    let mut categories: Column<'_, Message> = column![].spacing(1.0);
    categories = categories.push(right_click(
        entry(
            Icon::Layers,
            IconTone::Secondary,
            "全部",
            counts.total,
            filter.category.is_none(),
            0.0,
            Message::CategorySelected(None),
        ),
        Message::CategorySelected(None),
    ));
    categories = categories.push(right_click(
        entry(
            Icon::Folder,
            IconTone::Secondary,
            "未分類",
            counts.uncategorized,
            filter.category.as_deref() == Some(""),
            0.0,
            Message::CategorySelected(Some(String::new())),
        ),
        Message::CategorySelected(Some(String::new())),
    ));
    for (category, count) in &counts.categories {
        // 子分類（父/子）只顯示最後一段並縮排。
        let depth = category.matches('/').count();
        let name = category.rsplit('/').next().unwrap_or(category);
        let select = Message::CategorySelected(Some(category.clone()));
        categories = categories.push(right_click(
            entry(
                if depth == 0 { Icon::Folder } else { Icon::FolderOpen },
                IconTone::Secondary,
                name,
                *count,
                filter.category.as_deref() == Some(category.as_str()),
                depth as f32 * size::SPACE_3,
                select.clone(),
            ),
            select,
        ));
    }
    list = list.push(
        ContextMenu::new(listed("分類", categories), move || {
            super::menu_bar::context_panel_for(app, MenuId::Category)
        })
        .style(theme::context_menu),
    );

    // 標籤：右鍵先選取那一項，再開標籤的右鍵選單（同 qBittorrent `TagFilterWidget`）。
    list = list.push(section("標籤"));
    let mut tags: Column<'_, Message> = column![].spacing(1.0);
    tags = tags.push(right_click(
        entry(
            Icon::Layers,
            IconTone::Secondary,
            "全部",
            counts.total,
            filter.tag.is_none(),
            0.0,
            Message::TagSelected(None),
        ),
        Message::TagSelected(None),
    ));
    tags = tags.push(right_click(
        entry(
            Icon::Tag,
            IconTone::Secondary,
            "無標籤",
            counts.untagged,
            filter.tag.as_deref() == Some(""),
            0.0,
            Message::TagSelected(Some(String::new())),
        ),
        Message::TagSelected(Some(String::new())),
    ));
    for (tag, count) in &counts.tags {
        let select = Message::TagSelected(Some(tag.clone()));
        tags = tags.push(right_click(
            entry(
                Icon::Tag,
                IconTone::Secondary,
                tag,
                *count,
                filter.tag.as_deref() == Some(tag.as_str()),
                0.0,
                select.clone(),
            ),
            select,
        ));
    }
    list = list.push(
        ContextMenu::new(listed("標籤", tags), move || super::menu_bar::context_panel_for(app, MenuId::Tag))
            .style(theme::context_menu),
    );

    // Tracker
    list = list.push(section("Tracker"));
    let mut trackers: Column<'_, Message> = column![].spacing(1.0);
    trackers = trackers.push(entry(
        Icon::Layers,
        IconTone::Secondary,
        "全部",
        counts.total,
        filter.tracker_host.is_none(),
        0.0,
        Message::TrackerSelected(None),
    ));
    trackers = trackers.push(entry(
        Icon::Tracker,
        IconTone::Secondary,
        "無 Tracker",
        counts.trackerless,
        filter.tracker_host.as_deref() == Some(""),
        0.0,
        Message::TrackerSelected(Some(String::new())),
    ));
    for (host, count) in &counts.trackers {
        trackers = trackers.push(entry(
            Icon::Tracker,
            IconTone::Secondary,
            host,
            *count,
            filter.tracker_host.as_deref() == Some(host.as_str()),
            0.0,
            Message::TrackerSelected(Some(host.clone())),
        ));
    }
    list = list.push(listed("Tracker", trackers));

    list = list.push(space().height(Length::Fixed(size::SPACE_3)));

    scrollable(list)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
        ))
        .style(theme::scrollbar)
        .height(Length::Fill)
        .into()
}
