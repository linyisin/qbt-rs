// qbt-rs — 製作 torrent 對話框
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面對照 qBittorrent src/gui/torrentcreatordialog.ui：要分享的路徑、設定（格式、piece 大小、
// 忽略點開頭的檔案、私人、立刻做種）、欄位（tracker、web seed、註解、來源）、進度。

use iced::widget::{column, container, pick_list, progress_bar, row, scrollable, text_editor, text_input, Column};
use iced::{Alignment, Element, Length};
use librqbit::torrent_creator::TorrentFormat;

use crate::app::{App, CreatorForm, CreatorMessage, Message, PieceChoice, DIALOG_INPUT_ID, PIECE_SIZES};
use crate::model::StatusGroup;
use crate::theme::{self, size, IconTone};

use super::dialogs::{browse, check_box, content_height, frame_sized, labeled, segment};
use super::focusable::{focusable, multiline, Kind};
use super::icons::{icon, Icon};
use super::widgets::{note, primary_button, secondary_button, small};
use crate::app::pickers::{Pick, PickWhat, TORRENT_FILES};

fn msg(m: CreatorMessage) -> Message {
    Message::Creator(m)
}

fn field<'a>(
    placeholder: &str,
    value: &'a str,
    on_input: fn(String) -> CreatorMessage,
    busy: bool,
) -> text_input::TextInput<'a, Message> {
    let mut input = text_input(placeholder, value)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    if !busy {
        input = input.on_input(move |v| msg(on_input(v))).on_submit(msg(CreatorMessage::Create));
    }
    input
}

fn area<'a>(
    content: &'a text_editor::Content,
    placeholder: &'a str,
    on_action: fn(text_editor::Action) -> CreatorMessage,
    busy: bool,
) -> Element<'a, Message> {
    let mut editor = text_editor(content)
        .placeholder(placeholder)
        .font(theme::FONT_MONO)
        .size(size::TEXT_TABLE)
        .padding([size::SPACE_1, size::SPACE_2])
        .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
        .style(theme::text_area);
    if !busy {
        editor = editor.on_action(move |a| msg(on_action(a)));
    }
    multiline(content, editor).into()
}

