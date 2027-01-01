// qbt-rs — 「搜尋來源」對話框
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 取代 qBittorrent 的搜尋外掛對話框（src/gui/search/searchpluginselectdialog.ui）：來源清單（名稱、網址、
// 分類、啟用）、測試、移除，以及加入 Torznab 伺服器、匯入設定檔。來源是什麼見 search/mod.rs。

use iced::widget::{checkbox, column, container, row, scrollable, text_input, tooltip, Column};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message, SearchMessage, SourceDialog, SourceTask, DIALOG_INPUT_ID};
use crate::model::StatusGroup;
use crate::theme::{self, size, IconTone};

use super::dialogs::frame_sized;
use super::focusable::{focusable, group, Kind};
use super::icons::{icon, Icon};
use super::search::categories_text;
use super::widgets::{body, icon_button, label, note, primary_button, secondary_button, small, tip};
use crate::app::pickers::{Pick, PickWhat, JSON_FILES};

fn msg(m: SearchMessage) -> Message {
    Message::Search(m)
}

fn field<'a>(
    placeholder: &str,
    value: &str,
    secure: bool,
    on_input: fn(String) -> SearchMessage,
    on_submit: SearchMessage,
) -> iced::widget::TextInput<'a, Message> {
    text_input(placeholder, value)
        .on_input(move |v| msg(on_input(v)))
        .on_submit(msg(on_submit))
        .secure(secure)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fill)
        .style(theme::text_field)
}

/// 欄位名稱在上、輸入框在下。
fn titled<'a>(title: &'a str, input: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    column![small(title).style(theme::text_secondary), input.into()].spacing(size::SPACE_1).width(Length::Fill).into()
}

fn source_list<'a>(app: &'a App, dialog: &'a SourceDialog) -> Element<'a, Message> {
    let mut list: Column<'a, Message> = column![].spacing(size::SPACE_1);
    for (index, source) in app.search_engine.sources.iter().enumerate() {
        let id = source.id.clone();
        let line = row![
            focusable(
                checkbox(source.enabled)
                    .on_toggle(move |v| msg(SearchMessage::ToggleSource(id.clone(), v)))
                    .size(size::ICON)
                    .style(theme::check),
                Kind::Check
            )
            .checked(source.enabled)
            .name(format!("啟用「{}」", source.name)),
            column![
                row![
                    label(source.name.clone()).font(theme::FONT_UI_MEDIUM),
                    small(source.kind_name()).style(theme::text_secondary)
                ]
                .spacing(size::SPACE_2)
                .align_y(Alignment::Center),
                small(format!("{}・分類：{}", source.url(), categories_text(&source.categories())))
                    .style(theme::text_secondary),
            ]
            .spacing(2.0)
            .width(Length::Fill),
            icon_button(
                Icon::Refresh,
                "測試這個來源能不能用",
                dialog.busy.is_none().then(|| msg(SearchMessage::TestSource(source.id.clone()))),
            ),
            icon_button(
                Icon::Trash,
                if source.built_in {
                    "內建的來源不能移除，不想用的話取消勾選就好"
                } else {
                    "移除這個來源"
                },
                (!source.built_in).then(|| msg(SearchMessage::RemoveSource(source.id.clone()))),
            ),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center);
        let state = if source.enabled { "已啟用" } else { "已停用" };
        // 鍵盤游標所在的來源：選取底色＋accent 框。
        let row = container(line).padding(size::SPACE_1).style(theme::cursor_row(index == dialog.cursor));
        list = list.push(tip(row, format!("勾選表示啟用（目前{state}）"), tooltip::Position::Top));
    }
    container(scrollable(group(list)).style(theme::scrollbar)).height(Length::Fixed(200.0)).into()
}

