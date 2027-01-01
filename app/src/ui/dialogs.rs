// qbt-rs — 對話框：新增 torrent、確認移除、單行輸入、設定、關於
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 所有對話框都可以用 Esc 或「取消」關閉，Enter 送出。
// 錯誤訊息不在對話框裡另外顯示：送出失敗時 App 保留對話框與輸入內容，訊息出現在狀態列上方的訊息列。

use std::collections::BTreeSet;

use iced::widget::{button, checkbox, column, container, row, scrollable, space, text_input, Column as Col, Row};
use iced::{Alignment, Element, Length};

use crate::app::pickers::{Pick, PickWhat, IP_FILTER_FILES, PEM_FILES};
use crate::app::{
    AddForm, App, Dialog, LimitChoice, Message, PreviewState, QueueLimit, RssMessage, RssSettingChange, SettingsForm,
    SettingsMessage, SettingsPage, ShareLimitKind, ShareLimitsForm, ThemePref, DIALOG_INPUT_ID,
};
use crate::app::{CategoryPathsChange, CategoryPathsForm, DownloadPathMode};
use crate::backend::category_paths::AutoManagement;
use crate::backend::{ContentLayout, EncryptionMode, PeerProtocol, StopCondition, TorrentPreview};
use crate::format::{self, UnitSystem};
use crate::model::share_limits::{parent_category, ShareLimitAction, ShareLimits, ShareLimitsMode};
use crate::model::{FileColumn, FileSort, StatusGroup, TorrentId};
use crate::rss::session::relative_name;
use crate::theme::{self, size, IconTone};

use super::focusable::{focusable, group, multiline, Kind};
use super::icons::{icon, Icon};
use super::widgets::{
    body, ellipsize, file_header_cell, heading, icon_button, label, note, number, primary_button, secondary_button,
    small, small_number, tip, vline,
};

/// 對話框；「瀏覽…」沒有結果時，原因接在底下。
pub fn view_with_pick_error<'a>(app: &'a App, dialog: &'a Dialog) -> Element<'a, Message> {
    let view = view(app, dialog);
    let Some(why) = &app.pick_error else { return view };
    let error = container(
        row![
            icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
            small(why.as_str()).style(theme::status_text(StatusGroup::Error)),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([size::SPACE_2, size::SPACE_4])
    .max_width(ADD_DIALOG_WIDTH)
    .style(theme::dialog);
    column![view, error].spacing(size::SPACE_2).align_x(Alignment::Center).into()
}

pub fn view<'a>(app: &'a App, dialog: &'a Dialog) -> Element<'a, Message> {
    match dialog {
        Dialog::AddLink(form) => add(app, form, true),
        Dialog::AddFile(form) => add(app, form, false),
        Dialog::ConfirmRemove { ids, delete_files } => {
            let names: Vec<&str> = ids.iter().filter_map(|id| app.torrent(id)).map(|t| t.name.as_str()).collect();
            confirm_remove(names, *delete_files)
        }
        Dialog::Prompt { kind, value, .. } => frame(
            kind.title(),
            {
                let mut col = column![note(kind.hint()), prompt_field(*kind, value)].spacing(size::SPACE_2);
                if *kind == crate::app::PromptKind::RssMove {
                    // 可以選的資料夾（一行一個）。
                    let folders = app.rss.folders();
                    let list = if folders.is_empty() { "目前沒有資料夾，只能放在最上層".to_string() } else { format!("現有的資料夾：{}", folders.join("、")) };
                    col = col.push(note(list));
                }
                col.into()
            },
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
        ),
        Dialog::ConfirmRssRemove { path } => confirm_rss_remove(app, path),
        Dialog::AddTrackers { text, list_url, downloading, .. } => frame(
            "新增 tracker",
            column![
                label("要新增的 tracker（一行一個；用空行分隔層級）"),
                multiline(&text.0, iced::widget::text_editor(&text.0)
                    .id(iced::widget::Id::new(DIALOG_INPUT_ID))
                    .placeholder("udp://tracker.example.org:6969/announce")
                    .on_action(Message::AddTrackersText)
                    .font(theme::FONT_MONO)
                    .size(size::TEXT_TABLE)
                    .padding([size::SPACE_1, size::SPACE_2])
                    .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
                    .style(theme::text_area)),
                labeled(
                    "從網址下載 tracker 清單（µTorrent 相容格式）",
                    row![
                        input("https://example.org/trackers.txt", list_url, Message::AddTrackersListUrl, false),
                        secondary_button(
                            if *downloading { "下載中…" } else { "下載清單" },
                            (!*downloading && !list_url.trim().is_empty()).then_some(Message::AddTrackersDownload),
                        ),
                    ]
                    .spacing(size::SPACE_2)
                    .align_y(Alignment::Center)
                    .into(),
                ),
                note("支援 http://、https://、udp://。新增的排在現有的層級之後；同一層一次只用一個，失敗時換下一個。已經在清單裡的不會重複加入。"),
            ]
            .spacing(size::SPACE_2)
            .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("新增", Some(Message::DialogSubmit))],
        ),
        Dialog::EditTracker { value, .. } => frame(
            "編輯 tracker",
            column![labeled("Tracker 網址", input("udp://tracker.example.org:6969/announce", value, Message::EditTrackerValue, true))]
                .spacing(size::SPACE_2)
                .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
        ),
        Dialog::ConfirmBanPeers { ips } => frame(
            "永久封鎖使用者",
            column![
                body(if ips.len() == 1 {
                    format!("確定要永久封鎖 {} 嗎？", ips[0])
                } else {
                    format!("確定要永久封鎖選取的 {} 個 IP 嗎？", ips.len())
                }),
                note("已經連上的會馬上斷線，之後也不會再連線（所有 torrent 都適用）。要解除封鎖，請到「設定 → 連線 → 手動封鎖的 IP 位址」刪除。"),
            ]
            .spacing(size::SPACE_2)
            .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("封鎖", Some(Message::DialogSubmit))],
        ),
        Dialog::AddPeers { text, .. } => frame(
            "新增使用者",
            column![
                label("要新增的使用者（一行一個）"),
                multiline(&text.0, iced::widget::text_editor(&text.0)
                    .id(iced::widget::Id::new(DIALOG_INPUT_ID))
                    .placeholder("192.0.2.1:6881")
                    .on_action(Message::AddPeersText)
                    .font(theme::FONT_MONO)
                    .size(size::TEXT_TABLE)
                    .padding([size::SPACE_1, size::SPACE_2])
                    .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
                    .style(theme::text_area)),
                note("格式：IPv4:連接埠，或 [IPv6]:連接埠。"),
            ]
            .spacing(size::SPACE_2)
            .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("新增", Some(Message::DialogSubmit))],
        ),
        Dialog::RssDownloader(editor) => super::rss_rules::view(app, editor),
        Dialog::SearchSources(d) => super::search_sources::view(app, d),
        Dialog::Creator(form) => super::creator::view(app, form),
        Dialog::RssFeedOptions { url, interval, .. } => {
            let default_min = app.rss.settings.refresh_interval_min;
            frame(
                "Feed 選項",
                column![
                    labeled("網址", input("https://example.com/rss", url, Message::RssFeedOptionsUrl, true)),
                    labeled(
                        "更新間隔（秒）",
                        input("0", interval, Message::RssFeedOptionsInterval, false),
                    ),
                    note(format!("0 表示使用設定裡的預設間隔（目前是 {default_min} 分鐘）。")),
                ]
                .spacing(size::SPACE_3)
                .into(),
                vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
            )
        }
        Dialog::Settings(form) => settings(app, form),
        Dialog::ShareLimits { ids, form } => share_limits_dialog(app, ids, form),
        Dialog::TorrentOptions(form) => torrent_options_dialog(app, form),
        Dialog::Category { name, editing, paths, form } => category_dialog(app, name, *editing, paths, form),
        Dialog::ConfirmAutoManaged { ids } => confirm_auto_managed(app, ids),
        Dialog::About => about(app),
        Dialog::Statistics => statistics(app),
        Dialog::AutoActionConfirm { action, remaining, dont_show_again, .. } => auto_action_confirm(*action, *remaining, *dont_show_again),
        Dialog::LockPassword { password, then_lock, show } => lock_password_dialog(password, *then_lock, *show),
        Dialog::ClearLockPassword => frame(
            "清除鎖定密碼",
            body("確定要清除介面鎖定密碼嗎？清除後「鎖定 qbt-rs」會先要求設定新的密碼。").into(),
            // 同 qBittorrent：預設按鈕是「取消」（Enter 也是取消）。
            vec![secondary_button("清除密碼", Some(Message::ClearLockPassword)), primary_button("取消", Some(Message::CloseDialog))],
        ),
        Dialog::MergeTrackers(duplicate) => merge_trackers_dialog(duplicate),
        // qBittorrent `recheckSelectedTorrents`：「確定要重新檢查選取的 torrent 嗎？」，預設按鈕是「是」。
        Dialog::ConfirmRecheck { ids } => frame(
            "確認重新檢查",
            column![
                body(if ids.len() == 1 {
                    let name = app.torrent(&ids[0]).map(|t| t.name.as_str()).unwrap_or("這個 torrent");
                    format!("確定要重新檢查「{name}」嗎？")
                } else {
                    format!("確定要重新檢查選取的 {} 個 torrent 嗎？", ids.len())
                }),
                note("會重新計算每個檔案的雜湊值，檔案大時要花一些時間；檢查期間暫停上傳與下載。要跳過這個確認，請到「設定 → 進階」關閉。"),
            ]
            .spacing(size::SPACE_2)
            .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("重新檢查", Some(Message::DialogSubmit))],
        ),
        // qBittorrent `confirmRemoveAllTagsForSelection`：「要移除選取的 torrent 的所有標籤嗎？」。
        Dialog::ConfirmRemoveAllTags { ids, tags } => frame(
            "移除所有標籤",
            column![
                body(if ids.len() == 1 {
                    "要移除這個 torrent 的所有標籤嗎？".to_string()
                } else {
                    format!("要移除選取的 {} 個 torrent 的所有標籤嗎？", ids.len())
                }),
                note(format!("會移除：{}。標籤本身仍然保留在側欄。", tags.join("、"))),
            ]
            .spacing(size::SPACE_2)
            .into(),
            vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("移除", Some(Message::DialogSubmit))],
        ),
    }
}

/// 「進階」頁（對照 qBittorrent `AdvancedSettings`：只放 qbt-rs 做得到的項目）。
fn advanced_page<'a>(form: &'a SettingsForm) -> Col<'a, Message> {
    use crate::app::{AdvancedChange as A, DownloadsChange as D};
    let a = &form.advanced;
    let mut torrents = column![section_title("Torrent")].spacing(size::SPACE_2);
    match &form.downloads {
        Some(d) => {
            torrents = torrents
                .push(check("完成時重新檢查 torrent", d.recheck_on_completion, |v| {
                    Message::Settings(SettingsMessage::Downloads(D::RecheckOnCompletion(v)))
                }))
                .push(note("下載完成後再檢查一次所有檔案，確認資料正確才開始做種；只會檢查一次。"))
                .push(labeled(
                    ".torrent 檔大小上限（MiB）",
                    number_field(&d.size_limit, |v| Message::Settings(SettingsMessage::Downloads(D::SizeLimit(v)))),
                ))
                .push(note("本機檔案、監視的資料夾與網址下載的 .torrent 檔超過這個大小就不加入（預設 100 MiB）。"));
        }
        None => torrents = torrents.push(note("目前的引擎不支援這些設定。")),
    }
    let trackers = form.downloads.as_ref().map(|d| {
        column![
            section_title("Tracker"),
            check("向所有層級宣告", d.announce_all_tiers, |v| {
                Message::Settings(SettingsMessage::Downloads(D::AnnounceAllTiers(v)))
            }),
            check("向同一層的所有 tracker 宣告", d.announce_all_trackers, |v| {
                Message::Settings(SettingsMessage::Downloads(D::AnnounceAllTrackers(v)))
            }),
            note("預設每一層使用一個 tracker，失敗時換同一層的下一個。改了之後從下次宣告開始生效。私人 torrent 不受影響，一次只用一個。"),
        ]
        .spacing(size::SPACE_2)
    });
    let confirms = column![
        section_title("確認"),
        check("重新檢查 torrent 前先確認", a.confirm_recheck, |v| Message::Settings(
            SettingsMessage::Advanced(A::ConfirmRecheck(v))
        )),
        check("移除所有標籤前先確認", a.confirm_remove_all_tags, |v| Message::Settings(
            SettingsMessage::Advanced(A::ConfirmRemoveAllTags(v))
        )),
    ]
    .spacing(size::SPACE_2);
    let instance = column![
        section_title("介面"),
        labeled(
            "自訂應用程式執行個體名稱",
            input(
                "（不顯示）",
                &a.instance_name,
                |v| Message::Settings(SettingsMessage::Advanced(A::InstanceName(v))),
                false
            ),
        ),
        note("會接在視窗標題後面，方便分辨同時開著的多個 qbt-rs。"),
    ]
    .spacing(size::SPACE_2);
    let network = column![
        section_title("網路"),
        // 對照 qBittorrent「選項 → 進階 → 解析 peer 的國家」（預設關閉）。
        check("解析 peer 的國家／地區", form.resolve_countries, |v| Message::Settings(SettingsMessage::ResolveCountries(v))),
        note("開啟後會從 DB-IP（db-ip.com）下載免費的 IP 地理位置資料庫，之後每個月自動更新；「使用者」分頁會多一欄國家／地區。"),
    ]
    .spacing(size::SPACE_2);
    column![torrents].push(trackers).push(confirms).push(instance).push(network).spacing(size::SPACE_4)
}