pub fn view<'a>(app: &'a App, form: &'a CreatorForm) -> Element<'a, Message> {
    let busy = form.job.is_some();
    let format_option =
        |caption: &'a str, format: TorrentFormat| (caption, form.format == format, msg(CreatorMessage::Format(format)));
    let check = |caption: &'a str, value: bool, on: fn(bool) -> CreatorMessage| -> Element<'a, Message> {
        check_box(caption, value, if busy { None } else { Some(Box::new(move |v| msg(on(v)))) })
    };

    let settings = column![
        small("設定").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        labeled(
            "Torrent 格式",
            segment(vec![
                format_option("混合（v1＋v2）", TorrentFormat::Hybrid),
                format_option("v2", TorrentFormat::V2),
                format_option("v1", TorrentFormat::V1),
            ]),
        ),
        note("混合格式新舊用戶端都能下載；只有 v2 的 torrent，不支援 BitTorrent v2 的用戶端無法使用。"),
        labeled(
            "Piece 大小",
            focusable(
                pick_list(PIECE_SIZES.map(PieceChoice), Some(form.piece_size), |c| msg(CreatorMessage::PieceSize(c)))
                    .font(theme::FONT_UI)
                    .text_size(size::TEXT_BODY)
                    .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                    .width(Length::Fixed(160.0))
                    .style(theme::pick_list)
                    .menu_style(theme::pick_list_menu),
                Kind::Choice,
            )
            .value(PieceChoice(form.piece_size.0).to_string())
            .into(),
        ),
        check("忽略點（.）開頭的檔案與資料夾", form.ignore_dotfiles, CreatorMessage::IgnoreDotfiles),
        check("私人 torrent（不會透過 DHT、PEX、區域網路尋找使用者）", form.private, CreatorMessage::Private),
        check("建立後立刻開始做種", form.start_seeding, CreatorMessage::StartSeeding),
        // 同 qBittorrent：只有「立刻開始做種」時可以勾。
        check_box(
            "這個 torrent 不套用分享限制",
            form.ignore_share_limits,
            if busy || !form.start_seeding {
                None
            } else {
                Some(Box::new(|v| msg(CreatorMessage::IgnoreShareLimits(v))))
            },
        ),
    ]
    .spacing(size::SPACE_2);

    let fields = column![
        small("欄位").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        labeled(
            "Tracker 網址（一行一個；用空行分隔層級）",
            area(&form.trackers.0, "udp://tracker.example.org:6969/announce", CreatorMessage::Trackers, busy)
        ),
        labeled(
            "Web seed 網址（一行一個）",
            area(&form.web_seeds.0, "https://example.org/pub/", CreatorMessage::WebSeeds, busy)
        ),
        labeled("註解", field("", &form.comment, CreatorMessage::Comment, busy).into()),
        labeled("來源（source，部分私人 tracker 需要）", field("", &form.source, CreatorMessage::Source, busy).into()),
    ]
    .spacing(size::SPACE_2);

    let source_button = |caption, title, what| {
        let pick = Pick::new(title, what, &form.path, |p| msg(CreatorMessage::Path(p)));
        secondary_button(caption, (!busy).then_some(Message::Pick(pick)))
    };
    let mut content: Column<'a, Message> = column![
        labeled(
            "要分享的檔案或資料夾（完整路徑）",
            row![
                field(&crate::platform::example_path("影片/作品"), &form.path, CreatorMessage::Path, busy)
                    .id(DIALOG_INPUT_ID),
                // 同 qBittorrent：檔案和資料夾是系統不同的對話框，各一個按鈕。
                source_button("選擇檔案…", "選擇要分享的檔案", PickWhat::File(None)),
                source_button("選擇資料夾…", "選擇要分享的資料夾", PickWhat::Folder),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .into(),
        ),
        labeled(
            "存成（.torrent 檔的完整路徑）",
            browse(
                field("", &form.output, CreatorMessage::Output, busy),
                !busy,
                Pick::new("另存 torrent 檔案", PickWhat::Save(TORRENT_FILES), &form.output, |p| {
                    msg(CreatorMessage::Output(p))
                })
            )
        ),
        settings,
        fields,
    ]
    .spacing(size::SPACE_4);

    if let Some(job) = &form.job {
        let percent = job.progress();
        content = content.push(labeled(
            "進度",
            row![
                progress_bar(0.0..=1.0, percent)
                    .length(Length::Fill)
                    .girth(Length::Fixed(size::PROGRESS_HEIGHT * 2.0))
                    .style(theme::progress(StatusGroup::Checking)),
                small(format!("{:.0}%", percent * 100.0)),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .into(),
        ));
    }
    match &form.message {
        Some(Ok(text)) => {
            content = content.push(
                row![
                    icon(Icon::CircleCheck, size::ICON_SMALL, IconTone::Status(StatusGroup::Seeding)),
                    small(text.clone()).style(theme::status_text(StatusGroup::Seeding))
                ]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center),
            );
        }
        Some(Err(text)) => {
            content = content.push(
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

    let body = scrollable(container(content).padding(iced::Padding {
        left: size::SPACE_1,
        right: size::SPACE_3,
        ..iced::Padding::ZERO
    }))
    .height(Length::Shrink)
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
    ))
    .style(theme::scrollbar);
    let buttons = if busy {
        vec![secondary_button("取消製作", Some(msg(CreatorMessage::Cancel)))]
    } else {
        vec![
            secondary_button("關閉", Some(Message::CloseDialog)),
            primary_button("製作 torrent", Some(msg(CreatorMessage::Create))),
        ]
    };
    frame_sized(
        "製作 torrent",
        container(body).max_height(content_height(app, size::CREATOR_MAX_HEIGHT)).into(),
        buttons,
        size::CREATOR_WIDTH,
    )
}
