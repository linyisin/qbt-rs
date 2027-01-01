// qbt-rs — 共用的小元件與文字處理
// SPDX-License-Identifier: GPL-3.0-or-later

use std::borrow::Cow;
use std::time::Duration;

use iced::widget::text::Wrapping;
use iced::widget::{button, container, row, rule, space, text, tooltip, Rule, Text};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::model::{FileColumn, FileSort};
use crate::theme::{self, size, IconTone};

use super::focusable::{focusable, Kind};
use super::icons::{icon, Icon};

/// 表格與側欄用的文字（13px，不換行）。
pub fn label<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_TABLE).font(theme::FONT_UI).wrapping(Wrapping::None)
}

/// 內文（14px）。
pub fn body<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_BODY).font(theme::FONT_UI)
}

/// 表頭、次要資訊、狀態列（12px）。
pub fn small<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_SMALL).font(theme::FONT_UI).wrapping(Wrapping::None)
}

/// 說明文字（12px、次要文字色、會自動換行）：對話框裡較長的說明用。
pub fn note<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content)
        .size(size::TEXT_SMALL)
        .font(theme::FONT_UI)
        .wrapping(Wrapping::WordOrGlyph)
        .style(theme::text_secondary)
}

/// 標題（Medium 字重）。
pub fn heading<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_BODY).font(theme::FONT_UI_MEDIUM)
}

/// 數字（等寬字型，13px）。
pub fn number<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_TABLE).font(theme::FONT_MONO).wrapping(Wrapping::None)
}

/// 數字（等寬字型，12px）。
pub fn small_number<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(size::TEXT_SMALL).font(theme::FONT_MONO).wrapping(Wrapping::None)
}

/// 幫任何元件加上 tooltip。
pub fn tip<'a>(
    content: impl Into<Element<'a, Message>>,
    hint: impl text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    tooltip(content, container(small(hint)).padding([size::SPACE_1, size::SPACE_2]), position)
        .gap(size::SPACE_1)
        .delay(Duration::from_millis(theme::TOOLTIP_DELAY_MS))
        .style(theme::tooltip)
        .into()
}

/// 檔案清單可以點的表頭；目前排序的欄位有方向箭頭（不只靠顏色），做法同 torrent 列表。
pub fn file_header_cell<'a>(
    column: FileColumn,
    sort: FileSort,
    width: Length,
    padding: f32,
    on_press: fn(FileColumn) -> Message,
) -> Element<'a, Message> {
    let sorted = sort.column == column;
    let title = small(column.title()).font(theme::FONT_UI_MEDIUM);
    let glyph = if sort.descending { Icon::ChevronDown } else { Icon::ChevronUp };
    let arrow = sorted.then(|| icon(glyph, size::ICON_SMALL, IconTone::Secondary));
    let filler = space().width(Length::Fill);
    let content = if matches!(column, FileColumn::Size | FileColumn::Remaining | FileColumn::Availability) {
        row![].push(arrow).push(filler).push(title)
    } else {
        row![].push(title).push(filler).push(arrow)
    };
    let direction = match (sorted, sort.descending) {
        (false, _) => "",
        (true, false) => "（目前遞增，再按一次改成遞減）",
        (true, true) => "（目前遞減，再按一次改成遞增）",
    };
    let cell = tip(
        button(content.spacing(size::SPACE_1).align_y(Alignment::Center).height(Length::Fill))
            .width(width)
            .height(Length::Fixed(size::HEADER_HEIGHT))
            .padding([0.0, padding])
            .style(theme::header_cell)
            .on_press(on_press(column)),
        format!("依{}排序{direction}", column.title()),
        tooltip::Position::Bottom,
    );
    focusable(cell, Kind::Button).selected(sorted).ring_inside().into()
}

/// 工具列的純圖示按鈕。純圖示按鈕一定要有 tooltip 文字（CLAUDE.md §8）。
/// `on_press` 為 `None` 時按鈕停用，圖示變成停用色。
pub fn icon_button<'a>(glyph: Icon, hint: &'a str, on_press: Option<Message>) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let tone = if enabled { IconTone::Primary } else { IconTone::Disabled };
    let button = button(container(icon(glyph, size::ICON, tone)).center_x(Length::Fill).center_y(Length::Fill))
        .width(Length::Fixed(size::TOOLBAR_BUTTON))
        .height(Length::Fixed(size::TOOLBAR_BUTTON))
        .padding(0)
        .style(theme::toolbar_button)
        .on_press_maybe(on_press);
    let button = tip(button, crate::platform::shortcuts(hint), tooltip::Position::Bottom);
    focusable(button, Kind::Button).enabled(enabled).name(crate::platform::shortcuts(hint)).into()
}

/// 水平的 1px 分隔線。
pub fn hline<'a>() -> Rule<'a> {
    rule::horizontal(size::DIVIDER).style(theme::divider)
}