/// 「Torrent 已經存在」（qBittorrent `GUIAddTorrentManager`）：問要不要合併新來源的 tracker；
/// 私人 torrent 只告知不能合併。預設按鈕（主要按鈕、Enter）跟著「合併 tracker」設定。
fn merge_trackers_dialog(duplicate: &crate::backend::DuplicateTorrent) -> Element<'_, Message> {
    if duplicate.private {
        return frame(
            "Torrent 已經存在",
            body(format!("「{}」已經在清單裡了。它是私人 torrent，不能合併新來源的 tracker。", duplicate.name)).into(),
            vec![primary_button("確定", Some(Message::CloseDialog))],
        );
    }
    let text = format!("「{}」已經在清單裡了。要把新來源的 tracker 合併到清單裡的這一個嗎？", duplicate.name);
    let (yes, no) = (Some(Message::MergeTrackersAnswer(true)), Some(Message::MergeTrackersAnswer(false)));
    let buttons = if duplicate.merge_default {
        vec![secondary_button("否", no), primary_button("是", yes)]
    } else {
        vec![secondary_button("是", yes), primary_button("否", no)]
    };
    frame("Torrent 已經存在", body(text).into(), buttons)
}

/// 設定介面鎖定密碼（qBittorrent `defineUILockPassword`）。
fn lock_password_dialog(password: &str, then_lock: bool, show: bool) -> Element<'_, Message> {
    let field = text_input("", password)
        .id(DIALOG_INPUT_ID)
        .on_input(Message::LockPasswordInput)
        .on_submit(Message::DialogSubmit)
        .secure(!show)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    let explain = if then_lock {
        "還沒有鎖定密碼：設定好之後會馬上鎖定。"
    } else {
        "之後用「檢視 → 鎖定 qbt-rs」（Ctrl+L）鎖定介面時，要輸入這個密碼才能解鎖。"
    };
    let mut content = column![body(explain), labeled("密碼", field.into())].spacing(size::SPACE_2);
    // 打了字但太短：在輸入框底下說明（同按「設定」時的檢查）。
    let min = crate::password::MIN_LOCK_PASSWORD_CHARS;
    if !password.is_empty() && password.chars().count() < min {
        content = content.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small(format!("密碼至少要 {min} 個字元")).style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    }
    frame(
        "介面鎖定密碼",
        column![
            content,
            check("顯示密碼", show, Message::ShowLockPassword),
            note(format!(
                "至少 {} 個字元。密碼只存雜湊值（PBKDF2，同 qBittorrent），忘記時要清除設定檔裡的密碼。",
                crate::password::MIN_LOCK_PASSWORD_CHARS
            )),
        ]
        .spacing(size::SPACE_2)
        .into(),
        vec![
            secondary_button("取消", Some(Message::CloseDialog)),
            primary_button(if then_lock { "設定並鎖定" } else { "設定" }, Some(Message::DialogSubmit)),
        ],
    )
}

/// 對話框外框：標題列（標題＋關閉按鈕）、內容、右下角按鈕列。
fn frame<'a>(
    title: &'a str,
    content: Element<'a, Message>,
    buttons: Vec<Element<'a, Message>>,
) -> Element<'a, Message> {
    frame_sized(title, content, buttons, size::DIALOG_WIDTH)
}

/// 同 `frame`，但可以指定寬度（新增對話框要放檔案清單，比較寬）。
pub(super) fn frame_sized<'a>(
    title: &'a str,
    content: Element<'a, Message>,
    buttons: Vec<Element<'a, Message>>,
    width: f32,
) -> Element<'a, Message> {
    let header =
        row![heading(title).width(Length::Fill), icon_button(Icon::Close, "關閉（Esc）", Some(Message::CloseDialog))]
            .align_y(Alignment::Center);
    let actions = Row::with_children(buttons).spacing(size::SPACE_2);
    container(column![header, content, row![space().width(Length::Fill), actions]].spacing(size::SPACE_4))
        .width(Length::Fixed(width))
        .padding(size::SPACE_6)
        .style(theme::dialog)
        .into()
}

/// 只有一個欄位的對話框；要輸入資料夾的有「瀏覽…」。
fn prompt_field(kind: crate::app::PromptKind, value: &str) -> Element<'_, Message> {
    use crate::app::PromptKind;
    let field = input("", value, Message::DialogValue, true);
    let title = match kind {
        PromptKind::Move => "選擇新的儲存位置",
        PromptKind::ExportTorrent => "選擇存放 .torrent 檔的資料夾",
        _ => return field,
    };
    browse(field, true, Pick::new(title, PickWhat::Folder, value, Message::DialogValue))
}

/// 很高的內容最多多高：視窗矮的時候縮小，底下的按鈕才看得到。
pub(super) fn content_height(app: &App, max: f32) -> f32 {
    /// 對話框的標題、按鈕列、間距與內距。
    const AROUND: f32 = size::TOOLBAR_BUTTON + size::CONTROL_HEIGHT + size::SPACE_4 * 2.0 + size::SPACE_6 * 2.0;
    max.min(app.window_size.height - AROUND).max(size::ROW_HEIGHT * 4.0)
}

/// 很高的對話框內容：高度有上限、可以捲動，視窗矮的時候也看得到底下的按鈕。
fn tall_content<'a>(app: &App, content: Element<'a, Message>) -> Element<'a, Message> {
    // 右邊留給捲軸，不然會壓到欄位和按鈕。
    let content =
        container(content).padding(iced::Padding { left: size::SPACE_1, right: size::SPACE_4, ..iced::Padding::ZERO });
    container(scrollable(content).height(Length::Shrink).style(theme::scrollbar))
        .max_height(content_height(app, SETTINGS_MAX_HEIGHT))
        .into()
}

/// 欄位名稱＋輸入框。`first` 的輸入框開啟時自動取得焦點。
fn input<'a>(
    placeholder: &'a str,
    value: &'a str,
    on_input: fn(String) -> Message,
    first: bool,
) -> Element<'a, Message> {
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

/// 路徑欄位：輸入框＋「瀏覽…」。`enabled` 是 false 時按鈕也停用。
pub(super) fn browse<'a>(field: impl Into<Element<'a, Message>>, enabled: bool, pick: Pick) -> Element<'a, Message> {
    row![container(field).width(Length::Fill), secondary_button("瀏覽…", enabled.then_some(Message::Pick(pick)))]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .into()
}

pub(super) fn labeled<'a>(name: &'a str, field: Element<'a, Message>) -> Element<'a, Message> {
    column![small(name).style(theme::text_secondary), field].spacing(size::SPACE_1).into()
}

/// 核取方塊；`on_toggle` 是 `None` 時停用。
pub(super) fn check_box<'a>(
    caption: &'a str,
    checked: bool,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
) -> Element<'a, Message> {
    let enabled = on_toggle.is_some();
    let face = checkbox(checked)
        .label(caption)
        .on_toggle_maybe(on_toggle)
        .size(size::ICON)
        .text_size(size::TEXT_BODY)
        .font(theme::FONT_UI)
        .spacing(size::SPACE_2)
        .style(theme::check);
    focusable(face, Kind::Check).checked(checked).enabled(enabled).into()
}

/// 同 `check_box`，文字是自己擁有的（例如加上「（不一致）」）。
fn check_box_owned(
    caption: String,
    checked: bool,
    on_toggle: Option<Box<dyn Fn(bool) -> Message>>,
) -> Element<'static, Message> {
    let enabled = on_toggle.is_some();
    let face = checkbox(checked)
        .label(caption)
        .on_toggle_maybe(on_toggle)
        .size(size::ICON)
        .text_size(size::TEXT_BODY)
        .font(theme::FONT_UI)
        .spacing(size::SPACE_2)
        .style(theme::check);
    focusable(face, Kind::Check).checked(checked).enabled(enabled).into()
}

fn check<'a>(caption: &'a str, checked: bool, on_toggle: fn(bool) -> Message) -> Element<'a, Message> {
    let face = checkbox(checked)
        .label(caption)
        .on_toggle(on_toggle)
        .size(size::ICON)
        .text_size(size::TEXT_BODY)
        .font(theme::FONT_UI)
        .spacing(size::SPACE_2)
        .style(theme::check);
    focusable(face, Kind::Check).checked(checked).into()
}

// ───────────────────────────── 新增 torrent ─────────────────────────────

/// 新增對話框的寬度：要放檔案清單（路徑＋大小）。
const ADD_DIALOG_WIDTH: f32 = 640.0;
/// 檔案清單最多佔多高，超過就捲動。
const FILE_LIST_MAX_HEIGHT: f32 = 240.0;

fn add<'a>(app: &'a App, form: &'a AddForm, link: bool) -> Element<'a, Message> {
    let units = app.settings.units;
    let example = crate::platform::example_path("下載/example.torrent");
    let (title, source_name, placeholder) = if link {
        ("新增 torrent 連結", "磁力連結或 .torrent 網址", "magnet:?xt=urn:btih:…")
    } else {
        ("新增 torrent 檔案", ".torrent 檔案的路徑", &*example)
    };
    let has_source = !form.source.trim().is_empty();
    let nothing_selected = matches!(&form.preview, PreviewState::Ready { selected, .. } if selected.is_empty());
    let can_submit = has_source && !nothing_selected && form.preview != PreviewState::Loading;

    // 來源欄按 Enter 是讀取檔案清單（同 qBittorrent 先看內容再決定），按「新增」才加入。
    let source = text_input(placeholder, &form.source)
        .id(DIALOG_INPUT_ID)
        .on_input(Message::DialogSource)
        .on_submit(Message::AddLoadFiles)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);

    frame_sized(
        title,
        column![
            labeled(
                source_name,
                if link {
                    source.into()
                } else {
                    let pick =
                        Pick::new("選擇 torrent 檔案", PickWhat::TorrentFiles, &form.source, Message::DialogSource);
                    browse(source, true, pick.and_then(Message::AddLoadFiles))
                }
            ),
            files_section(form, has_source, app.add_file_sort, units),
            labeled(
                "Torrent 管理",
                segment(vec![
                    ("手動", !form.auto_managed, Message::DialogAutoManaged(false)),
                    ("自動（路徑由分類決定）", form.auto_managed, Message::DialogAutoManaged(true)),
                ]),
            ),
            row![
                container(labeled("儲存到", add_save_path(app, form))).width(Length::FillPortion(2)),
                container(labeled("分類", input("不分類", &form.category, Message::DialogCategory, false)))
                    .width(Length::FillPortion(1)),
            ]
            .spacing(size::SPACE_3),
            row![
                container(labeled(
                    "內容配置",
                    choice(ContentLayout::ALL.to_vec(), form.content_layout, Message::DialogContentLayout, true),
                ))
                .width(Length::FillPortion(1)),
                container(labeled(
                    "停止條件",
                    // 同 qBittorrent：有 metadata 的（.torrent 檔）沒有「收到 metadata 時」；不開始時停用。
                    choice(
                        StopCondition::ALL
                            .into_iter()
                            .filter(|c| link || *c != StopCondition::MetadataReceived)
                            .collect(),
                        form.stop_condition,
                        Message::DialogStopCondition,
                        form.start,
                    ),
                ))
                .width(Length::FillPortion(1)),
            ]
            .spacing(size::SPACE_3),
            check("加入後立即開始", form.start, Message::DialogStart),
            note(content_layout_hint(form.content_layout)),
        ]
        .spacing(size::SPACE_3)
        .into(),
        vec![
            secondary_button("取消", Some(Message::CloseDialog)),
            primary_button("新增", can_submit.then_some(Message::DialogSubmit)),
        ],
        ADD_DIALOG_WIDTH,
    )
}

/// 新增對話框的「儲存到」：自動管理時顯示分類決定的路徑，不能改。
fn add_save_path<'a>(app: &'a App, form: &'a AddForm) -> Element<'a, Message> {
    if let Some(rules) = app.backend.path_rules().filter(|_| form.auto_managed) {
        let path = rules.save_path(form.category.trim().trim_matches('/')).display().to_string();
        return browse(locked_field(&path), false, Pick::new("", PickWhat::Folder, "", Message::DialogSavePath));
    }
    browse(
        input("預設下載資料夾", &form.save_path, Message::DialogSavePath, false),
        true,
        Pick::new("選擇儲存的資料夾", PickWhat::Folder, &form.save_path, Message::DialogSavePath),
    )
}

/// 只顯示、不能改的輸入框。
fn locked_field<'a>(value: &str) -> Element<'a, Message> {
    text_input("", value)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field)
        .into()
}

/// 開啟自動管理前確認（qBittorrent `TransferListWidget::setSelectedAutoTMMEnabled`），並說明會搬到哪裡。
fn confirm_auto_managed<'a>(app: &'a App, ids: &[TorrentId]) -> Element<'a, Message> {
    let rules = app.backend.path_rules();
    let mut content =
        column![body("自動管理的 torrent 由分類決定儲存路徑，之後換分類也會跟著搬。")].spacing(size::SPACE_2);
    let moving: Vec<_> = ids
        .iter()
        .filter_map(|id| app.torrent(id))
        .filter(|t| !t.auto_managed)
        .filter_map(|t| {
            let target = rules.as_ref()?.save_path(&t.category);
            (target != std::path::Path::new(&t.save_path)).then_some((t, target))
        })
        .collect();
    content = match moving.as_slice() {
        [] => content.push(note("這些 torrent 已經在分類決定的位置，檔案不用搬。")),
        [(t, target)] => content
            .push(body(format!("「{}」會搬到：", t.name)))
            .push(body(target.display().to_string()).font(theme::FONT_UI_MEDIUM)),
        many => content.push(body(format!("有 {} 個 torrent 的檔案會搬到各自分類的位置。", many.len()))),
    };
    frame(
        "開啟自動 torrent 管理",
        content.into(),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("開啟", Some(Message::DialogSubmit))],
    )
}

