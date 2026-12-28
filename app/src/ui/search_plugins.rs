// qbt-rs — 搜尋外掛對話框
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/gui/search/searchpluginselectdialog.ui：已安裝的外掛（名稱、版本、網站、分類、
// 啟用）、移除、安裝新外掛，以及著作權提醒與外掛網站連結。和原版的差異：安裝來源（網址或本機檔案）
// 直接打在對話框裡，不另開對話框。「檢查更新」同原版：下載外掛網站的 versions.txt，有新版就直接重新安裝。

use iced::widget::{checkbox, column, container, row, scrollable, text_input, tooltip, Column};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message, PluginDialog, SearchMessage, DIALOG_INPUT_ID};
use crate::model::StatusGroup;
use crate::theme::{self, size, IconTone};

use super::dialogs::frame_sized;
use super::icons::{icon, Icon};
use super::search::categories_text;
use super::widgets::{body, icon_button, label, note, primary_button, secondary_button, small, tip};

fn msg(m: SearchMessage) -> Message {
    Message::Search(m)
}

pub fn view<'a>(app: &'a App, dialog: &'a PluginDialog) -> Element<'a, Message> {
    let mut list: Column<'a, Message> = column![].spacing(size::SPACE_1);
    if app.search_engine.plugins.is_empty() {
        list = list.push(note("還沒有安裝任何搜尋外掛。"));
    }
    for (index, plugin) in app.search_engine.plugins.iter().enumerate() {
        let name = plugin.name.clone();
        let line = row![
            checkbox(plugin.enabled)
                .on_toggle(move |v| msg(SearchMessage::TogglePlugin(name.clone(), v)))
                .size(size::ICON)
                .style(theme::check),
            column![
                row![
                    label(plugin.full_name.clone()).font(theme::FONT_UI_MEDIUM),
                    small(format!("版本 {}", plugin.version)).style(theme::text_secondary)
                ]
                .spacing(size::SPACE_2)
                .align_y(Alignment::Center),
                small(format!("{}・分類：{}", plugin.url, categories_text(&plugin.categories)))
                    .style(theme::text_secondary),
            ]
            .spacing(2.0)
            .width(Length::Fill),
            icon_button(Icon::Trash, "移除這個外掛", Some(msg(SearchMessage::Uninstall(plugin.name.clone())))),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center);
        let state = if plugin.enabled { "已啟用" } else { "已停用" };
        // 鍵盤游標所在的外掛：選取底色＋accent 框。
        let row =
            container(line).padding([size::SPACE_1, size::SPACE_1]).style(theme::cursor_row(index == dialog.cursor));
        list = list.push(tip(row, format!("勾選表示啟用（目前{state}）"), tooltip::Position::Top));
    }

    let installing = dialog.busy;
    let mut install = column![
        small("安裝新的外掛").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        row![
            text_input("外掛的網址（https://…/xxx.py）或本機 .py 檔的路徑", &dialog.source)
                .id(DIALOG_INPUT_ID)
                .on_input(|v| msg(SearchMessage::InstallSource(v)))
                .on_submit(msg(SearchMessage::Install))
                .font(theme::FONT_UI)
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .width(Length::Fill)
                .style(theme::text_field),
            primary_button(
                if installing { "安裝中…" } else { "安裝" },
                (!installing && !dialog.source.trim().is_empty()).then(|| msg(SearchMessage::Install)),
            ),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(size::SPACE_1);
    match &dialog.message {
        Some(Ok(text)) => {
            install = install.push(
                row![
                    icon(Icon::CircleCheck, size::ICON_SMALL, IconTone::Status(StatusGroup::Seeding)),
                    small(text.clone()).style(theme::status_text(StatusGroup::Seeding))
                ]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center),
            );
        }
        Some(Err(text)) => {
            install = install.push(
                row![
                    icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                    small(text.clone()).style(theme::status_text(StatusGroup::Error))
                ]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center),
            );
        }
        None => {}
    }

    let content = column![
        small("已安裝的搜尋外掛").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        container(scrollable(list).style(theme::scrollbar)).height(Length::Fixed(240.0)),
        install,
        row![
            icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Stalled)),
            body("從這些搜尋引擎下載 torrent 時，請遵守所在地的著作權法。").width(Length::Fill),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
        note("鍵盤（輸入框以外，在輸入框裡先按 Esc）：↑↓ 選外掛、空白鍵啟用或停用、Delete 移除。"),
        row![
            note("可以在 qBittorrent 的外掛網站找到更多外掛：").width(Length::Shrink),
            secondary_button("開啟 plugins.qbittorrent.org", Some(msg(SearchMessage::OpenPluginSite))),
            secondary_button(
                "檢查更新",
                (!installing && !app.search_engine.plugins.is_empty()).then(|| msg(SearchMessage::CheckUpdates)),
            ),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(size::SPACE_3);

    frame_sized(
        "搜尋外掛",
        content.into(),
        vec![primary_button("關閉", Some(Message::CloseDialog))],
        size::SEARCH_PLUGINS_WIDTH,
    )
}
