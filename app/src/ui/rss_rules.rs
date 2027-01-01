// qbt-rs — RSS 下載器（自動下載規則編輯器）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面照 qBittorrent src/gui/rss/automatedrssdownloader.ui：左邊是規則清單（新增、刪除、改名、複製），
// 中間是規則內容與「套用到這些 feed」，右邊是「符合的 RSS 文章」預覽，最下面只有「關閉」按鈕。
// 欄位說明照原版的 tooltip，改成直接顯示在欄位下面（不只靠滑鼠停留）；樣式有誤時在欄位下面
// 顯示警告圖示＋說明（ui-ux-pro-max「Error Placement」：錯誤放在欄位旁邊）。

use iced::widget::{button, checkbox, column, container, row, scrollable, space, text_input, tooltip, Column};
use iced::{Alignment, Element, Length};

use crate::app::{editor_feeds, App, Message, RuleEditor, RuleInline, RuleMessage, DIALOG_INPUT_ID, MAX_IGNORE_DAYS};
use crate::model::StatusGroup;
use crate::rss::rule::{is_valid_episode_filter, validate_expression, Rule};
use crate::theme::{self, size, IconTone};

use super::dialogs::{browse, frame_sized, labeled, segment};
use super::focusable::{focusable, group, Kind};
use super::icons::{icon, Icon};
use super::widgets::{body, ellipsize, icon_button, label, note, primary_button, secondary_button, small, tip, vline};
use crate::app::pickers::{Pick, PickWhat, JSON_FILES};

fn msg(m: RuleMessage) -> Message {
    Message::RuleEditor(m)
}