/// 提醒：圖示＋文字。
fn warning_note<'a>(text: impl Into<String>) -> Element<'a, Message> {
    row![
        icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Stalled)),
        small(text.into()).style(theme::status_text(StatusGroup::Stalled)),
    ]
    .spacing(size::SPACE_1)
    .align_y(Alignment::Center)
    .into()
}

/// 「要下載的檔案」區塊：依讀取狀態顯示按鈕、讀取中、錯誤或勾選清單。
fn files_section(form: &AddForm, has_source: bool, sort: FileSort, units: UnitSystem) -> Element<'_, Message> {
    let body: Element<'_, Message> = match &form.preview {
        PreviewState::NotLoaded => column![
            row![secondary_button("讀取檔案清單", has_source.then_some(Message::AddLoadFiles))],
            note("讀取後可以勾選要下載哪些檔案；不讀取的話會下載全部檔案。在上面的欄位按 Enter 也會讀取。"),
        ]
        .spacing(size::SPACE_1)
        .into(),
        PreviewState::Loading => row![
            icon(Icon::Hourglass, size::ICON_SMALL, IconTone::Secondary),
            note("正在讀取檔案清單…磁力連結要先從網路取得 torrent 的資訊，可能要一點時間。"),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .into(),
        PreviewState::Failed(message) => column![
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small(message.as_str()).style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
            row![secondary_button("重試", Some(Message::AddLoadFiles))],
        ]
        .spacing(size::SPACE_2)
        .into(),
        PreviewState::Ready { preview, selected } => file_list(preview, selected, sort, units),
    };
    labeled("要下載的檔案", body)
}

/// 檔案清單「大小」欄的寬度。
const FILE_SIZE_WIDTH: f32 = 96.0;

fn file_list<'a>(
    preview: &'a TorrentPreview,
    selected: &'a BTreeSet<usize>,
    sort: FileSort,
    units: UnitSystem,
) -> Element<'a, Message> {
    let chosen: u64 = preview.files.iter().filter(|f| selected.contains(&f.index)).map(|f| f.size).sum();
    let summary = format!(
        "已勾選 {}／{} 個檔案，共 {}／{}",
        selected.len(),
        preview.files.len(),
        format::format_size(Some(chosen), units),
        format::format_size(Some(preview.total_size()), units),
    );
    let all = selected.len() == preview.files.len();
    // 一個都沒勾時用錯誤色提醒（「新增」按鈕也會停用）。
    let summary = small(summary).width(Length::Fill);
    let summary = if selected.is_empty() {
        summary.style(theme::status_text(StatusGroup::Error))
    } else {
        summary.style(theme::text_secondary)
    };
    let header = row![
        summary,
        secondary_button("全選", (!all).then_some(Message::AddSelectAll(true))),
        secondary_button("全不選", (!selected.is_empty()).then_some(Message::AddSelectAll(false))),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center);

    // 路徑欄可用寬度：對話框寬度扣掉內距、核取方塊、大小欄與捲軸。
    let path_width =
        ADD_DIALOG_WIDTH - size::SPACE_6 * 2.0 - size::ICON - size::SPACE_2 * 3.0 - FILE_SIZE_WIDTH - size::SCROLLBAR;
    let mut rows: Col<'a, Message> = column![].spacing(2.0);
    for file in &preview.files {
        let index = file.index;
        let (shown, cut) = ellipsize(&file.path, path_width, size::TEXT_TABLE, false);
        let name: Element<'a, Message> = if cut {
            tip(label(shown.into_owned()), file.path.as_str(), iced::widget::tooltip::Position::FollowCursor)
        } else {
            label(shown.into_owned()).into()
        };
        rows = rows.push(
            row![
                focusable(
                    checkbox(selected.contains(&index))
                        .on_toggle(move |_| Message::AddToggleFile(index))
                        .size(size::ICON_SMALL)
                        .style(theme::check),
                    Kind::Check,
                )
                .checked(selected.contains(&index))
                .name(file.path.as_str()),
                container(name).width(Length::Fill),
                container(small_number(format::format_size(Some(file.size), units)))
                    .width(Length::Fixed(FILE_SIZE_WIDTH))
                    .align_x(Alignment::End),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fixed(size::ROW_HEIGHT - 4.0)),
        );
    }
    let list = container(
        scrollable(group(rows).padding([size::SPACE_1, size::SPACE_2]))
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
            ))
            .style(theme::scrollbar),
    )
    .max_height(FILE_LIST_MAX_HEIGHT)
    .style(theme::surface(theme::Surface::List));

    // 點表頭排序；文字對齊下面的名稱與大小。
    let sort_by = |column, width| file_header_cell(column, sort, width, size::SPACE_1, Message::AddSortFiles);
    let titles = row![
        space().width(Length::Fixed(size::ICON_SMALL)),
        sort_by(FileColumn::Name, Length::Fill),
        sort_by(FileColumn::Size, Length::Fixed(FILE_SIZE_WIDTH)),
    ]
    .spacing(size::SPACE_1);
    let titles = group(titles).padding([0.0, size::SPACE_2]).style(theme::surface(theme::Surface::Header));

    column![header, column![titles, list]].spacing(size::SPACE_2).into()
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

    let mut content: Col<'_, Message> =
        column![body(question), list, check("同時刪除硬碟上的檔案", delete_files, Message::DialogDeleteFiles)]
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
pub(super) fn segment<'a>(options: Vec<(&'a str, bool, Message)>) -> Element<'a, Message> {
    let mut line: Row<'a, Message> = row![].spacing(size::SPACE_1);
    for (caption, selected, message) in options {
        let mark: Element<'a, Message> = if selected {
            icon(Icon::Check, size::ICON_SMALL, IconTone::Accent).into()
        } else {
            space().width(Length::Fixed(size::ICON_SMALL)).into()
        };
        let face =
            button(row![mark, body(caption)].spacing(size::SPACE_1).align_y(Alignment::Center).height(Length::Fill))
                .height(Length::Fixed(size::CONTROL_HEIGHT))
                .padding([0.0, size::SPACE_2])
                .style(theme::sidebar_item(selected))
                .on_press(message);
        line = line.push(focusable(face, Kind::Button).selected(selected).radio(selected));
    }
    group(line).into()
}

/// 分享限制的一列：前面的選擇＋數值欄＋單位；數值不對時整列下面顯示說明。數值欄一直可以輸入，
/// 輸入後自動改成「設定為」，不用先去按選擇的按鈕。
fn share_line<'a>(form: &'a ShareLimitsForm, kind: ShareLimitKind, lead: Element<'a, Message>) -> Element<'a, Message> {
    let field = form.field(kind);
    let input = text_input(if kind == ShareLimitKind::Ratio { "1" } else { "1440" }, &field.value)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_MONO)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fixed(size::SHARE_VALUE_WIDTH))
        .style(theme::text_field)
        .on_input(move |text| Message::ShareLimitValue(kind, text));
    let unit = if kind == ShareLimitKind::Ratio { "" } else { "分鐘" };
    let line =
        row![lead, input, small(unit).style(theme::text_secondary)].spacing(size::SPACE_3).align_y(Alignment::Center);
    let mut col = column![line].spacing(size::SPACE_1);
    if let Some(error) = form.error(kind) {
        col = col.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small(error).style(theme::status_text(StatusGroup::Error))
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    }
    col.into()
}

fn share_kind_label(kind: ShareLimitKind) -> &'static str {
    match kind {
        ShareLimitKind::Ratio => "分享率",
        ShareLimitKind::SeedingTime => "做種時間",
        ShareLimitKind::InactiveTime => "不活動做種時間",
    }
}

/// 下拉選單；`enabled` 為 false 時改成停用的文字框（iced 的 pick_list 沒有停用狀態）。
fn choice<'a, T>(
    options: Vec<T>,
    selected: T,
    on_select: impl Fn(T) -> Message + 'a,
    enabled: bool,
) -> Element<'a, Message>
where
    T: ToString + PartialEq + Clone + 'a,
{
    if !enabled {
        return text_input("", &selected.to_string())
            .font(theme::FONT_UI)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .style(theme::text_field)
            .into();
    }
    let value = selected.to_string();
    let face = iced::widget::pick_list(options, Some(selected), on_select)
        .font(theme::FONT_UI)
        .text_size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fill)
        .style(theme::pick_list)
        .menu_style(theme::pick_list_menu);
    focusable(face, Kind::Choice).value(value).into()
}

fn action_pick<'a>(options: Vec<ShareLimitAction>, selected: ShareLimitAction) -> Element<'a, Message> {
    let value = selected.to_string();
    let face = iced::widget::pick_list(options, Some(selected), Message::ShareLimitAction)
        .font(theme::FONT_UI)
        .text_size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::pick_list)
        .menu_style(theme::pick_list_menu);
    focusable(face, Kind::Choice).value(value).into()
}

/// 設定頁的「做種限制」（qBittorrent「選項 → BitTorrent → 做種限制」）。
fn seeding_limits(form: &ShareLimitsForm) -> Element<'_, Message> {
    let line = |caption: &'static str, kind: ShareLimitKind| -> Element<'_, Message> {
        let checked = form.field(kind).choice == LimitChoice::Set;
        let lead = container(check_box(
            caption,
            checked,
            Some(Box::new(move |on| {
                Message::ShareLimitChoice(kind, if on { LimitChoice::Set } else { LimitChoice::Unlimited })
            })),
        ))
        .width(Length::Fixed(size::SEEDING_LIMIT_LABEL_WIDTH));
        share_line(form, kind, lead.into())
    };
    let mode = |m: ShareLimitsMode| {
        (
            if m == ShareLimitsMode::MatchAll { "以上全部" } else { "以上任一項" },
            form.mode == m,
            Message::ShareLimitMode(m),
        )
    };
    column![
        small("做種限制").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        line("分享率達到", ShareLimitKind::Ratio),
        line("做種時間總計達到", ShareLimitKind::SeedingTime),
        line("不活動做種時間達到", ShareLimitKind::InactiveTime),
        labeled("條件", segment(vec![mode(ShareLimitsMode::MatchAny), mode(ShareLimitsMode::MatchAll)])),
        labeled("然後", action_pick(ShareLimitAction::CHOICES.to_vec(), form.action)),
        note("只檢查已下載完的 torrent；「強制開始」的不受限制。超級做種只在擁有全部內容時有效。"),
    ]
    .spacing(size::SPACE_2)
    .into()
}

/// 「預設」實際用的值，寫成一句話（對話框底下的說明）。
fn defaults_note(source: &str, g: &ShareLimits) -> String {
    format!(
        "「預設」使用{source}：分享率 {}、做種時間 {}、不活動做種時間 {}、{}、{}。",
        crate::app::share_limits_describe_ratio(g.ratio),
        crate::app::share_limits_describe_minutes(g.seeding_minutes),
        crate::app::share_limits_describe_minutes(g.inactive_minutes),
        g.mode.label(),
        g.action.label(),
    )
}

/// 分享限制的各列（qBittorrent `TorrentShareLimitsWidget`）：每一項是預設／不限制／設定為，模式與
/// 動作多一個「預設」。個別 torrent 與分類的對話框共用。
fn share_limits_rows<'a>(form: &'a ShareLimitsForm) -> Col<'a, Message> {
    let line = |kind: ShareLimitKind| -> Element<'a, Message> {
        let choice = form.field(kind).choice;
        let option = |caption: &'a str, c: LimitChoice| (caption, choice == c, Message::ShareLimitChoice(kind, c));
        labeled(
            share_kind_label(kind),
            share_line(
                form,
                kind,
                segment(vec![
                    option("預設", LimitChoice::Default),
                    option("不限制", LimitChoice::Unlimited),
                    option("設定為", LimitChoice::Set),
                ]),
            ),
        )
    };
    let mode = |caption: &'a str, m: ShareLimitsMode| (caption, form.mode == m, Message::ShareLimitMode(m));
    let mut actions = vec![ShareLimitAction::Default];
    actions.extend(ShareLimitAction::CHOICES);
    column![
        line(ShareLimitKind::Ratio),
        line(ShareLimitKind::SeedingTime),
        line(ShareLimitKind::InactiveTime),
        labeled(
            "條件",
            segment(vec![
                mode("預設", ShareLimitsMode::Default),
                mode("符合任一項", ShareLimitsMode::MatchAny),
                mode("符合全部", ShareLimitsMode::MatchAll),
            ]),
        ),
        labeled("達到限制時", action_pick(actions, form.action)),
    ]
    .spacing(size::SPACE_3)
}

/// 個別 torrent 的「分享限制」。「預設」用 torrent 所在分類的設定（qBittorrent 的 Torrent 選項也是）。
fn share_limits_dialog<'a>(app: &'a App, ids: &'a [TorrentId], form: &'a ShareLimitsForm) -> Element<'a, Message> {
    let categories: BTreeSet<&str> = ids.iter().filter_map(|id| app.torrent(id)).map(|t| t.category.as_str()).collect();
    let note_text = match categories.iter().next() {
        Some(category) if categories.len() == 1 => app.category_limits(category).map(|limits| {
            let source = if category.is_empty() {
                "設定頁的做種限制".to_string()
            } else {
                format!("分類「{category}」的設定")
            };
            defaults_note(&source, &limits)
        }),
        _ => Some("「預設」使用各 torrent 所在分類的設定；沒有分類的用設定頁的做種限制。".to_string()),
    };
    let mut content = share_limits_rows(form);
    if let Some(text) = note_text {
        content = content.push(note(text));
    }
    frame_sized(
        "分享限制",
        content.into(),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
        size::SHARE_DIALOG_WIDTH,
    )
}