fn torznab_form(dialog: &SourceDialog) -> Element<'_, Message> {
    let adding = dialog.busy == Some(SourceTask::Adding);
    let ready = dialog.busy.is_none() && !dialog.url.trim().is_empty();
    column![
        small("加入 Torznab 伺服器（Jackett、Prowlarr）").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        titled(
            "網址",
            field(
                "http://127.0.0.1:9117/api/v2.0/indexers/all/results/torznab/",
                &dialog.url,
                false,
                SearchMessage::SourceUrl,
                SearchMessage::AddTorznab,
            )
            .id(DIALOG_INPUT_ID),
        ),
        row![
            titled(
                "API 金鑰",
                field(
                    "從 Jackett 或 Prowlarr 的網頁複製",
                    &dialog.api_key,
                    !dialog.show_key,
                    SearchMessage::SourceKey,
                    SearchMessage::AddTorznab,
                ),
            ),
            titled(
                "名稱（可以不填）",
                field("用伺服器的名稱", &dialog.name, false, SearchMessage::SourceName, SearchMessage::AddTorznab,),
            ),
        ]
        .spacing(size::SPACE_2),
        row![
            focusable(
                checkbox(dialog.show_key)
                    .label("顯示金鑰")
                    .on_toggle(|v| msg(SearchMessage::ShowKey(v)))
                    .size(size::ICON)
                    .text_size(size::TEXT_TABLE)
                    .font(theme::FONT_UI)
                    .style(theme::check),
                Kind::Check
            )
            .checked(dialog.show_key),
            iced::widget::space().width(Length::Fill),
            primary_button(
                if adding { "連線中…" } else { "測試並加入" },
                ready.then(|| msg(SearchMessage::AddTorznab)),
            ),
        ]
        .align_y(Alignment::Center),
    ]
    .spacing(size::SPACE_1)
    .into()
}

fn import_form(dialog: &SourceDialog) -> Element<'_, Message> {
    let importing = dialog.busy == Some(SourceTask::Importing);
    let ready = dialog.busy.is_none() && !dialog.import.trim().is_empty();
    let pick = Pick::new("選擇搜尋來源的設定檔", PickWhat::File(Some(JSON_FILES)), &dialog.import, |p| {
        msg(SearchMessage::ImportPath(p))
    });
    column![
        small("匯入設定檔").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        row![
            field(
                "設定檔的網址，或本機 .json 檔的路徑",
                &dialog.import,
                false,
                SearchMessage::ImportPath,
                SearchMessage::Import,
            ),
            secondary_button("瀏覽…", dialog.busy.is_none().then_some(Message::Pick(pick))),
            secondary_button(if importing { "匯入中…" } else { "匯入" }, ready.then(|| msg(SearchMessage::Import)),),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
        note("設定檔用文字描述一個網站的搜尋方式，不會在這台電腦上執行程式。寫法見專案的 docs/search-sources.md。"),
    ]
    .spacing(size::SPACE_1)
    .into()
}

/// 最近一次操作的結果：圖示＋文字，不只靠顏色。
fn status(dialog: &SourceDialog) -> Element<'_, Message> {
    let (glyph, tone, text) = match (&dialog.busy, &dialog.message) {
        (Some(SourceTask::Testing), _) => (Icon::Refresh, None, "正在測試…"),
        (_, Some(Ok(text))) => (Icon::CircleCheck, Some(StatusGroup::Seeding), text.as_str()),
        (_, Some(Err(text))) => (Icon::Warning, Some(StatusGroup::Error), text.as_str()),
        // 留一行的高度，訊息出現時對話框不會跳動。
        _ => return small(" ").into(),
    };
    let caption = small(text).width(Length::Fill);
    row![
        icon(glyph, size::ICON_SMALL, tone.map_or(IconTone::Secondary, IconTone::Status)),
        match tone {
            Some(group) => caption.style(theme::status_text(group)),
            None => caption.style(theme::text_secondary),
        }
    ]
    .spacing(size::SPACE_1)
    .align_y(Alignment::Center)
    .into()
}

pub fn view<'a>(app: &'a App, dialog: &'a SourceDialog) -> Element<'a, Message> {
    let content = column![
        source_list(app, dialog),
        status(dialog),
        torznab_form(dialog),
        import_form(dialog),
        row![
            icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Stalled)),
            body("下載 torrent 時，請遵守所在地的著作權法。").width(Length::Fill),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
        note("鍵盤（輸入框以外，在輸入框裡先按 Esc）：↑↓ 選來源、空白鍵啟用或停用、Delete 移除。"),
    ]
    .spacing(size::SPACE_3);

    frame_sized(
        "搜尋來源",
        content.into(),
        vec![primary_button("關閉", Some(Message::CloseDialog))],
        size::SEARCH_SOURCES_WIDTH,
    )
}
