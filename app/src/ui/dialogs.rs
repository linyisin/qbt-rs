// qbt-rs — 對話框：新增 torrent、確認移除、單行輸入、設定、關於
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 所有對話框都可以用 Esc 或「取消」關閉，Enter 送出。
// 錯誤訊息不在對話框裡另外顯示：送出失敗時 App 保留對話框與輸入內容，訊息出現在狀態列上方的訊息列。

use iced::widget::{button, checkbox, column, container, row, space, text_input, Column as Col, Row};
use iced::{Alignment, Element, Length};

use crate::app::{AddForm, App, Dialog, Message, QueueLimit, SettingsForm, ThemePref, DIALOG_INPUT_ID};
use crate::backend::{EncryptionMode, PeerProtocol};
use crate::format::UnitSystem;
use crate::model::StatusGroup;
use crate::theme::{self, size, IconTone};

use super::icons::{icon, Icon};
use super::widgets::{body, heading, icon_button, note, primary_button, secondary_button, small};

pub fn view<'a>(app: &'a App, dialog: &'a Dialog) -> Element<'a, Message> {
    match dialog {
        Dialog::AddLink(form) => add(form, true),
        Dialog::AddFile(form) => add(form, false),
        Dialog::ConfirmRemove { ids, delete_files } => {
            let names: Vec<&str> = ids.iter().filter_map(|id| app.torrent(id)).map(|t| t.name.as_str()).collect();
            confirm_remove(names, *delete_files)
        }
        Dialog::Prompt { kind, value, .. } => frame(
            kind.title(),
            column![note(kind.hint()), input("", value, Message::DialogValue, true)]
                .spacing(size::SPACE_2)
                .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
        ),
        Dialog::Settings(form) => settings(app, form),
        Dialog::About => about(app),
    }
}

/// 對話框外框：標題列（標題＋關閉按鈕）、內容、右下角按鈕列。
fn frame<'a>(title: &'a str, content: Element<'a, Message>, buttons: Vec<Element<'a, Message>>) -> Element<'a, Message> {
    let header = row![heading(title).width(Length::Fill), icon_button(Icon::Close, "關閉（Esc）", Some(Message::CloseDialog))]
        .align_y(Alignment::Center);
    let actions = Row::with_children(buttons).spacing(size::SPACE_2);
    container(
        column![header, content, row![space().width(Length::Fill), actions]]
            .spacing(size::SPACE_4),
    )
    .width(Length::Fixed(size::DIALOG_WIDTH))
    .padding(size::SPACE_6)
    .style(theme::dialog)
    .into()
}

/// 欄位名稱＋輸入框。`first` 的輸入框開啟時自動取得焦點。
fn input<'a>(placeholder: &'a str, value: &'a str, on_input: fn(String) -> Message, first: bool) -> Element<'a, Message> {
    let mut field = text_input(placeholder, value)
        .on_input(on_input)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    if first {
        field = field.id(DIALOG_INPUT_ID);
    }
    field.into()
}

fn labeled<'a>(name: &'a str, field: Element<'a, Message>) -> Element<'a, Message> {
    column![small(name).style(theme::text_secondary), field].spacing(size::SPACE_1).into()
}

fn check<'a>(caption: &'a str, checked: bool, on_toggle: fn(bool) -> Message) -> Element<'a, Message> {
    checkbox(checked)
        .label(caption)
        .on_toggle(on_toggle)
        .size(size::ICON)
        .text_size(size::TEXT_BODY)
        .font(theme::FONT_UI)
        .spacing(size::SPACE_2)
        .style(theme::check)
        .into()
}

// ───────────────────────────── 新增 torrent ─────────────────────────────