/// 「Torrent 選項」（qBittorrent `TorrentOptionsDialog`）：儲存位置、分類、速率限制、分享限制、
/// DHT／PeX／LSD、下載順序。選取的 torrent 不一致的欄位留空，核取方塊標「不一致」。
fn torrent_options_dialog<'a>(app: &'a App, form: &'a crate::app::TorrentOptionsForm) -> Element<'a, Message> {
    use crate::app::TorrentOptionsChange as T;
    fn msg(change: T) -> Message {
        Message::TorrentOptions(change)
    }
    let v = &form.current;
    let field = |placeholder: &'static str, value: &str, enabled: bool, id: bool, on: fn(String) -> T, mono: bool| {
        let mut input = text_input(placeholder, value)
            .on_submit(Message::DialogSubmit)
            .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .style(theme::text_field);
        if id {
            input = input.id(DIALOG_INPUT_ID);
        }
        if enabled {
            input = input.on_input(move |s| msg(on(s)));
        }
        Element::from(input)
    };
    // 核取方塊：不一致時沒勾、文字後面標「（不一致）」；按下去就是明確的值。
    let tri =
        |caption: &'static str, value: Option<bool>, enabled: bool, on: fn(bool) -> T| -> Element<'static, Message> {
            let text = if value.is_none() { format!("{caption}（不一致）") } else { caption.to_string() };
            check_box_owned(
                text,
                value.unwrap_or(false),
                enabled.then(|| Box::new(move |b| msg(on(b))) as Box<dyn Fn(bool) -> Message>),
            )
        };
    // 自動管理時顯示分類決定的路徑（分類不一致時不知道是哪一個），不能改；不一致時也不能改。
    let manual = v.auto_managed == Some(false);
    let (save_path, use_download_path, download_path) = match app.backend.path_rules() {
        Some(rules) if v.auto_managed == Some(true) => {
            let category = v.category.trim();
            if form.category_mixed && category.is_empty() {
                (String::new(), None, String::new())
            } else {
                let download = rules.download_path(category);
                let shown = download.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
                (rules.save_path(category).display().to_string(), Some(download.is_some()), shown)
            }
        }
        _ => (v.save_path.clone(), v.use_download_path, v.download_path.clone()),
    };
    let own_download_path = manual && v.use_download_path == Some(true);
    let mixed = "不一致";
    let mut other = column![
        section_title("其他"),
        row![
            column![
                tri("這個 torrent 停用 DHT", v.dht_disabled, !form.has_private, T::DhtDisabled),
                tri("這個 torrent 停用 PeX", v.pex_disabled, !form.has_private, T::PexDisabled),
                tri("這個 torrent 停用 LSD", v.lsd_disabled, !form.has_private, T::LsdDisabled),
            ]
            .spacing(size::SPACE_2)
            .width(Length::Fill),
            column![
                tri("依順序下載", v.sequential, true, T::Sequential),
                tri("先下載第一和最後一塊", v.first_last_piece, true, T::FirstLastPiece),
            ]
            .spacing(size::SPACE_2)
            .width(Length::Fill),
        ]
        .spacing(size::SPACE_3),
    ]
    .spacing(size::SPACE_2);
    if form.has_private {
        other = other.push(note("選取的有私人 torrent：私人 torrent 本來就不用 DHT、PeX、LSD，不能更改。"));
    }
    let content = column![
        column![
            section_title("儲存位置"),
            tri("自動 torrent 管理（路徑由分類決定）", v.auto_managed, true, T::AutoManaged),
            labeled(
                "儲存到",
                browse(
                    field(
                        if save_path.is_empty() { "選取的 torrent 儲存在不同的地方" } else { "" },
                        &save_path,
                        manual,
                        true,
                        T::SavePath,
                        false
                    ),
                    manual,
                    Pick::new("選擇儲存的資料夾", PickWhat::Folder, &v.save_path, |p| msg(T::SavePath(p)))
                )
            ),
            tri("未完成的 torrent 放在另一個路徑", use_download_path, manual, T::UseDownloadPath),
            row![
                space().width(Length::Fixed(size::SPACE_6)),
                browse(
                    field("", &download_path, own_download_path, false, T::DownloadPath, false),
                    own_download_path,
                    Pick::new("選擇未完成的資料夾", PickWhat::Folder, &v.download_path, |p| msg(
                        T::DownloadPath(p)
                    ))
                )
            ],
            labeled(
                "分類",
                field(
                    if form.category_mixed { "多個分類（留空表示不改）" } else { "不分類" },
                    &v.category,
                    true,
                    false,
                    T::Category,
                    false
                )
            ),
        ]
        .spacing(size::SPACE_2),
        column![
            section_title("速率限制"),
            row![
                labeled("上傳（KiB/s）", field(mixed, &v.upload_limit, true, false, T::UploadLimit, true)),
                labeled("下載（KiB/s）", field(mixed, &v.download_limit, true, false, T::DownloadLimit, true)),
            ]
            .spacing(size::SPACE_3),
            note("0 表示不限制；不會超過全域的速率限制。"),
        ]
        .spacing(size::SPACE_2),
        column![section_title("分享限制"), share_limits_rows(&v.share)].spacing(size::SPACE_2),
        other,
    ]
    .spacing(size::SPACE_4);
    frame_sized(
        "Torrent 選項",
        tall_content(app, content.into()),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("確定", Some(Message::DialogSubmit))],
        size::SHARE_DIALOG_WIDTH + size::SPACE_4,
    )
}

/// 分類對話框的路徑：欄位、算出來的結果，以及對已經有的 torrent 的影響。
fn category_paths_section<'a>(
    app: &'a App,
    name: &'a str,
    editing: bool,
    form: &'a CategoryPathsForm,
) -> Element<'a, Message> {
    use CategoryPathsChange as P;
    let msg = Message::CategoryPaths;
    let rules = app.backend.path_rules().map(|r| r.with_category(name, form.paths()));
    let (save_path, download_path) = match &rules {
        Some(r) if !name.is_empty() => (r.save_path(name), r.download_path(name)),
        _ => Default::default(),
    };
    let field = |placeholder: String, value: &str, enabled: bool, on: fn(String) -> P| {
        let mut input = text_input(&placeholder, value)
            .on_submit(Message::DialogSubmit)
            .font(theme::FONT_UI)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .style(theme::text_field);
        if enabled {
            input = input.on_input(move |v| msg(on(v)));
        }
        let title = "選擇分類的資料夾";
        browse(input, enabled, Pick::new(title, PickWhat::Folder, value, move |p| msg(on(p))))
    };
    let mode = |caption, m| (caption, form.download == m, msg(P::Download(m)));
    let own = form.download == DownloadPathMode::Yes;
    let mut section = column![
        labeled("儲存路徑", field(save_path.display().to_string(), &form.save_path, true, P::SavePath)),
        labeled(
            "未完成的 torrent 放在另一個路徑",
            segment(vec![
                mode("預設", DownloadPathMode::Default),
                mode("使用", DownloadPathMode::Yes),
                mode("不使用", DownloadPathMode::No),
            ])
        ),
    ]
    .spacing(size::SPACE_2);
    if own {
        let shown = download_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        section = section.push(field(shown, &form.download_path, true, P::DownloadPath));
    }
    if let Err(e) = crate::backend::category_paths::checked(form.paths()) {
        section = section.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small(e.message()).style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    } else if !name.is_empty() {
        let mut text = format!("會存到「{}」", save_path.display());
        if let Some(download_path) = &download_path {
            text += &format!("，下載完之前放在「{}」", download_path.display());
        }
        section = section.push(note(text + "。自動管理的 torrent 才會用分類的路徑。"));
    }
    let policy = app.backend.download_settings().map(|d| d.auto.manual_on_category_path_change).unwrap_or(true);
    if let Some(warning) = rules.filter(|_| editing).and_then(|r| app.path_change_warning(&r, policy)) {
        section = section.push(warning_note(warning));
    }
    section.into()
}

/// 新增或編輯分類（qBittorrent `TorrentCategoryDialog`）：名稱（編輯時不能改）與分享限制。
/// 「預設」用父分類的設定，沒有父分類時用設定頁的（`resetShareLimitsWidgetDefaults`）。
fn category_dialog<'a>(
    app: &'a App,
    name: &'a str,
    editing: bool,
    paths: &'a CategoryPathsForm,
    form: &'a ShareLimitsForm,
) -> Element<'a, Message> {
    // 編輯時名稱不能改：直接顯示文字（停用的輸入框對比太低，看起來像提示文字）。
    let name_field: Element<'a, Message> = if editing {
        body(name).into()
    } else {
        column![
            text_input("影片/電影", name)
                .id(DIALOG_INPUT_ID)
                .on_input(Message::CategoryName)
                .on_submit(Message::DialogSubmit)
                .font(theme::FONT_UI)
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .style(theme::text_field),
            note("用「/」分隔子分類，例如「影片/電影」。"),
        ]
        .spacing(size::SPACE_1)
        .into()
    };
    let parent = parent_category(name.trim());
    let mut content = column![
        labeled("名稱", name_field),
        category_paths_section(app, name.trim(), editing, paths),
        container(small("分享限制").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary))
            .padding(iced::Padding { top: size::SPACE_2, ..iced::Padding::ZERO }),
    ]
    .spacing(size::SPACE_2)
    .push(share_limits_rows(form));
    if let Some(limits) = app.category_limits(parent) {
        let source = if parent.is_empty() {
            "設定頁的做種限制".to_string()
        } else {
            format!("上層分類「{parent}」的設定")
        };
        content = content.push(note(defaults_note(&source, &limits)));
    }
    frame_sized(
        if editing { "編輯分類" } else { "新增分類" },
        tall_content(app, content.into()),
        vec![
            secondary_button("取消", Some(Message::CloseDialog)),
            primary_button(if editing { "儲存" } else { "新增" }, Some(Message::DialogSubmit)),
        ],
        size::SHARE_DIALOG_WIDTH + size::SPACE_4,
    )
}

fn settings<'a>(app: &'a App, form: &'a SettingsForm) -> Element<'a, Message> {
    let content: Col<'a, Message> = match form.page {
        SettingsPage::Behavior => behavior_page(app, form),
        SettingsPage::Downloads => downloads_page(app, form),
        SettingsPage::Connection => connection_page(app, form),
        SettingsPage::Speed => speed_page(form),
        SettingsPage::BitTorrent => bittorrent_page(form),
        SettingsPage::Rss => column![rss_settings(form)],
        SettingsPage::Search => column![search_settings(form)],
        SettingsPage::Web => web_page(app, form),
        SettingsPage::Advanced => advanced_page(form),
    };
    // 左邊是頁面清單（同 qBittorrent 的選項對話框）；選取中的頁面用圖示＋accent 淡底，不只靠顏色。
    let mut pages: Col<'a, Message> = column![].spacing(1.0);
    for page in SettingsPage::ALL {
        let selected = form.page == page;
        let glyph = match page {
            SettingsPage::Behavior => Icon::Settings,
            SettingsPage::Downloads => Icon::ArrowDown,
            SettingsPage::Connection => Icon::Wifi,
            SettingsPage::Speed => Icon::Zap,
            SettingsPage::BitTorrent => Icon::ArrowDownUp,
            SettingsPage::Rss => Icon::Rss,
            SettingsPage::Search => Icon::Search,
            SettingsPage::Web => Icon::Globe,
            SettingsPage::Advanced => Icon::Gauge,
        };
        let face = button(
            row![
                icon(glyph, size::ICON_SMALL, if selected { IconTone::Accent } else { IconTone::Secondary }),
                body(page.label())
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fixed(size::SIDEBAR_ITEM_HEIGHT))
        .padding([0.0, size::SPACE_2])
        .style(theme::sidebar_item(selected))
        .on_press(Message::Settings(SettingsMessage::Page(page)));
        pages = pages.push(focusable(face, Kind::Button).selected(selected).tab().ring_inside());
    }
    let height = content_height(app, SETTINGS_MAX_HEIGHT);
    let nav = column![group(pages), space().height(Length::Fill), note("Ctrl+Tab 換頁")]
        .width(Length::Fixed(size::SETTINGS_NAV_WIDTH))
        .height(Length::Fixed(height));

    // 內容放進可以捲動的區域，視窗矮的時候也看得到底下的按鈕。
    let body = scrollable(container(content.spacing(size::SPACE_4)).padding(iced::Padding {
        left: size::SPACE_1,
        right: size::SPACE_3,
        ..iced::Padding::ZERO
    }))
    .height(Length::Fill)
    .direction(scrollable::Direction::Vertical(
        scrollable::Scrollbar::new().width(size::SCROLLBAR).scroller_width(size::SCROLLBAR - 4.0).margin(2.0),
    ))
    .style(theme::scrollbar);
    frame_sized(
        "設定",
        row![nav, vline(), container(body).width(Length::Fill).height(Length::Fixed(height))]
            // 分隔線會撐滿能用的高度，要限制整列。
            .height(Length::Fixed(height))
            .spacing(size::SPACE_4)
            .into(),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("完成", Some(Message::DialogSubmit))],
        size::SETTINGS_DIALOG_WIDTH,
    )
}

/// 區段標題。
fn section_title(title: &str) -> Element<'_, Message> {
    small(title).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary).into()
}

/// 行為：外觀與關閉視窗（qBittorrent「選項 → 行為」）。
fn behavior_page<'a>(app: &'a App, form: &'a SettingsForm) -> Col<'a, Message> {
    let s = app.settings;
    // macOS 同 qBittorrent 沒有通知區域圖示，關閉視窗後從 Dock 叫回來。
    let close_label = if cfg!(target_os = "macos") {
        "關閉視窗時縮到 Dock（程式繼續在背景下載）"
    } else {
        "關閉視窗時縮到通知區域（程式繼續在背景下載）"
    };
    let mut tray = column![check(close_label, s.close_to_tray, Message::SetCloseToTray)].spacing(size::SPACE_1);
    if !app.tray_available() {
        tray = tray.push(small("目前桌面沒有通知區域可用，關閉視窗會直接結束程式").style(theme::text_secondary));
    }
    column![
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
        tray,
        file_log_section(app, &form.file_log),
    ]
}