pub fn view<'a>(app: &'a App, editor: &'a RuleEditor) -> Element<'a, Message> {
    let mut content: Column<'a, Message> = column![].spacing(size::SPACE_3);
    if !app.rss.settings.auto_download {
        content = content.push(
            row![
                icon(Icon::Info, size::ICON, IconTone::Secondary),
                small("RSS torrent 自動下載目前是關閉的，規則不會自動執行；可以在「工具 → 設定」的 RSS 區塊開啟。")
                    .style(theme::text_secondary),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    if let Some(inline) = &editor.inline {
        content = content.push(inline_row(editor, inline));
    }
    content = content.push(
        row![
            // 有鍵盤焦點的清單畫 2px accent 焦點框（←／→ 切換）。
            container(rule_list(app, editor))
                .width(Length::Fixed(size::RULE_LIST_WIDTH))
                .height(Length::Fill)
                .padding(size::SPACE_1)
                .style(theme::focus_frame(theme::Surface::Panel, !editor.focus_feeds && !app.widget_focus)),
            vline(),
            container(definition(editor)).width(Length::Fill).height(Length::Fill),
            vline(),
            container(feed_list(app, editor))
                .width(Length::Fixed(size::RULE_SIDE_WIDTH))
                .height(Length::Fill)
                .padding(size::SPACE_1)
                .style(theme::focus_frame(theme::Surface::Panel, editor.focus_feeds && !app.widget_focus)),
            vline(),
            container(matching(editor)).width(Length::Fixed(size::RULE_SIDE_WIDTH)).height(Length::Fill),
        ]
        .spacing(size::SPACE_3)
        .height(Length::Fixed(size::RULE_EDITOR_HEIGHT)),
    );
    // 匯入／匯出（qBittorrent 的 JSON 格式）。
    let no_path = editor.io_path.trim().is_empty();
    let pick = |title, what, then| {
        Message::Pick(Pick::new(title, what, "", |p| msg(RuleMessage::IoPath(p))).and_then(msg(then)))
    };
    let mut io = column![row![
        small("匯入／匯出規則（JSON 檔的完整路徑）").style(theme::text_secondary),
        text_input(&crate::platform::example_path("rss-rules.json"), &editor.io_path)
            .on_input(|v| msg(RuleMessage::IoPath(v)))
            .font(theme::FONT_UI)
            .size(size::TEXT_BODY)
            .padding([size::SPACE_1 + 2.0, size::SPACE_2])
            .width(Length::Fill)
            .style(theme::text_field),
        secondary_button(
            "瀏覽…",
            Some(Message::Pick(Pick::new("選擇規則檔", PickWhat::File(Some(JSON_FILES)), &editor.io_path, |p| {
                msg(RuleMessage::IoPath(p))
            })))
        ),
        // 還沒填路徑時，直接從檔案對話框選（同 qBittorrent）。
        secondary_button(
            if no_path { "匯入…" } else { "匯入" },
            Some(if no_path {
                pick("匯入規則", PickWhat::File(Some(JSON_FILES)), RuleMessage::Import)
            } else {
                msg(RuleMessage::Import)
            })
        ),
        secondary_button(
            match (editor.selection().is_empty(), no_path) {
                (true, true) => "匯出全部…",
                (true, false) => "匯出全部",
                (false, true) => "匯出選取的…",
                (false, false) => "匯出選取的",
            },
            Some(if no_path {
                pick("匯出規則", PickWhat::Save(JSON_FILES), RuleMessage::Export)
            } else {
                msg(RuleMessage::Export)
            }),
        ),
    ]
    .spacing(size::SPACE_2)
    .align_y(Alignment::Center)]
    .spacing(size::SPACE_1);
    match &editor.io_message {
        Some(Ok(text)) => {
            io = io.push(
                row![
                    icon(Icon::CircleCheck, size::ICON_SMALL, IconTone::Status(StatusGroup::Seeding)),
                    small(text.clone()).style(theme::status_text(StatusGroup::Seeding))
                ]
                .spacing(size::SPACE_1)
                .align_y(Alignment::Center),
            );
        }
        Some(Err(text)) => io = io.push(error_line(text.clone())),
        None => {}
    }
    content = content.push(io);
    content = content.push(note(crate::platform::shortcuts(
        "鍵盤（輸入框以外）：↑↓ 移動、Shift+↑↓ 多選、Ctrl+A 全選、←→ 切換規則清單與 feed 清單、空白鍵勾選、Ctrl+N 新增規則、F2 重新命名、Delete 刪除、Esc 關閉。滑鼠：Ctrl＋按多選。",
    )));
    frame_sized(
        "RSS 下載器",
        content.into(),
        vec![primary_button("關閉", Some(msg(RuleMessage::Close)))],
        size::RULE_EDITOR_WIDTH,
    )
}

fn section_title(title: &str) -> Element<'_, Message> {
    small(title).font(theme::FONT_UI_MEDIUM).style(theme::text_secondary).into()
}

/// 對話框裡的名稱輸入列或確認列。
fn inline_row<'a>(editor: &'a RuleEditor, inline: &'a RuleInline) -> Element<'a, Message> {
    let current = editor.current().map_or("", |r| r.name.as_str());
    let line: Element<'a, Message> = match inline {
        RuleInline::New(value) | RuleInline::Rename(value) | RuleInline::Clone(value) => {
            let caption = match inline {
                RuleInline::New(_) => "新規則的名稱",
                RuleInline::Rename(_) => "規則的新名稱",
                _ => "複製出來的規則名稱",
            };
            let mut col = column![row![
                small(caption).style(theme::text_secondary),
                text_input("", value)
                    .id(DIALOG_INPUT_ID)
                    .on_input(|v| msg(RuleMessage::InlineValue(v)))
                    .on_submit(msg(RuleMessage::InlineSubmit))
                    .font(theme::FONT_UI)
                    .size(size::TEXT_BODY)
                    .padding([size::SPACE_1 + 2.0, size::SPACE_2])
                    .width(Length::Fixed(280.0))
                    .style(theme::text_field),
                primary_button("確定", Some(msg(RuleMessage::InlineSubmit))),
                secondary_button("取消", Some(msg(RuleMessage::InlineCancel))),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)]
            .spacing(size::SPACE_1);
            if let Some(error) = &editor.inline_error {
                col = col.push(error_line(error.clone()));
            }
            col.into()
        }
        RuleInline::ConfirmDelete | RuleInline::ConfirmClearEpisodes => {
            let count = editor.selection().len();
            let question = match (*inline == RuleInline::ConfirmDelete, count > 1) {
                (true, false) => format!("確定要刪除規則「{current}」嗎？"),
                (true, true) => format!("確定要刪除選取的 {count} 條規則嗎？"),
                (false, false) => format!("確定要清除規則「{current}」已下載的集數清單嗎？之後同一集會再下載一次。"),
                (false, true) => format!("確定要清除選取的 {count} 條規則已下載的集數清單嗎？之後同一集會再下載一次。"),
            };
            let action = if *inline == RuleInline::ConfirmDelete { "刪除" } else { "清除" };
            row![
                icon(Icon::Warning, size::ICON, IconTone::Status(StatusGroup::Stalled)),
                body(question).width(Length::Fill),
                primary_button(action, Some(msg(RuleMessage::InlineSubmit))),
                secondary_button("取消", Some(msg(RuleMessage::InlineCancel))),
            ]
            .spacing(size::SPACE_2)
            .align_y(Alignment::Center)
            .into()
        }
    };
    container(line)
        .padding([size::SPACE_2, size::SPACE_3])
        .width(Length::Fill)
        .style(theme::surface(theme::Surface::Panel))
        .into()
}

/// 欄位下面的錯誤說明：警告圖示＋錯誤色文字（不只靠顏色）。
fn error_line<'a>(text: String) -> Element<'a, Message> {
    row![
        icon(Icon::Warning, size::ICON_SMALL, IconTone::Status(StatusGroup::Error)),
        small(text).style(theme::status_text(StatusGroup::Error)),
    ]
    .spacing(size::SPACE_1)
    .align_y(Alignment::Center)
    .into()
}

// ───────────────────────────── 規則清單 ─────────────────────────────

fn rule_list<'a>(app: &'a App, editor: &'a RuleEditor) -> Element<'a, Message> {
    let has = editor.selected.is_some();
    let header = row![
        section_title("下載規則"),
        space().width(Length::Fill),
        icon_button(Icon::Plus, "新增規則…（Ctrl+N）", Some(msg(RuleMessage::Add))),
        icon_button(Icon::Trash, "刪除規則…（Delete）", has.then(|| msg(RuleMessage::Delete))),
        icon_button(Icon::Pencil, "重新命名規則…（F2）", has.then(|| msg(RuleMessage::Rename))),
        icon_button(Icon::Copy, "複製成新規則…（新規則預設停用）", has.then(|| msg(RuleMessage::Clone))),
    ]
    .spacing(2.0)
    .align_y(Alignment::Center);

    let mut list: Column<'_, Message> = column![].spacing(1.0);
    let selection = editor.selection();
    for (index, rule) in editor.rules.iter().enumerate() {
        let selected = selection.contains(&index);
        let available = size::RULE_LIST_WIDTH - size::SPACE_2 * 2.0 - 28.0;
        let (shown, cut) = ellipsize(&rule.name, available, size::TEXT_TABLE, false);
        let name = if rule.enabled {
            label(shown.into_owned())
        } else {
            label(shown.into_owned()).style(theme::text_secondary)
        };
        let face = button(container(name).center_y(Length::Fill))
            .width(Length::Fill)
            .height(Length::Fixed(size::SIDEBAR_ITEM_HEIGHT))
            .padding([0.0, size::SPACE_1])
            .style(theme::sidebar_item(selected))
            // Ctrl＋按：加入或移出多選；一般按：只選這一條。
            .on_press(msg(if app.modifiers().command() {
                RuleMessage::ToggleMark(index)
            } else {
                RuleMessage::Select(index)
            }));
        let state = if rule.enabled { "已啟用" } else { "已停用" };
        let hint =
            if cut { format!("{}（{state}）", rule.name) } else { format!("勾選表示啟用（目前{state}）") };
        list = list.push(
            row![
                focusable(
                    checkbox(rule.enabled)
                        .on_toggle(move |v| msg(RuleMessage::ToggleEnabled(index, v)))
                        .size(size::ICON)
                        .style(theme::check),
                    Kind::Check
                )
                .checked(rule.enabled)
                .name(format!("啟用「{}」", rule.name)),
                tip(face, hint, tooltip::Position::Right),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
    }
    if editor.rules.is_empty() {
        list = list.push(note("還沒有規則。按右上角的 ＋ 新增一條。"));
    }
    column![header, scrollable(group(list)).height(Length::Fill).style(theme::scrollbar)].spacing(size::SPACE_2).into()
}

// ───────────────────────────── 規則內容 ─────────────────────────────

fn field<'a>(
    value: &'a str,
    placeholder: &'a str,
    on_input: fn(String) -> Message,
    width: Length,
    mono: bool,
) -> Element<'a, Message> {
    text_input(placeholder, value)
        .on_input(on_input)
        .font(if mono { theme::FONT_MONO } else { theme::FONT_UI })
        .size(size::TEXT_BODY)
        .padding([size::SPACE_1 + 2.0, size::SPACE_2])
        .width(width)
        .style(theme::text_field)
        .into()
}

fn definition<'a>(editor: &'a RuleEditor) -> Element<'a, Message> {
    if editor.multi() {
        // 同 qBittorrent：選了多條規則時不能編輯內容，只能刪除、清除集數、匯出或啟用／停用。
        return container(
            column![
                body(format!("選了 {} 條規則", editor.selection().len())),
                note("一次只能編輯一條規則。可以一起刪除（Delete）、清除已下載的集數，或匯出選取的規則。"),
                row![
                    secondary_button("刪除選取的規則", Some(msg(RuleMessage::Delete))),
                    secondary_button("清除已下載的集數", Some(msg(RuleMessage::ClearEpisodes))),
                ]
                .spacing(size::SPACE_2),
            ]
            .spacing(size::SPACE_2)
            .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    }
    let Some(rule) = editor.current() else {
        return container(
            column![body("選一條規則來編輯，或新增一條規則"), primary_button("新增規則…", Some(msg(RuleMessage::Add)))]
                .spacing(size::SPACE_2)
                .align_x(Alignment::Center),
        )
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    };

    let pattern_help = if rule.use_regex {
        "正規表示式模式：Rust regex 語法，不分大小寫；不支援回溯參照與環視。"
    } else {
        "萬用字元模式：? 代表任一個字元、* 代表任意長度的文字；空白表示「而且」（每個詞都要出現，順序不拘），| 表示「或」。順序重要時用 * 代替空白。"
    };
    let mut must = column![labeled(
        "必須包含",
        field(&rule.must_contain, "", |v| msg(RuleMessage::MustContain(v)), Length::Fill, false)
    )]
    .spacing(size::SPACE_1);
    if let Err(error) = validate_expression(&rule.must_contain, rule.use_regex) {
        must = must.push(error_line(expression_error(error)));
    }
    let mut must_not = column![labeled(
        "不能包含",
        field(&rule.must_not_contain, "", |v| msg(RuleMessage::MustNotContain(v)), Length::Fill, false)
    )]
    .spacing(size::SPACE_1);
    if let Err(error) = validate_expression(&rule.must_not_contain, rule.use_regex) {
        must_not = must_not.push(error_line(expression_error(error)));
    }
    let mut episode = column![labeled(
        "集數篩選",
        field(&rule.episode_filter, "例如 1x2;8-15;30-;", |v| msg(RuleMessage::EpisodeFilter(v)), Length::Fill, true),
    )]
    .spacing(size::SPACE_1);
    if !is_valid_episode_filter(&rule.episode_filter) {
        episode = episode.push(error_line("格式不對：季數 x 集數，每段以分號結尾，例如 1x2;8-15;30-;".into()));
    }
    episode =
        episode.push(note("1x2;8-15;5;30-; 表示第一季的第 2、5 集、第 8 到 15 集，以及第 30 集之後（包含之後的季）。"));

    let last_match = match rule.last_match {
        Some(ms) => {
            let days = (crate::app::unix_ms() - ms).max(0) / 86_400_000;
            format!("上次符合：{days} 天前")
        }
        None => "上次符合：還沒有".to_string(),
    };
    let episodes = rule.previously_matched.len();

    let numbers = row![
        labeled(
            "優先度（小的先比對）",
            field(&editor.priority, "0", |v| msg(RuleMessage::Priority(v)), Length::Fixed(88.0), true)
        ),
        labeled(
            "符合後幾天內略過（0 表示不略過）",
            field(&editor.ignore_days, "0", |v| msg(RuleMessage::IgnoreDays(v)), Length::Fixed(88.0), true),
        ),
    ]
    .spacing(size::SPACE_4);
    let mut number_errors: Column<'_, Message> = column![];
    if editor.priority.trim().parse::<i32>().map_or(true, |v| !(0..=crate::app::MAX_PRIORITY).contains(&v)) {
        number_errors =
            number_errors.push(error_line(format!("優先度請輸入 0 到 {} 的整數", crate::app::MAX_PRIORITY)));
    }
    let ignore = editor.ignore_days.trim();
    if !ignore.is_empty() && ignore.parse::<i32>().map_or(true, |v| !(0..=MAX_IGNORE_DAYS).contains(&v)) {
        number_errors = number_errors.push(error_line(format!("天數請輸入 0 到 {MAX_IGNORE_DAYS} 的整數")));
    }

    let stopped = rule.add_stopped;
    let params = column![
        section_title("Torrent 參數"),
        labeled("分類", field(&rule.category, "不設定分類", |v| msg(RuleMessage::Category(v)), Length::Fill, false)),
        labeled(
            "儲存到",
            browse(
                field(
                    &rule.save_path,
                    "空白：使用預設的下載資料夾",
                    |v| msg(RuleMessage::SavePath(v)),
                    Length::Fill,
                    false
                ),
                true,
                Pick::new("選擇儲存的資料夾", PickWhat::Folder, &rule.save_path, |p| msg(
                    RuleMessage::SavePath(p)
                ))
            )
        ),
        labeled(
            "加入後",
            segment(vec![
                ("依預設（開始）", stopped.is_none(), msg(RuleMessage::AddStopped(None))),
                ("開始下載", stopped == Some(false), msg(RuleMessage::AddStopped(Some(false)))),
                ("先停止", stopped == Some(true), msg(RuleMessage::AddStopped(Some(true)))),
            ]),
        ),
    ]
    .spacing(size::SPACE_2);

    let smart = column![
        focusable(
            checkbox(rule.smart_filter)
                .label("使用智慧集數篩選")
                .on_toggle(|v| msg(RuleMessage::SmartFilter(v)))
                .size(size::ICON)
                .text_size(size::TEXT_BODY)
                .font(theme::FONT_UI)
                .style(theme::check),
            Kind::Check
        )
        .checked(rule.smart_filter),
        note("依標題裡的集數（例如 S01E05、2017.01.31）避免重複下載同一集；認不出集數的文章不下載。"),
        small(format!("{last_match}・已下載的集數：{episodes} 集")).style(theme::text_secondary),
        row![secondary_button("清除已下載的集數…", (episodes > 0).then(|| msg(RuleMessage::ClearEpisodes)))],
    ]
    .spacing(size::SPACE_1);

    scrollable(
        column![
            numbers,
            number_errors,
            focusable(
                checkbox(rule.use_regex)
                    .label("使用正規表示式")
                    .on_toggle(|v| msg(RuleMessage::UseRegex(v)))
                    .size(size::ICON)
                    .text_size(size::TEXT_BODY)
                    .font(theme::FONT_UI)
                    .style(theme::check),
                Kind::Check
            )
            .checked(rule.use_regex),
            must,
            must_not,
            note(pattern_help),
            episode,
            smart,
            params,
        ]
        .spacing(size::SPACE_3)
        .padding(iced::Padding { left: size::SPACE_1, right: size::SPACE_3, ..iced::Padding::ZERO }),
    )
    .height(Length::Fill)
    .style(theme::scrollbar)
    .into()
}