fn add(form: &AddForm, link: bool) -> Element<'_, Message> {
    let (title, source_name, placeholder) = if link {
        ("新增 torrent 連結", "磁力連結或 .torrent 網址", "magnet:?xt=urn:btih:…")
    } else {
        // 原生的檔案選擇視窗之後再加（需要另外的 crate），目前先輸入路徑。
        ("新增 torrent 檔案", ".torrent 檔案的路徑", "/home/使用者/下載/example.torrent")
    };
    let can_submit = !form.source.trim().is_empty();
    frame(
        title,
        column![
            labeled(source_name, input(placeholder, &form.source, Message::DialogSource, true)),
            labeled("儲存到", input("預設下載資料夾", &form.save_path, Message::DialogSavePath, false)),
            labeled("分類", input("不分類", &form.category, Message::DialogCategory, false)),
            check("加入後立即開始", form.start, Message::DialogStart),
        ]
        .spacing(size::SPACE_3)
        .into(),
        vec![
            secondary_button("取消", Some(Message::CloseDialog)),
            primary_button("新增", can_submit.then_some(Message::DialogSubmit)),
        ],
    )
}

// ───────────────────────────── 確認移除 ─────────────────────────────

fn confirm_remove(names: Vec<&str>, delete_files: bool) -> Element<'_, Message> {
    const SHOWN: usize = 3;
    let question = if names.len() == 1 {
        "確定要從清單移除這個 torrent 嗎？".to_string()
    } else {
        format!("確定要從清單移除這 {} 個 torrent 嗎？", names.len())
    };
    let mut list: Col<'_, Message> = column![].spacing(2.0);
    for name in names.iter().take(SHOWN) {
        list = list.push(body(format!("・{name}")));
    }
    if names.len() > SHOWN {
        list = list.push(small(format!("還有另外 {} 個", names.len() - SHOWN)).style(theme::text_secondary));
    }

    let mut content: Col<'_, Message> = column![body(question), list, check("同時刪除硬碟上的檔案", delete_files, Message::DialogDeleteFiles)]
        .spacing(size::SPACE_3);
    if delete_files {
        // 破壞性操作：圖示＋文字說明後果（不只靠紅色）。
        content = content.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small("下載的檔案會被永久刪除，無法復原").style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    frame(
        "移除 torrent",
        content.into(),
        vec![
            secondary_button("取消", Some(Message::CloseDialog)),
            primary_button(if delete_files { "移除並刪除檔案" } else { "移除" }, Some(Message::DialogSubmit)),
        ],
    )
}

// ───────────────────────────── 設定 ─────────────────────────────

/// 分段選擇：選取中的選項有勾號＋accent 淡底（不只靠顏色）。
fn segment<'a>(options: Vec<(&'a str, bool, Message)>) -> Element<'a, Message> {
    let mut line: Row<'a, Message> = row![].spacing(size::SPACE_1);
    for (caption, selected, message) in options {
        let mark: Element<'a, Message> = if selected {
            icon(Icon::Check, size::ICON_SMALL, IconTone::Accent).into()
        } else {
            space().width(Length::Fixed(size::ICON_SMALL)).into()
        };
        line = line.push(
            button(row![mark, body(caption)].spacing(size::SPACE_1).align_y(Alignment::Center).height(Length::Fill))
                .height(Length::Fixed(size::CONTROL_HEIGHT))
                .padding([0.0, size::SPACE_2])
                .style(theme::sidebar_item(selected))
                .on_press(message),
        );
    }
    line.into()
}