/// 「記錄檔」（qBittorrent「選項 → 行為 → 記錄檔」）：開關、資料夾、超過大小就備份、刪除舊的備份。
/// 數字欄位前後都有文字當標籤；用得到的欄位填錯時在底下說明（同按「完成」時的檢查）。
fn file_log_section<'a>(app: &'a App, f: &'a crate::app::FileLogForm) -> Element<'a, Message> {
    use crate::app::FileLogChange as C;
    use crate::file_logger::{AgeType, FileLogSettings};
    fn msg(change: C) -> Message {
        Message::Settings(SettingsMessage::FileLog(change))
    }
    let on = f.enabled;
    let number = |value: &'a str, active: bool, on_input: fn(String) -> C| -> Element<'a, Message> {
        let mut field = text_input("", value)
            .on_submit(Message::DialogSubmit)
            .font(theme::FONT_MONO)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .width(Length::Fixed(size::SHARE_VALUE_WIDTH))
            .style(theme::text_field);
        if active {
            field = field.on_input(move |v| msg(on_input(v)));
        }
        field.into()
    };
    let toggle = |caption: &'static str, value: bool, active: bool, on_toggle: fn(bool) -> C| {
        check_box(caption, value, active.then(|| Box::new(move |v| msg(on_toggle(v))) as Box<dyn Fn(bool) -> Message>))
    };
    let unit = |text: &'static str| small(text).style(theme::text_secondary);
    let mut path = text_input(crate::file_logger::DEFAULT_FOLDER, &f.path)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_UI)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    if on {
        path = path.on_input(|v| msg(C::Path(v)));
    }
    // 相對路徑是在資料目錄底下。
    let folder = app.data_dir().map_or_else(|| f.path.clone(), |dir| dir.join(f.path.trim()).display().to_string());
    let pick_folder = Pick::new("選擇記錄檔的資料夾", PickWhat::Folder, &folder, |p| msg(C::Path(p)));
    let mut section = column![
        section_title("記錄檔"),
        toggle("把執行紀錄寫進檔案", on, true, C::Enabled),
        labeled("資料夾", browse(path, on, pick_folder)),
        row![
            toggle("記錄檔超過", f.backup, on, C::Backup),
            number(&f.max_size, on && f.backup, C::MaxSize),
            unit("KiB 時改存成備份"),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
        row![
            toggle("刪除超過", f.delete_old, on, C::DeleteOld),
            number(&f.age, on && f.delete_old, C::Age),
            container(choice(AgeType::ALL.to_vec(), f.age_type, |v| msg(C::AgeType(v)), on && f.delete_old))
                .width(Length::Fixed(size::SETTINGS_UNIT_WIDTH)),
            unit("的備份"),
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    ]
    .spacing(size::SPACE_2);
    // 用得到的欄位填錯：在底下說明（同按「完成」時的檢查）。
    if on {
        if let Err(e) = f.parse(&FileLogSettings::default()) {
            section = section.push(
                row![
                    icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                    small(e.message()).style(theme::status_text(StatusGroup::Error)),
                ]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center),
            );
        }
    }
    let location = match app.data_dir() {
        Some(dir) => format!(
            "相對路徑放在資料目錄底下。目前會寫到：{}",
            FileLogSettings { path: f.path.trim().to_string(), ..FileLogSettings::default() }
                .folder(dir)
                .join(crate::file_logger::LOG_FILE_NAME)
                .display()
        ),
        None => "相對路徑放在資料目錄底下（示範模式沒有資料目錄，不會寫入檔案）。".to_string(),
    };
    section
        .push(note(location))
        .push(note("備份依序命名為 qbt-rs.log.bak、.bak1…；開啟「刪除」時，啟動與按「完成」時會刪掉太舊的備份。"))
        .into()
}

/// 數字輸入框（設定頁共用的樣式）。
fn setting_number<'a>(
    value: &'a str,
    placeholder: &'a str,
    on_input: impl Fn(String) -> Message + 'a,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_MONO)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fixed(size::SHARE_VALUE_WIDTH))
        .style(theme::text_field)
        .into()
}

/// 內容配置的說明（qBittorrent 選項裡下拉選單的 tooltip）。
fn content_layout_hint(layout: ContentLayout) -> &'static str {
    match layout {
        ContentLayout::Original => {
            "內容配置「原始」：照 torrent 本身的資料夾結構，多個檔案的 torrent 放在以它命名的資料夾裡。"
        }
        ContentLayout::Subfolder => {
            "內容配置「建立子資料夾」：一定放在自己的資料夾裡；單一檔案的 torrent 用檔名（去掉副檔名）當資料夾名稱。"
        }
        ContentLayout::NoSubfolder => "內容配置「不建立子資料夾」：檔案直接放在儲存路徑，不建立 torrent 自己的資料夾。",
    }
}

/// 「儲存管理」（qBittorrent「選項 → 下載 → 儲存管理」）：自動 torrent 管理的預設與變更時的處理。
fn auto_section<'a>(auto: AutoManagement) -> Element<'a, Message> {
    use crate::app::DownloadsChange as D;
    let msg = |auto| Message::Settings(SettingsMessage::Downloads(D::Auto(auto)));
    let either = |title: &'static str, manual: bool, relocate: &'static str, set: fn(&mut AutoManagement, bool)| {
        let with = |value| {
            let mut next = auto;
            set(&mut next, value);
            msg(next)
        };
        labeled(title, segment(vec![(relocate, !manual, with(false)), ("改成手動，檔案不動", manual, with(true))]))
    };
    column![
        section_title("儲存管理"),
        labeled(
            "新 torrent 的管理方式",
            segment(vec![
                ("手動", !auto.by_default, msg(AutoManagement { by_default: false, ..auto })),
                ("自動（路徑由分類決定）", auto.by_default, msg(AutoManagement { by_default: true, ..auto })),
            ])
        ),
        either(
            "自動管理的 torrent 換分類時",
            auto.manual_on_category_change,
            "搬到新分類的位置",
            |a, v| { a.manual_on_category_change = v }
        ),
        either(
            "預設儲存或未完成的路徑改變時",
            auto.manual_on_default_path_change,
            "搬移受影響的 torrent",
            |a, v| { a.manual_on_default_path_change = v }
        ),
        either(
            "分類的路徑改變時",
            auto.manual_on_category_path_change,
            "搬移受影響的 torrent",
            |a, v| { a.manual_on_category_path_change = v }
        ),
        check_box(
            "手動管理的 torrent 新增時也用分類的路徑",
            auto.category_paths_in_manual,
            Some(Box::new(move |v| msg(AutoManagement { category_paths_in_manual: v, ..auto })))
        ),
        note("只有自動管理的 torrent 會因為這些設定搬移；手動管理的檔案永遠留在原處。"),
    ]
    .spacing(size::SPACE_2)
    .into()
}

/// 下載（qBittorrent「選項 → 下載」的一部分）：新增 torrent 時的行為、儲存位置、排除的檔名、外部程式。
fn downloads_page<'a>(app: &'a App, form: &'a SettingsForm) -> Col<'a, Message> {
    use crate::app::DownloadsChange as D;
    use crate::backend::TorrentFileDelete;
    let Some(f) = &form.downloads else {
        return column![note("目前的引擎不支援下載設定。")];
    };
    fn msg(change: D) -> Message {
        Message::Settings(SettingsMessage::Downloads(change))
    }
    // 輸入框：`enabled` 為 false 時停用（同 qBittorrent，相依的欄位跟著上層的核取方塊）。
    let field = |placeholder: &str, value: &str, enabled: bool, mono: bool, on_input: fn(String) -> D| {
        let mut input = text_input(placeholder, value)
            .on_submit(Message::DialogSubmit)
            .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .style(theme::text_field);
        if enabled {
            input = input.on_input(move |v| msg(on_input(v)));
        }
        Element::from(input)
    };
    let toggle = |caption: &'static str, value: bool, enabled: bool, on: fn(bool) -> D| {
        check_box(caption, value, enabled.then(|| Box::new(move |v| msg(on(v))) as Box<dyn Fn(bool) -> Message>))
    };
    // 相依的選項往右縮排一格。
    let indent = |e: Element<'static, Message>| -> Element<'static, Message> {
        row![space().width(Length::Fixed(size::SPACE_6)), e].into()
    };
    let deleting = f.delete_torrent_file != TorrentFileDelete::Never;
    let path_changes = app.path_change_warning(
        &crate::backend::category_paths::PathRules::new(&f.to_settings(), &app.backend.category_paths()),
        f.auto.manual_on_default_path_change,
    );

    let mut adding = column![
        section_title("新增 torrent 時"),
        toggle("開啟 .torrent 檔或連結時顯示新增對話框", f.show_add_dialog, true, D::ShowAddDialog),
        toggle("加入後不要開始下載", f.add_stopped, true, D::AddStopped),
        row![
            container(labeled(
                "內容配置",
                choice(ContentLayout::ALL.to_vec(), f.content_layout, |v| msg(D::ContentLayout(v)), true),
            ))
            .width(Length::FillPortion(1)),
            container(labeled(
                "停止條件",
                choice(StopCondition::ALL.to_vec(), f.stop_condition, |v| msg(D::StopCondition(v)), !f.add_stopped),
            ))
            .width(Length::FillPortion(1)),
        ]
        .spacing(size::SPACE_3),
        note(content_layout_hint(f.content_layout)),
        // qBittorrent `checkMergeTrackers`、`checkConfirmMergeTrackers`（後者只在顯示新增對話框時可以勾）。
        toggle("合併 tracker 到已存在的 torrent", f.merge_trackers, true, D::MergeTrackers),
        indent(toggle(
            "手動加入的 torrent 已經存在時，詢問是否合併 tracker",
            f.confirm_merge_trackers && f.show_add_dialog,
            f.show_add_dialog,
            D::ConfirmMergeTrackers,
        )),
        toggle("加入後刪除 .torrent 檔", deleting, true, D::DeleteTorrentFile),
        indent(toggle(
            "取消加入的也刪除",
            f.delete_torrent_file == TorrentFileDelete::Always,
            deleting,
            D::DeleteCancelled
        )),
    ]
    .spacing(size::SPACE_2);
    if deleting {
        adding = adding.push(
            row![
                icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                small("注意：刪除的 .torrent 檔不會進資源回收筒，無法復原。")
                    .style(theme::status_text(StatusGroup::Error)),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    }

    let mut excluded = iced::widget::text_editor(&f.excluded_names.0)
        .placeholder("例如：*.nfo")
        .font(theme::FONT_MONO)
        .size(size::TEXT_TABLE)
        .padding([size::SPACE_1, size::SPACE_2])
        .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
        .style(theme::text_area);
    if f.excluded_enabled {
        excluded = excluded.on_action(|a| msg(D::ExcludedNames(a)));
    }
    let excluded = multiline(&f.excluded_names.0, excluded);

    column![
        adding,
        // qBittorrent「選項 → 下載」：checkPreallocateAll、checkAppendqB、checkUnwantedFolder。
        column![
            section_title("磁碟上的檔案"),
            toggle("為所有檔案預先配置磁碟空間", f.preallocate, true, D::Preallocate),
            toggle("未完成的檔案加上 .!qB 副檔名", f.append_extension, true, D::AppendExtension),
            toggle("不下載的檔案放在「.unwanted」資料夾", f.unwanted_folder, true, D::UnwantedFolder),
            note("預先配置會在開始下載時就占好整個檔案的空間，可以減少磁碟碎片，也能及早發現空間不足；下次開始 torrent 或勾選檔案時生效。副檔名和 .unwanted 資料夾按「完成」後馬上套用到所有 torrent。"),
        ]
        .spacing(size::SPACE_2),
        column![
            section_title("儲存位置"),
            labeled("預設儲存路徑", browse(
                field(&crate::platform::example_path("下載"), &f.save_path, true, false, D::SavePath),
                true,
                Pick::new("選擇預設儲存路徑", PickWhat::Folder, &f.save_path, |p| msg(D::SavePath(p))),
            )),
            toggle("未完成的 torrent 放在另一個路徑", f.use_download_path, true, D::UseDownloadPath),
            indent(browse(
                field(&crate::platform::example_path("下載/temp"), &f.download_path, f.use_download_path, false, D::DownloadPath),
                f.use_download_path,
                Pick::new("選擇未完成的資料夾", PickWhat::Folder, &f.download_path, |p| msg(D::DownloadPath(p))),
            )),
            note("下載完成後自動搬到儲存路徑。新增對話框裡沒有另外選資料夾時，使用預設儲存路徑。"),
        ]
        .push(path_changes.map(warning_note))
        .spacing(size::SPACE_2),
        auto_section(f.auto),
        watched_folders(&f.watched_folders),
        mail_section(f),
        column![
            section_title("排除的檔名"),
            toggle("不下載符合下列名稱的檔案", f.excluded_enabled, true, D::ExcludedEnabled),
            excluded,
            toggle("沒有副檔名的檔案也不下載（例如 readme、setup.）", f.exclude_no_extension, f.excluded_enabled, D::ExcludeNoExtension),
            note("一行一個名稱，可用萬用字元：* 任意多個字元、? 一個字元、[abc] 其中一個字元；不分大小寫，比對檔名和它上層的資料夾名稱。只套用在之後新增、而且沒有在新增對話框讀取檔案清單的 torrent。"),
        ]
        .spacing(size::SPACE_2),
        column![
            section_title("執行外部程式"),
            toggle("新增 torrent 時執行", f.run_on_added_enabled, true, D::RunOnAddedEnabled),
            indent(field(&crate::platform::example_command("已加入"), &f.run_on_added, f.run_on_added_enabled, true, D::RunOnAdded)),
            toggle("torrent 下載完成時執行", f.run_on_finished_enabled, true, D::RunOnFinishedEnabled),
            indent(field(&crate::platform::example_command("下載完成"), &f.run_on_finished, f.run_on_finished_enabled, true, D::RunOnFinished)),
            note(crate::autorun::HELP),
        ]
        .spacing(size::SPACE_2),
    ]
}

/// 下載完成時寄電子郵件通知（qBittorrent「選項 → 下載 → 電子郵件通知」）。沒勾的時候其他欄位停用。
fn mail_section(f: &crate::app::DownloadsForm) -> Element<'_, Message> {
    use crate::app::DownloadsChange as D;
    use crate::mail::SmtpEncryption;
    fn msg(change: D) -> Message {
        Message::Settings(SettingsMessage::Downloads(change))
    }
    let m = &f.mail;
    let on = m.enabled;
    let auth_on = on && m.auth;
    let field =
        |placeholder: &'static str, value: &str, mono: bool, secure: bool, on_input: Option<fn(String) -> D>| {
            let mut input = text_input(placeholder, value)
                .on_submit(Message::DialogSubmit)
                .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .secure(secure)
                .style(theme::text_field);
            if let Some(f) = on_input {
                input = input.on_input(move |v| msg(f(v)));
            }
            Element::from(input)
        };
    let enabled = |active: bool, f: fn(String) -> D| active.then_some(f);
    let toggle = |caption: &'static str, value: bool, active: bool, on_toggle: fn(bool) -> D| {
        check_box(caption, value, active.then(|| Box::new(move |v| msg(on_toggle(v))) as Box<dyn Fn(bool) -> Message>))
    };
    let test_caption = if f.mail_testing { "寄送中…" } else { "傳送測試郵件" };
    column![
        section_title("電子郵件通知"),
        toggle("下載完成時寄電子郵件通知", on, true, D::MailEnabled),
        row![
            container(labeled(
                "寄件人",
                field("name@example.com", &m.sender, false, false, enabled(on, D::MailSender))
            ))
            .width(Length::Fill),
            container(labeled(
                "收件人",
                field("a@example.com; b@example.com", &m.recipients, false, false, enabled(on, D::MailRecipients))
            ))
            .width(Length::Fill),
        ]
        .spacing(size::SPACE_3),
        note("多個收件人：用「;」分開的會各收到一封信，用「,」分開的收到同一封信（彼此看得到地址）。"),
        row![
            container(labeled(
                "SMTP 伺服器",
                field("smtp.example.com:465", &m.server, true, false, enabled(on, D::MailServer))
            ))
            .width(Length::Fill),
            container(labeled(
                "加密",
                choice(SmtpEncryption::ALL.to_vec(), m.encryption, |v| msg(D::MailEncryption(v)), on)
            ))
            .width(Length::Fixed(size::SETTINGS_CHOICE_WIDTH)),
        ]
        .spacing(size::SPACE_3),
        toggle("需要驗證", m.auth, on, D::MailAuth),
        row![
            container(labeled("使用者名稱", field("", &m.username, false, false, enabled(auth_on, D::MailUsername))))
                .width(Length::Fill),
            container(labeled(
                "密碼",
                field("", &m.password, false, !f.mail_show_password, enabled(auth_on, D::MailPassword))
            ))
            .width(Length::Fill),
        ]
        .spacing(size::SPACE_3),
        toggle("顯示密碼", f.mail_show_password, auth_on, D::MailShowPassword),
        note("注意：密碼以未加密的方式儲存（同 qBittorrent）。有些郵件服務要用「應用程式密碼」，不能用登入密碼。"),
        row![secondary_button(test_caption, (on && !f.mail_testing).then_some(msg(D::MailTest)))],
        note("用上面目前填的設定寄一封測試信；結果顯示在狀態列，錯誤也會寫進執行紀錄。"),
    ]
    .spacing(size::SPACE_2)
    .into()
}