fn expression_error(detail: String) -> String {
    if detail.is_empty() {
        "樣式有誤，請檢查方括號是否成對".to_string()
    } else {
        format!("正規表示式有誤：{detail}")
    }
}

// ───────────────────────────── 套用的 feed ─────────────────────────────

fn feed_list<'a>(app: &'a App, editor: &'a RuleEditor) -> Element<'a, Message> {
    let Some(rule) = editor.current() else {
        return column![section_title("套用到這些 feed")].into();
    };
    let feeds = editor_feeds(&app.rss);
    let mut list: Column<'_, Message> = column![].spacing(size::SPACE_1);
    if feeds.is_empty() {
        list = list.push(note("還沒有訂閱任何 feed。"));
    }
    for (index, (name, url)) in feeds.into_iter().enumerate() {
        let on = applies(rule, &url);
        let cursor = editor.focus_feeds && !app.widget_focus && editor.feed_cursor == index;
        let available = size::RULE_SIDE_WIDTH - size::ICON - size::SPACE_4;
        let (shown, _) = ellipsize(&name, available, size::TEXT_TABLE, false);
        let target = url.clone();
        let item = focusable(
            checkbox(on)
                .label(shown.into_owned())
                .on_toggle(move |v| msg(RuleMessage::ToggleFeed(target.clone(), v)))
                .size(size::ICON)
                .text_size(size::TEXT_TABLE)
                .font(theme::FONT_UI)
                .style(theme::check),
            Kind::Check,
        )
        .checked(on);
        // 鍵盤游標所在的 feed：選取底色（同其他清單的游標列）。
        let item = container(item).width(Length::Fill).padding([2.0, size::SPACE_1]).style(theme::cursor_row(cursor));
        list = list.push(tip(item, format!("{name}\n{url}"), tooltip::Position::Left));
    }
    column![section_title("套用到這些 feed"), scrollable(group(list)).height(Length::Fill).style(theme::scrollbar)]
        .spacing(size::SPACE_2)
        .into()
}