/// 垂直的 1px 分隔線。
pub fn vline<'a>() -> Rule<'a> {
    rule::vertical(size::DIVIDER).style(theme::divider)
}

/// 主要按鈕。
pub fn primary_button<'a>(caption: &'a str, on_press: Option<Message>) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let face = button(container(body(caption)).center_y(Length::Fill))
        .height(Length::Fixed(size::CONTROL_HEIGHT))
        .padding([0.0, size::SPACE_4])
        .style(theme::primary_button)
        .on_press_maybe(on_press);
    focusable(face, Kind::Button).enabled(enabled).into()
}

/// 次要按鈕。
pub fn secondary_button<'a>(caption: &'a str, on_press: Option<Message>) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let face = button(container(body(caption)).center_y(Length::Fill))
        .height(Length::Fixed(size::CONTROL_HEIGHT))
        .padding([0.0, size::SPACE_4])
        .style(theme::secondary_button)
        .on_press_maybe(on_press);
    focusable(face, Kind::Button).enabled(enabled).into()
}

/// 估計一個字元在介面字型下的寬度（以 em 為單位）。
///
/// iced 0.14 的文字元件沒有省略號功能，也沒有對外的量測 API 可以在 `view` 裡使用，
/// 所以用字元類別的平均寬度估計。數值偏保守（寧可多截一點），外層容器另外有 clip 保底。
fn char_em(c: char, mono: bool) -> f32 {
    let wide = matches!(c as u32,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF |
        0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD);
    if wide {
        return 1.0;
    }
    if mono {
        return 0.6;
    }
    match c {
        ' ' => 0.26,
        'i' | 'j' | 'l' | '!' | '|' | '\'' | '.' | ',' | ':' | ';' => 0.28,
        'f' | 't' | 'r' | 'I' | '(' | ')' | '[' | ']' | '/' | '\\' | '-' => 0.37,
        'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.88,
        'A'..='Z' => 0.68,
        '0'..='9' => 0.58,
        _ => 0.57,
    }
}

/// 估計整段文字的寬度（像素）。
pub fn text_width(content: &str, font_px: f32, mono: bool) -> f32 {
    content.chars().map(|c| char_em(c, mono)).sum::<f32>() * font_px
}

/// 文字超過 `max_px` 時截斷並加上省略號。回傳的 `bool` 表示有沒有截斷（有的話要加 tooltip 顯示全文）。
pub fn ellipsize(content: &str, max_px: f32, font_px: f32, mono: bool) -> (Cow<'_, str>, bool) {
    if max_px <= 0.0 {
        return (Cow::Borrowed(""), !content.is_empty());
    }
    if text_width(content, font_px, mono) <= max_px {
        return (Cow::Borrowed(content), false);
    }
    let ellipsis_px = char_em('…', mono).max(0.9) * font_px;
    let budget = max_px - ellipsis_px;
    let mut used = 0.0;
    let mut end = 0;
    for (index, c) in content.char_indices() {
        let w = char_em(c, mono) * font_px;
        if used + w > budget {
            break;
        }
        used += w;
        end = index + c.len_utf8();
    }
    let mut out = content[..end].trim_end().to_string();
    out.push('…');
    (Cow::Owned(out), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_untouched() {
        let (out, cut) = ellipsize("ubuntu.iso", 500.0, 13.0, false);
        assert_eq!(out, "ubuntu.iso");
        assert!(!cut);
    }

    #[test]
    fn long_text_is_cut_with_ellipsis() {
        let name = "維基百科中文版離線資料庫 2026-10（Kiwix ZIM）";
        let (out, cut) = ellipsize(name, 120.0, 13.0, false);
        assert!(cut);
        assert!(out.ends_with('…'));
        assert!(out.chars().count() < name.chars().count());
        assert!(text_width(&out, 13.0, false) <= 120.0 + 0.5, "截斷後不能超過欄寬");
        assert!(name.starts_with(out.trim_end_matches('…')));
    }

    #[test]
    fn never_splits_a_multibyte_character() {
        // 每個寬度都要能安全切在字元邊界上（不能 panic）。
        let name = "紅樓夢 Hónglóumèng 🙂 第120回";
        for width in 0..300 {
            let (out, _) = ellipsize(name, width as f32, 13.0, false);
            assert!(out.is_char_boundary(out.len()));
        }
    }

    #[test]
    fn zero_width() {
        let (out, cut) = ellipsize("abc", 0.0, 13.0, false);
        assert_eq!(out, "");
        assert!(cut);
        let (out, cut) = ellipsize("", 0.0, 13.0, false);
        assert_eq!(out, "");
        assert!(!cut);
    }

    #[test]
    fn cjk_is_wider_than_ascii() {
        assert!(text_width("中文", 13.0, false) > text_width("ab", 13.0, false));
        assert_eq!(text_width("0123", 10.0, true), 24.0);
    }
}