/// 「自動從這些資料夾加入 torrent」（qBittorrent「選項 → 下載」的監視資料夾）：每個資料夾一組欄位，
/// 欄位有標籤（不只靠 placeholder），有問題時就在那一列底下說明。
fn watched_folders(folders: &[crate::watch::WatchedFolder]) -> Element<'_, Message> {
    use crate::app::DownloadsChange as D;
    let input =
        |placeholder: &str, value: &str, on_input: Box<dyn Fn(String) -> Message>| -> Element<'static, Message> {
            text_input(placeholder, value)
                .on_input(on_input)
                .on_submit(Message::DialogSubmit)
                .font(theme::FONT_UI)
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .style(theme::text_field)
                .into()
        };
    let mut list = column![section_title("自動從這些資料夾加入 torrent")].spacing(size::SPACE_2);
    for (i, f) in folders.iter().enumerate() {
        let msg = move |change: D| Message::Settings(SettingsMessage::Downloads(change));
        let mut entry = column![
            row![
                container(labeled(
                    "監視的資料夾",
                    browse(
                        input(
                            &crate::platform::example_path("torrents"),
                            &f.path,
                            Box::new(move |v| msg(D::WatchPath(i, v)))
                        ),
                        true,
                        Pick::new("選擇監視的資料夾", PickWhat::Folder, &f.path, move |p| msg(D::WatchPath(
                            i, p
                        )))
                    ),
                ))
                .width(Length::Fill),
                column![
                    space().height(Length::Fixed(size::TEXT_SMALL + size::SPACE_1)),
                    icon_button(Icon::Trash, "移除這個資料夾", Some(msg(D::WatchRemove(i))))
                ],
            ]
            .spacing(size::SPACE_2),
            row![
                container(labeled(
                    "儲存到",
                    browse(
                        input("預設儲存路徑", &f.save_path, Box::new(move |v| msg(D::WatchSavePath(i, v)))),
                        true,
                        Pick::new("選擇儲存的資料夾", PickWhat::Folder, &f.save_path, move |p| {
                            msg(D::WatchSavePath(i, p))
                        })
                    )
                ))
                .width(Length::FillPortion(2)),
                container(labeled(
                    "分類",
                    input("不分類", &f.category, Box::new(move |v| msg(D::WatchCategory(i, v))))
                ))
                .width(Length::FillPortion(1)),
            ]
            .spacing(size::SPACE_3),
            check_box_owned(
                "包含子資料夾".to_string(),
                f.recursive,
                Some(Box::new(move |v| msg(D::WatchRecursive(i, v))))
            ),
        ]
        .spacing(size::SPACE_2);
        // 剛新增、還沒填的那一列先不提醒。
        if !f.path.trim().is_empty() {
            if let Err(e) = crate::watch::check(folders, i) {
                entry = entry.push(
                    row![
                        icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
                        small(e.message()).style(theme::status_text(StatusGroup::Error)),
                    ]
                    .spacing(size::SPACE_1)
                    .align_y(Alignment::Center),
                );
            }
        }
        if i > 0 {
            list = list.push(super::widgets::hline());
        }
        list = list.push(entry);
    }
    list.push(row![secondary_button("新增資料夾", Some(Message::Settings(SettingsMessage::Downloads(D::WatchAdd))))])
        .push(note(
            "每 10 秒檢查一次資料夾裡的 .torrent 與 .magnet 檔（.magnet 檔一行一個磁力連結），直接加入、不顯示新增對話框，加入後刪除檔案。讀不懂的 .torrent 檔會再試幾次，最後改名成 .qbt_rejected。包含子資料夾時，子資料夾裡的 torrent 存到儲存路徑底下同名的資料夾。",
        ))
        .into()
}

/// 速度（qBittorrent「選項 → 速度」）：全域與替代速率限制、替代速率的排程、速率限制的套用範圍。
fn speed_page<'a>(form: &'a SettingsForm) -> Col<'a, Message> {
    use crate::app::SpeedChange as S;
    use crate::backend::ScheduleDays;
    let Some(f) = &form.speed else {
        return column![note("目前的引擎不支援速度設定。")];
    };
    let msg = |c: fn(String) -> S| move |v| Message::Settings(SettingsMessage::Speed(c(v)));
    let rate_pair =
        |title: &'static str, down: &'a str, up: &'a str, on_down: fn(String) -> S, on_up: fn(String) -> S| {
            column![
                section_title(title),
                row![
                    labeled("上傳（KiB/s）", setting_number(up, "0", msg(on_up))),
                    labeled("下載（KiB/s）", setting_number(down, "0", msg(on_down))),
                ]
                .spacing(size::SPACE_3),
            ]
            .spacing(size::SPACE_2)
        };
    let time_input = |value: &'a str, on_input: fn(String) -> S| {
        let mut input = text_input("08:00", value)
            .on_submit(Message::DialogSubmit)
            .font(theme::FONT_MONO)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .width(Length::Fixed(size::SHARE_VALUE_WIDTH))
            .style(theme::text_field);
        if f.scheduler {
            input = input.on_input(msg(on_input));
        }
        Element::from(input)
    };
    // pick_list 沒有停用狀態：排程關閉時改用停用的文字框顯示目前的選擇（同時間欄位）。
    let days: Element<'a, Message> = if f.scheduler {
        let face = iced::widget::pick_list(ScheduleDays::ALL, Some(f.days), |d| {
            Message::Settings(SettingsMessage::Speed(S::Days(d)))
        })
        .font(theme::FONT_UI)
        .text_size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::pick_list)
        .menu_style(theme::pick_list_menu);
        focusable(face, Kind::Choice).value(f.days.label()).into()
    } else {
        text_input("", f.days.label())
            .font(theme::FONT_UI)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .width(Length::Fixed(size::SHARE_VALUE_WIDTH * 1.5))
            .style(theme::text_field)
            .into()
    };
    column![
        rate_pair("全域速率限制", &f.download, &f.upload, S::Download, S::Upload),
        note("0 表示不限制。"),
        rate_pair("替代速率限制", &f.alt_download, &f.alt_upload, S::AltDownload, S::AltUpload),
        note("在狀態列按「替代速率」或用下面的排程切換。"),
        column![
            section_title("排程替代速率限制"),
            check_box("在指定的時段自動改用替代速率限制", f.scheduler, Some(Box::new(|v| Message::Settings(SettingsMessage::Speed(S::Scheduler(v)))))),
            row![
                labeled("從", time_input(&f.start, S::Start)),
                labeled("到", time_input(&f.end, S::End)),
                labeled("哪幾天", days),
            ]
            .spacing(size::SPACE_3),
            note("24 小時制，依電腦的當地時間；結束早於開始時表示跨過午夜（算在開始的那一天）。進出時段時才切換，中間手動切換的會保留到下一次進出。"),
        ]
        .spacing(size::SPACE_2),
        column![
            section_title("速率限制設定"),
            check_box("套用到 μTP 連線", f.limit_utp, Some(Box::new(|v| Message::Settings(SettingsMessage::Speed(S::LimitUtp(v)))))),
            check_box("套用到區域網路的 peer", f.limit_lan, Some(Box::new(|v| Message::Settings(SettingsMessage::Speed(S::LimitLan(v)))))),
            note("速率只計算 torrent 的資料，不含通訊協定的額外流量。"),
        ]
        .spacing(size::SPACE_2),
    ]
}

/// 連線（qBittorrent「選項 → 連線」）：協定、監聽埠、連線限制。
fn connection_page<'a>(app: &'a App, form: &'a SettingsForm) -> Col<'a, Message> {
    let mut page: Col<'a, Message> = column![];
    if let Some(protocol) = form.peer_protocol {
        page = page.push(labeled(
            "和 peer 連線用的協定",
            column![
                segment(vec![
                    (
                        PeerProtocol::TcpOnly.label(),
                        protocol == PeerProtocol::TcpOnly,
                        Message::Settings(SettingsMessage::PeerProtocol(PeerProtocol::TcpOnly))
                    ),
                    (
                        PeerProtocol::TcpAndUtp.label(),
                        protocol == PeerProtocol::TcpAndUtp,
                        Message::Settings(SettingsMessage::PeerProtocol(PeerProtocol::TcpAndUtp)),
                    ),
                ]),
                note(
                    "μTP 在線路忙的時候會讓路，比較不影響瀏覽網頁與遊戲。兩種都用時，連出去會先試 TCP。變更後要重新啟動 qbt-rs 才會生效。"
                ),
            ]
            .spacing(size::SPACE_1)
            .into(),
        ));
    }
    if let Some(c) = &form.connection {
        use crate::app::ConnectionChange as C;
        let current = match app.backend.listen_port() {
            Some(port) => format!("目前使用的連接埠：{port}。變更後要重新啟動 qbt-rs 才會生效。"),
            None => "變更後要重新啟動 qbt-rs 才會生效。".to_string(),
        };
        page = page.push(
            column![
                section_title("監聽埠"),
                labeled(
                    "用於連入連線的連接埠",
                    row![
                        setting_number(&c.port, "51413", |v| Message::Settings(SettingsMessage::Connection(C::Port(
                            v
                        )))),
                        secondary_button("隨機", Some(Message::Settings(SettingsMessage::Connection(C::RandomPort)))),
                    ]
                    .spacing(size::SPACE_2)
                    .align_y(Alignment::Center)
                    .into(),
                ),
                check_box(
                    "使用 UPnP / NAT-PMP 在路由器上轉送連接埠",
                    c.port_forwarding,
                    Some(Box::new(|v| Message::Settings(SettingsMessage::Connection(C::PortForwarding(v))))),
                ),
                note(current),
            ]
            .spacing(size::SPACE_2),
        );
    }
    if let Some((global, per_torrent)) = &form.upload_slots {
        // qBittorrent 的「連線限制」：連線數（預設 500、每個 torrent 100）與上傳名額（20、4）。
        let mut limits = column![section_title("連線限制")].spacing(size::SPACE_2);
        if let Some((conn_global, conn_per)) = &form.connection_limits {
            limits = limits.push(
                row![
                    labeled(
                        "全部最多連線數",
                        setting_number(conn_global, "-1", |v| Message::Settings(SettingsMessage::ConnectionLimits(
                            false, v
                        )))
                    ),
                    labeled(
                        "每個 torrent 最多連線數",
                        setting_number(conn_per, "-1", |v| Message::Settings(SettingsMessage::ConnectionLimits(
                            true, v
                        )))
                    ),
                ]
                .spacing(size::SPACE_3),
            );
        }
        limits = limits
            .push(
                row![
                    labeled("全部最多同時上傳給", setting_number(global, "-1", |v| Message::Settings(SettingsMessage::UploadSlots(false, v)))),
                    labeled("每個 torrent 最多同時上傳給", setting_number(per_torrent, "-1", |v| Message::Settings(SettingsMessage::UploadSlots(true, v)))),
                ]
                .spacing(size::SPACE_3),
            )
            .push(note("上傳名額：同時上傳給幾個 peer，每 15 秒重新挑選，優先給傳最多資料給我們的 peer。-1 表示不限制；調低連線數時，已經連上的不會斷線。"));
        page = page.push(limits);
    }
    if let Some(c) = &form.connection {
        page = page.push(proxy_section(&c.proxy));
    }
    if let Some(f) = &form.ip_filter {
        page = page.push(ip_filter_section(app, f));
    }
    page
}