fn settings<'a>(app: &'a App, form: &'a SettingsForm) -> Element<'a, Message> {
    let s = app.settings;
    let mut content: Col<'a, Message> = column![
        labeled(
            "主題",
            segment(vec![
                ("跟隨系統", s.theme == ThemePref::System, Message::SetTheme(ThemePref::System)),
                ("淺色", s.theme == ThemePref::Light, Message::SetTheme(ThemePref::Light)),
                ("深色", s.theme == ThemePref::Dark, Message::SetTheme(ThemePref::Dark)),
            ]),
        ),
        labeled(
            "大小與速度的單位",
            segment(vec![
                ("二進位（KiB、MiB）", s.units == UnitSystem::Binary, Message::SetUnits(UnitSystem::Binary)),
                ("十進位（KB、MB）", s.units == UnitSystem::Decimal, Message::SetUnits(UnitSystem::Decimal)),
            ]),
        ),
        check("減少動態效果（狀態改變時不淡入，直接切換）", s.reduce_motion, Message::SetReduceMotion),
    ]
    .spacing(size::SPACE_4);

    if let Some(queue) = &form.queue {
        // 對照 qBittorrent 的「選項 → BitTorrent → Torrent 佇列」。
        let limit = |name: &'a str, value: &'a str, which: QueueLimit| -> Element<'a, Message> {
            let mut field = text_input("-1", value)
                .on_submit(Message::DialogSubmit)
                .font(theme::FONT_MONO)
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .width(Length::Fixed(88.0))
                .style(theme::text_field);
            if queue.enabled {
                field = field.on_input(move |text| Message::SettingsQueueLimit(which, text));
            }
            labeled(name, field.into())
        };
        content = content.push(
            column![
                small("佇列").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
                check("啟用 torrent 佇列", queue.enabled, Message::SettingsQueueEnabled),
                row![
                    limit("同時下載", &queue.max_downloads, QueueLimit::Downloads),
                    limit("同時上傳", &queue.max_uploads, QueueLimit::Uploads),
                    limit("同時執行", &queue.max_active, QueueLimit::Active),
                ]
                .spacing(size::SPACE_3),
                note("-1 表示不限制。「強制開始」的 torrent 不受佇列限制，也不算在上限裡。"),
            ]
            .spacing(size::SPACE_2),
        );
    }
    if let Some(protocol) = form.peer_protocol {
        // 對照 qBittorrent 的「選項 → 連線 → 對等連線協定」。
        content = content.push(labeled(
            "和 peer 連線用的協定",
            column![
                segment(vec![
                    (PeerProtocol::TcpOnly.label(), protocol == PeerProtocol::TcpOnly, Message::SettingsPeerProtocol(PeerProtocol::TcpOnly)),
                    (
                        PeerProtocol::TcpAndUtp.label(),
                        protocol == PeerProtocol::TcpAndUtp,
                        Message::SettingsPeerProtocol(PeerProtocol::TcpAndUtp),
                    ),
                ]),
                note("目前引擎的 μTP 還是實驗性的，可能讓速率不穩，所以預設只用 TCP。變更後要重新啟動 qbt-rs 才會生效。"),
            ]
            .spacing(size::SPACE_1)
            .into(),
        ));
    }
    if let Some(mode) = form.encryption {
        // 對照 qBittorrent 的「選項 → BitTorrent → 加密模式」。
        content = content.push(labeled(
            "協定加密",
            column![
                segment(
                    EncryptionMode::ALL
                        .into_iter()
                        .map(|m| (m.label(), mode == m, Message::SettingsEncryption(m)))
                        .collect()
                ),
                note("「允許加密」會先試加密連線，對方不支援就改用一般連線；「要求加密」只和支援加密的使用者連線，可以找到的使用者會比較少。變更後要重新啟動 qbt-rs 才會生效。"),
            ]
            .spacing(size::SPACE_1)
            .into(),
        ));
    }
    content = content.push(note("速度、BitTorrent 等其他引擎設定之後提供。"));

    frame(
        "設定",
        content.into(),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("完成", Some(Message::DialogSubmit))],
    )
}

// ───────────────────────────── 關於 ─────────────────────────────

fn about(app: &App) -> Element<'_, Message> {
    frame(
        "關於 qbt-rs",
        column![
            body(format!("qbt-rs {}", env!("CARGO_PKG_VERSION"))),
            note("Rust + iced 的 qBittorrent 風格 BT 客戶端"),
            small(format!("引擎：{}", app.backend.name())),
            small("授權：GPL-3.0-or-later"),
            note("介面與功能參考 qBittorrent（GPLv2+）；引擎是 librqbit（Apache-2.0）的 fork。"),
            note("字型：Noto Sans TC、JetBrains Mono（SIL OFL 1.1）。圖示：Lucide（ISC）。"),
        ]
        .spacing(size::SPACE_2)
        .into(),
        vec![primary_button("關閉", Some(Message::CloseDialog))],
    )
}