fn applies(rule: &Rule, url: &str) -> bool {
    rule.feed_urls.iter().any(|u| u == url)
}

// ───────────────────────────── 符合的文章 ─────────────────────────────

fn matching(editor: &RuleEditor) -> Element<'_, Message> {
    let mut list: Column<'_, Message> = column![].spacing(size::SPACE_1);
    if editor.current().is_some() && editor.preview.is_empty() {
        list = list.push(note("目前沒有符合的文章。勾選要套用的 feed，並調整上面的條件。"));
    }
    let available = size::RULE_SIDE_WIDTH - size::SPACE_4 - size::SCROLLBAR;
    for (feed, titles) in &editor.preview {
        list = list.push(
            row![
                icon(Icon::Folder, size::ICON_SMALL, IconTone::Secondary),
                label(feed.clone()).font(theme::FONT_UI_MEDIUM)
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center),
        );
        for title in titles {
            let (shown, cut) = ellipsize(title, available, size::TEXT_TABLE, false);
            let line = container(small(shown.into_owned()))
                .padding(iced::Padding { left: size::SPACE_4, ..iced::Padding::ZERO });
            list = list.push(if cut { tip(line, title.clone(), tooltip::Position::Left) } else { line.into() });
        }
    }
    column![section_title("符合的 RSS 文章"), scrollable(group(list)).height(Length::Fill).style(theme::scrollbar)]
        .spacing(size::SPACE_2)
        .into()
}