/// IP 過濾（qBittorrent「選項 → 連線 → IP 過濾」與「手動封鎖的 IP 位址」）。
fn ip_filter_section<'a>(app: &'a App, f: &'a crate::app::IpFilterForm) -> Element<'a, Message> {
    use crate::app::IpFilterChange as F;
    let mut path = text_input(&crate::platform::example_path("ipfilter.dat"), &f.path)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_MONO)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .style(theme::text_field);
    if f.enabled {
        path = path.on_input(|v| Message::Settings(SettingsMessage::IpFilter(F::Path(v))));
    }
    let banned = iced::widget::text_editor(&f.banned.0)
        .placeholder("203.0.113.7")
        .font(theme::FONT_MONO)
        .size(size::TEXT_TABLE)
        .padding([size::SPACE_1, size::SPACE_2])
        .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
        .style(theme::text_area)
        .on_action(|a| Message::Settings(SettingsMessage::IpFilter(F::Banned(a))));
    let banned = multiline(&f.banned.0, banned);
    let mut col = column![
        section_title("IP 過濾"),
        check_box(
            "啟用 IP 過濾",
            f.enabled,
            Some(Box::new(|v| Message::Settings(SettingsMessage::IpFilter(F::Enabled(v)))))
        ),
        labeled(
            "過濾檔的路徑（.dat、.p2p、.p2b）",
            browse(
                path,
                f.enabled,
                Pick::new("選擇 IP 過濾檔", PickWhat::File(Some(IP_FILTER_FILES)), &f.path, |p| {
                    Message::Settings(SettingsMessage::IpFilter(F::Path(p)))
                })
            )
        ),
    ]
    .spacing(size::SPACE_2);
    if let Some(status) = app.backend.ip_filter_status() {
        col = col.push(note(format!("目前：{status}")));
    }
    col.push(labeled("手動封鎖的 IP 位址（一行一個；不受上面的開關影響）", banned.into()))
        .push(note("按「完成」後馬上生效，開啟時每次都會重新讀取過濾檔；已經連上的被封鎖使用者會斷線。"))
        .into()
}

/// 網頁介面（qBittorrent「選項 → 網頁 UI」）。
fn web_page<'a>(app: &'a App, form: &'a SettingsForm) -> Col<'a, Message> {
    use crate::app::{KeyChange, WebChange as W};
    use crate::web::{settings::MIN_PASSWORD_CHARS, Status};
    fn msg(change: W) -> Message {
        Message::Settings(SettingsMessage::Web(change))
    }
    fn field<'a>(
        hint: &str,
        value: &'a str,
        mono: bool,
        secure: bool,
        change: fn(String) -> W,
    ) -> Element<'a, Message> {
        text_input(hint, value)
            .on_input(move |v| msg(change(v)))
            .on_submit(Message::DialogSubmit)
            .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .secure(secure)
            .style(theme::text_field)
            .into()
    }
    let w = &*form.web;
    let saved = &app.web_settings;

    let status: Element<'a, Message> = match &app.web_status {
        Status::Off => note("目前沒有開啟。按「完成」後馬上生效，不用重新啟動。").into(),
        Status::Failed(why) => warning_note(why.as_str()),
        Status::Running(url) => row![
            note(format!("執行中：{url}")),
            space().width(Length::Fill),
            secondary_button("開啟網頁", Some(Message::OpenWebPage))
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center)
        .into(),
    };
    let mut server = column![
        section_title("網頁介面"),
        check("啟用網頁介面（用瀏覽器或 Sonarr 等工具操作這個程式）", w.enabled, |v| msg(
            W::Enabled(v)
        )),
        status,
        labeled("連接埠", setting_number(&w.port, "8080", |v| msg(W::Port(v)))),
        check("讓其他電腦連線（不勾選時只有這台電腦能用）", w.other_computers, |v| msg(
            W::OtherComputers(v)
        )),
    ]
    .spacing(size::SPACE_2);
    if w.other_computers {
        server = server.push(note(
            "在其他電腦或手機上開啟這台電腦的 IP 位址加上連接埠。防火牆可能要另外允許；不會在路由器上開連接埠。",
        ));
        if !w.https {
            server = server.push(warning_note("沒有使用 HTTPS：同一個網路上的人可能看得到密碼，請只在信任的網路使用"));
        }
    }

    let short = !w.password.is_empty() && w.password.chars().count() < MIN_PASSWORD_CHARS;
    let password_label = if saved.password.is_empty() { "密碼" } else { "新的密碼（留空不變更）" };
    let mut login = column![
        section_title("登入"),
        row![
            container(labeled("帳號", field("admin", &w.username, false, false, W::Username))).width(Length::Fill),
            container(labeled(password_label, field("", &w.password, false, !w.show_password, W::Password)))
                .width(Length::Fill),
        ]
        .spacing(size::SPACE_3),
        check("顯示密碼", w.show_password, |v| msg(W::ShowPassword(v))),
    ]
    .spacing(size::SPACE_2);
    if short {
        login = login.push(warning_note(format!("密碼至少要 {MIN_PASSWORD_CHARS} 個字元")));
    } else if w.enabled && saved.password.is_empty() && w.password.is_empty() {
        login = login.push(warning_note("要先設定密碼才能啟用"));
    }
    login = login.push(note("登入的人可以下載檔案到這台電腦的任何資料夾，請用不容易猜到的密碼。換密碼後要重新登入。"));

    let (key_text, has_key): (Element<'a, Message>, bool) = match (&w.key, &saved.api_key) {
        (KeyChange::New(key), _) => (
            column![
                row![body(key.as_str()).font(theme::FONT_MONO), secondary_button("複製", Some(Message::CopyWebKey))]
                    .spacing(size::SPACE_2)
                    .align_y(Alignment::Center),
                warning_note("現在就複製：關閉設定後不會再顯示。按「完成」後才能使用，舊的金鑰會失效"),
            ]
            .spacing(size::SPACE_1)
            .into(),
            true,
        ),
        (KeyChange::Keep, Some(_)) => (note("已經有金鑰。忘記的話請產生新的，舊的會失效。").into(), true),
        _ => (note("目前沒有金鑰。").into(), false),
    };
    let key = column![
        section_title("API 金鑰"),
        note("給工具用，不用帳號密碼也能操作（標頭 Authorization: Bearer 或 X-API-Key）。"),
        key_text,
        row![
            secondary_button("產生新的金鑰", Some(msg(W::NewKey))),
            secondary_button("移除金鑰", has_key.then(|| msg(W::RemoveKey))),
        ]
        .spacing(size::SPACE_2),
    ]
    .spacing(size::SPACE_2);

    let pem = |label: &'static str, title: &'static str, value: &'a str, change: fn(String) -> W| {
        let pick = Pick::new(title, PickWhat::File(Some(PEM_FILES)), value, move |p| msg(change(p)));
        labeled(
            label,
            browse(field(&crate::platform::example_path("cert.pem"), value, true, false, change), true, pick),
        )
    };
    let mut https =
        column![section_title("HTTPS"), check("使用 HTTPS（需要自己準備憑證）", w.https, |v| msg(W::Https(v))),]
            .spacing(size::SPACE_2);
    if w.https {
        https = https.push(pem("憑證（PEM）", "選擇憑證", &w.certificate, W::Certificate)).push(pem(
            "私鑰（PEM）",
            "選擇私鑰",
            &w.private_key,
            W::PrivateKey,
        ));
    }

    column![
        server,
        login,
        https,
        key,
        column![
            section_title("主機名稱"),
            labeled("可以使用的主機名稱（用空白分開）", field("nas.local", &w.domains, true, false, W::Domains)),
            note("用 IP 位址或 localhost 開啟時不用填。用其他名稱開啟時要列在這裡，防止惡意網頁冒充。"),
        ]
        .spacing(size::SPACE_2),
    ]
}

/// Proxy 伺服器（qBittorrent「選項 → 連線 → Proxy 伺服器」）。類型是「不使用」時其他欄位都停用。
fn proxy_section(p: &crate::app::ProxyForm) -> Element<'_, Message> {
    use crate::app::{ConnectionChange as C, ProxyChange as P};
    use crate::net::ProxyKind;
    fn msg(change: P) -> Message {
        Message::Settings(SettingsMessage::Connection(C::Proxy(change)))
    }
    let on = p.kind != ProxyKind::None;
    let field = |placeholder: &'static str,
                 value: &str,
                 mono: bool,
                 secure: bool,
                 on_input: Option<fn(String) -> P>,
                 width: Option<f32>| {
        let mut input = text_input(placeholder, value)
            .on_submit(Message::DialogSubmit)
            .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .secure(secure)
            .style(theme::text_field);
        if let Some(width) = width {
            input = input.width(Length::Fixed(width));
        }
        if let Some(f) = on_input {
            input = input.on_input(move |v| msg(f(v)));
        }
        Element::from(input)
    };
    let enabled = |f: fn(String) -> P| on.then_some(f);
    let toggle = |caption: &'static str, value: bool, active: bool, f: fn(bool) -> P| {
        check_box(caption, value, active.then(|| Box::new(move |v| msg(f(v))) as Box<dyn Fn(bool) -> Message>))
    };
    let auth_on = on && p.auth;
    let mut col = column![
        section_title("Proxy 伺服器"),
        labeled(
            "類型",
            segment(ProxyKind::ALL.into_iter().map(|k| (k.label(), p.kind == k, msg(P::Kind(k)))).collect()),
        ),
        row![
            container(labeled("主機", field("127.0.0.1", &p.host, true, false, enabled(P::Host), None)))
                .width(Length::Fill),
            labeled("連接埠", field("8080", &p.port, true, false, enabled(P::Port), Some(size::SHARE_VALUE_WIDTH))),
        ]
        .spacing(size::SPACE_3),
        toggle(
            "透過 proxy 查詢主機名稱（SOCKS5）",
            p.hostname_lookup,
            on && p.kind == ProxyKind::Socks5,
            P::HostnameLookup
        ),
        toggle("需要驗證", p.auth, on, P::Auth),
        row![
            container(labeled(
                "使用者名稱",
                field("", &p.username, false, false, auth_on.then_some(P::Username as fn(String) -> P), None)
            ))
            .width(Length::Fill),
            container(labeled(
                "密碼",
                field("", &p.password, false, true, auth_on.then_some(P::Password as fn(String) -> P), None)
            ))
            .width(Length::Fill),
        ]
        .spacing(size::SPACE_3),
        note("注意：密碼以未加密的方式儲存（同 qBittorrent）。"),
        toggle("用於 BitTorrent（tracker）", p.bittorrent, on, P::BitTorrent),
    ]
    .spacing(size::SPACE_2);
    col = col.push(
        container(toggle("peer 連線也用 proxy（否則只用於 tracker）", p.peers, on && p.bittorrent, P::Peers))
            .padding(iced::Padding { left: size::SPACE_6, ..iced::Padding::ZERO }),
    );
    col.push(toggle("用於 RSS", p.rss, on, P::Rss))
        .push(toggle("用於一般用途（搜尋、tracker 清單、GeoIP 資料庫）", p.general, on, P::General))
        .push(note(
            "DHT 與 UDP tracker 不經過 proxy。BitTorrent 的部分重新啟動 qbt-rs 後生效；RSS 與一般用途馬上生效。",
        ))
        .into()
}

/// BitTorrent（qBittorrent「選項 → BitTorrent」）：隱私、加密、檢查、佇列、做種限制。
fn bittorrent_page(form: &SettingsForm) -> Col<'_, Message> {
    let mut page: Col<'_, Message> = column![];
    if let Some(c) = &form.connection {
        use crate::app::ConnectionChange as C;
        page = page.push(
            column![
                section_title("隱私"),
                check_box("啟用 DHT（不靠 tracker 尋找使用者的網路）", c.dht, Some(Box::new(|v| Message::Settings(SettingsMessage::Connection(C::Dht(v)))))),
                check_box("啟用 Peer 交換（PeX），向連線中的使用者交換彼此知道的使用者", c.pex, Some(Box::new(|v| Message::Settings(SettingsMessage::Connection(C::Pex(v)))))),
                check_box("啟用區域網路的使用者探索（LSD）", c.lsd, Some(Box::new(|v| Message::Settings(SettingsMessage::Connection(C::Lsd(v)))))),
                check_box("啟用匿名模式", c.anonymous, Some(Box::new(|v| Message::Settings(SettingsMessage::Connection(C::Anonymous(v)))))),
                note("私人 torrent 一律不使用 DHT、PeX、LSD。匿名模式（同 libtorrent）：不告訴其他使用者用戶端的名稱與版本，對公開 torrent 的 tracker 與 HTTP 來源用通用的 User-Agent；IP 位址仍然看得到，要隱藏請搭配 proxy。變更後要重新啟動 qbt-rs 才會生效。"),
            ]
            .spacing(size::SPACE_2),
        );
    }
    if let Some(mode) = form.encryption {
        page = page.push(labeled(
            "協定加密",
            column![
                segment(
                    EncryptionMode::ALL
                        .into_iter()
                        .map(|m| (m.label(), mode == m, Message::Settings(SettingsMessage::Encryption(m))))
                        .collect()
                ),
                note("「允許加密」會先試加密連線，對方不支援就改用一般連線；「要求加密」只和支援加密的使用者連線，可以找到的使用者會比較少。變更後要重新啟動 qbt-rs 才會生效。"),
            ]
            .spacing(size::SPACE_1)
            .into(),
        ));
    }
    if let Some(c) = &form.connection {
        use crate::app::ConnectionChange as C;
        page = page.push(labeled(
            "同時檢查的 torrent 數",
            column![
                setting_number(&c.max_checking, "1", |v| Message::Settings(SettingsMessage::Connection(
                    C::MaxChecking(v)
                ))),
                note("新增或重新檢查時，同時檢查檔案的 torrent 數。變更後要重新啟動 qbt-rs 才會生效。"),
            ]
            .spacing(size::SPACE_1)
            .into(),
        ));
    }
    if let Some(queue) = &form.queue {
        let field = |name: &'static str, value: &str, which: QueueLimit| -> Element<'_, Message> {
            let mut input = text_input("-1", value)
                .on_submit(Message::DialogSubmit)
                .font(theme::FONT_MONO)
                .size(size::TEXT_BODY)
                .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                .width(Length::Fixed(size::SHARE_VALUE_WIDTH))
                .style(theme::text_field);
            if queue.enabled {
                input = input.on_input(move |text| Message::Settings(SettingsMessage::QueueLimit(which, text)));
            }
            labeled(name, input.into())
        };
        page = page.push(
            column![
                section_title("佇列"),
                check("啟用 torrent 佇列", queue.enabled, |v| Message::Settings(SettingsMessage::QueueEnabled(v))),
                row![
                    field("同時下載", &queue.max_downloads, QueueLimit::Downloads),
                    field("同時上傳", &queue.max_uploads, QueueLimit::Uploads),
                    field("同時執行", &queue.max_active, QueueLimit::Active),
                ]
                .spacing(size::SPACE_3),
                note("-1 表示不限制。「強制開始」的 torrent 不受佇列限制，也不算在上限裡。"),
            ]
            .spacing(size::SPACE_2),
        );
    }
    if let Some(limits) = &form.share_limits {
        page = page.push(seeding_limits(limits));
    }
    if let Some(auto) = &form.auto_trackers {
        // 對照 qBittorrent「選項 → BitTorrent」最下面的兩個核取方塊。
        use crate::app::AutoTrackersChange as A;
        let mut list = iced::widget::text_editor(&auto.list.0)
            .placeholder("udp://tracker.example.org:6969/announce")
            .font(theme::FONT_MONO)
            .size(size::TEXT_TABLE)
            .padding([size::SPACE_1, size::SPACE_2])
            .height(Length::Fixed(size::CREATOR_EDITOR_HEIGHT))
            .style(theme::text_area);
        if auto.enabled {
            list = list.on_action(|a| Message::Settings(SettingsMessage::AutoTrackers(A::List(a))));
        }
        let list = multiline(&auto.list.0, list);
        let mut url = text_input("https://example.org/trackers.txt", &auto.url)
            .on_submit(Message::DialogSubmit)
            .font(theme::FONT_MONO)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .style(theme::text_field);
        if auto.from_url_enabled {
            url = url.on_input(|v| Message::Settings(SettingsMessage::AutoTrackers(A::Url(v))));
        }
        page = page.push(
            column![
                section_title("自動新增 tracker"),
                check_box(
                    "自動新增這些 tracker 到新的下載",
                    auto.enabled,
                    Some(Box::new(|v| Message::Settings(SettingsMessage::AutoTrackers(A::Enabled(v)))))
                ),
                list,
                check_box(
                    "自動從網址下載 tracker 清單，加到新的下載",
                    auto.from_url_enabled,
                    Some(Box::new(|v| Message::Settings(SettingsMessage::AutoTrackers(A::FromUrl(v)))))
                ),
                url,
                note("一行一個網址，用空行分隔層級。只加到之後新增的 torrent，私人 torrent 不加；網址的清單每 24 小時重新下載一次。"),
            ]
            .spacing(size::SPACE_2),
        );
    }
    page
}

/// 設定對話框內容區的最大高度（超過就捲動）。
const SETTINGS_MAX_HEIGHT: f32 = 520.0;

/// 對照 qBittorrent「選項 → RSS」：RSS 閱讀器與 RSS torrent 自動下載器。
/// 「搜尋」區塊（對照 qBittorrent「選項 → 進階」的搜尋紀錄筆數、搜尋分頁的「記住分頁」，以及
/// 「連線 → Proxy」裡給搜尋用的部分）。
fn search_settings(form: &SettingsForm) -> Element<'_, Message> {
    use crate::app::{SearchMessage, SearchSettingChange};
    let s = &form.search;
    fn set(c: SearchSettingChange) -> Message {
        Message::Search(SearchMessage::Setting(c))
    }
    let mut col = column![
        small("搜尋").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        labeled(
            "保留幾筆搜尋紀錄（0 表示不保存）",
            number_field(&s.history_length, |v| set(SearchSettingChange::HistoryLength(v)))
        ),
        check("記住開著的搜尋分頁，下次啟動時恢復", s.store_tabs, |v| set(
            SearchSettingChange::StoreTabs(v)
        )),
    ]
    .spacing(size::SPACE_2);
    if s.store_tabs {
        col = col.push(check("連同搜尋結果一起記住", s.store_results, |v| {
            set(SearchSettingChange::StoreResults(v))
        }));
    }
    // 搜尋的 proxy 同 qBittorrent：用「連線」頁的 proxy（一般用途）。
    col.into()
}

fn rss_settings(form: &SettingsForm) -> Element<'_, Message> {
    let rss = &form.rss;
    column![
        small("RSS").font(theme::FONT_UI_MEDIUM).style(theme::text_secondary),
        check("啟用 RSS feed 抓取", rss.processing_enabled, |v| {
            Message::Rss(RssMessage::Setting(RssSettingChange::ProcessingEnabled(v)))
        }),
        row![
            labeled(
                "更新間隔（分鐘）",
                number_field(&rss.refresh_interval, |v| Message::Rss(RssMessage::Setting(
                    RssSettingChange::RefreshInterval(v)
                ))),
            ),
            labeled(
                "每個 feed 最多保留的文章數",
                number_field(&rss.max_articles, |v| Message::Rss(RssMessage::Setting(RssSettingChange::MaxArticles(
                    v
                )))),
            ),
        ]
        .spacing(size::SPACE_3),
        check("啟用 RSS torrent 自動下載", rss.auto_download, |v| {
            Message::Rss(RssMessage::Setting(RssSettingChange::AutoDownload(v)))
        }),
        check(
            "智慧集數篩選：已下載的集數出現 REPACK／PROPER 版本時再下載",
            rss.download_repacks,
            |v| { Message::Rss(RssMessage::Setting(RssSettingChange::DownloadRepacks(v))) }
        ),
    ]
    .spacing(size::SPACE_2)
    .into()
}

/// 設定裡的短數字欄位（等寬數字）。
fn number_field(current: &str, on_input: fn(String) -> Message) -> Element<'_, Message> {
    text_input("", current)
        .on_input(on_input)
        .on_submit(Message::DialogSubmit)
        .font(theme::FONT_MONO)
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(Length::Fixed(88.0))
        .style(theme::text_field)
        .into()
}

/// 刪除 RSS 項目前確認（qBittorrent `RSSWidget::deleteSelectedItems`）。
fn confirm_rss_remove<'a>(app: &'a App, path: &'a str) -> Element<'a, Message> {
    let is_folder = app.rss.session.is_folder(path);
    let question = if is_folder {
        format!("確定要刪除資料夾「{}」嗎？裡面的訂閱會一起刪除。", relative_name(path))
    } else {
        format!("確定要刪除訂閱「{}」嗎？", relative_name(path))
    };
    frame(
        "刪除 RSS 項目",
        column![body(question), note("已經下載的 torrent 不受影響。")].spacing(size::SPACE_2).into(),
        vec![secondary_button("取消", Some(Message::CloseDialog)), primary_button("刪除", Some(Message::DialogSubmit))],
    )
}

// ───────────────────────────── 下載完成後 ─────────────────────────────

/// 全部下載完成後的動作，倒數確認（qBittorrent `ShutdownConfirmDialog`）：預設按鈕是「取消」
/// （Enter 是取消），倒數結束就執行；只有「結束」可以勾「不要再顯示」。
fn auto_action_confirm(
    action: crate::power::AutoAction,
    remaining: u32,
    dont_show_again: bool,
) -> Element<'static, Message> {
    let (title, message, now) = action.confirm_texts();
    let mut content = column![
        row![icon(Icon::Warning, size::ICON, IconTone::Status(StatusGroup::Stalled)), body(message),]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
        body(format!("{remaining} 秒內可以取消。")),
    ]
    .spacing(size::SPACE_3);
    if action == crate::power::AutoAction::Exit {
        content = content.push(check_box_owned(
            "不要再顯示（下次直接結束）".to_string(),
            dont_show_again,
            Some(Box::new(Message::AutoActionDontShow)),
        ));
    }
    frame(
        title,
        content.into(),
        vec![secondary_button(now, Some(Message::AutoActionNow)), primary_button("取消", Some(Message::CloseDialog))],
    )
}

// ───────────────────────────── 統計 ─────────────────────────────

/// 統計（qBittorrent `StatsDialog`）：使用者統計與 Tracker 統計，每次輪詢更新。qBittorrent 的
/// 快取統計與效能統計來自 libtorrent 的磁碟快取，librqbit 沒有，所以不列。
fn statistics(app: &App) -> Element<'_, Message> {
    let u = app.settings.units;
    let s = app.backend.statistics();
    let value = |f: &dyn Fn(&crate::backend::Statistics) -> String| {
        s.as_ref().map(f).unwrap_or_else(|| format::NO_DATA.to_string())
    };
    let row_of = |name: &'static str, v: String| -> Element<'static, Message> {
        row![label(name).width(Length::Fill), number(v),].spacing(size::SPACE_3).align_y(Alignment::Center).into()
    };
    let ratio = |s: &crate::backend::Statistics| {
        // 同 qBittorrent：上傳和下載都有資料才算。
        if s.all_time_download > 0 && s.all_time_upload > 0 {
            format!("{:.2}", s.all_time_upload as f64 / s.all_time_download as f64)
        } else {
            format::NO_DATA.to_string()
        }
    };
    let overload = |waiting: u32, s: &crate::backend::Statistics| {
        format!("{:.1}%", crate::backend::DiskStatistics::overload(waiting, s.connected_peers))
    };
    let content = column![
        column![
            section_title("使用者統計"),
            row_of("歷來上傳量", value(&|s| format::format_size(Some(s.all_time_upload), u))),
            row_of("歷來下載量", value(&|s| format::format_size(Some(s.all_time_download), u))),
            row_of("歷來分享率", value(&ratio)),
            row_of("這次浪費的量", value(&|s| format::format_size(Some(s.session_waste), u))),
            row_of("連線中的使用者", value(&|s| s.connected_peers.to_string())),
        ]
        .spacing(size::SPACE_2),
        column![
            section_title("效能統計"),
            row_of("寫入超載", value(&|s| overload(s.disk.peers_waiting_to_write, s))),
            row_of("讀取超載", value(&|s| overload(s.disk.peers_waiting_to_read, s))),
            row_of("緩衝區大小", value(&|s| format::format_size(Some(s.disk.buffered_bytes), u))),
            row_of("等待寫入的資料", value(&|s| format::format_size(Some(s.disk.queued_bytes), u))),
            row_of("佇列中的磁碟工作", value(&|s| s.disk.queued_jobs.to_string())),
            row_of("每個工作的平均時間", value(&|s| format::format_micros(s.disk.average_job_micros))),
            row_of("要求的延遲", value(&|s| format::format_micros(s.disk.request_latency_micros))),
            note("「超載」是連線中的使用者有幾成在等磁碟；經常不是 0%，表示磁碟跟不上。「要求的延遲」是把要上傳的資料讀出來花的時間。"),
        ]
        .spacing(size::SPACE_2),
        column![section_title("Tracker 統計"), row_of("正在宣告的 tracker", value(&|s| s.queued_tracker_announces.to_string()))]
            .spacing(size::SPACE_2),
        note("「浪費的量」是重複收到的區塊與沒通過雜湊檢查的分塊。歷來的量跨重新啟動累加，只計算 torrent 的資料。"),
    ]
    .spacing(size::SPACE_4);
    frame("統計", tall_content(app, content.into()), vec![primary_button("關閉", Some(Message::CloseDialog))])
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
            // 同 qBittorrent 的「關於」：DB-IP 資料庫的授權要求標示出處。
            note("解析 peer 的國家／地區使用 DB-IP 的免費 IP to Country Lite 資料庫（https://db-ip.com/），授權為 CC BY 4.0。"),
            note("其他第三方套件的授權全文見 THIRD_PARTY_LICENSES.md（用 --install 安裝時放在 ~/.local/share/doc/qbt-rs/）。"),
        ]
        .spacing(size::SPACE_2)
        .into(),
        vec![primary_button("關閉", Some(Message::CloseDialog))],
    )
}
