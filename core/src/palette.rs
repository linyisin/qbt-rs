// qbt-rs — 顏色 token：深淺兩套主題，桌面（app/src/theme.rs）與網頁（CSS 變數）共用
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 依據 CLAUDE.md「視覺風格規則 §1～§3」。對比度的測試在 app/src/theme.rs。顏色是 0xRRGGBB。

use crate::model::StatusGroup;

/// 一個狀態群組的兩階顏色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusColor {
    /// 狀態文字：同色系最深（深色主題為最亮）的一階，對背景 ≥ 4.5:1。
    pub text: u32,
    /// 圖示與進度條：對背景 ≥ 3:1。
    pub icon: u32,
}

/// 語意色 token。深淺兩套主題用同一組名稱，只換值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub is_dark: bool,

    // 背景層級：用深淺區分區塊，少畫框線。
    // 由低到高：base（選單列、工具列、狀態列）→ sidebar → panel（詳細面板）→ list（torrent 列表）
    // → elevated（選單、對話框、tooltip）。淺色主題越上層越白，深色主題越上層越亮。
    pub bg_base: u32,
    pub bg_sidebar: u32,
    pub bg_panel: u32,
    pub bg_list: u32,
    pub bg_header: u32,
    pub bg_elevated: u32,
    /// 滑鼠移過：中性底色（比 list 暗／亮一階）。
    pub bg_hover: u32,
    /// 選取列：accent 的淡底色（亮度與 hover 不同，不只差在色相）。
    pub bg_selected: u32,
    pub bg_input: u32,
    /// 進度條的軌道。
    pub bg_track: u32,

    pub text_primary: u32,
    pub text_secondary: u32,
    /// 停用的文字（WCAG 對停用元件不要求對比度）。
    pub text_disabled: u32,

    /// 唯一的強調色（藍）：只用在選取、焦點框、主要按鈕、連結。
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_pressed: u32,
    pub on_accent: u32,

    /// 1px 淡色分隔線。
    pub border_subtle: u32,
    /// 輸入框、核取方塊的外框（非文字元素，對背景 ≥ 3:1）。
    pub border_strong: u32,

    /// 八個狀態群組的顏色，順序同 `StatusGroup::ALL`。
    pub status: [StatusColor; 8],

    pub shadow: (u32, f32),
    /// 對話框後方的遮罩。
    pub scrim: (u32, f32),
}

impl StatusColor {
    const fn new(text: u32, icon: u32) -> Self {
        StatusColor { text, icon }
    }
}

/// 淺色主題。
pub static LIGHT: Palette = Palette {
    is_dark: false,
    bg_base: 0xE9EDF2,
    bg_sidebar: 0xF1F4F8,
    bg_panel: 0xF8FAFC,
    bg_list: 0xFFFFFF,
    bg_header: 0xF1F4F8,
    bg_elevated: 0xFFFFFF,
    bg_hover: 0xEDF1F5,
    bg_selected: 0xDBEAFE,
    bg_input: 0xFFFFFF,
    bg_track: 0xDDE3EA,
    text_primary: 0x0F172A,
    text_secondary: 0x475569,
    text_disabled: 0x94A3B8,
    accent: 0x1D4ED8,
    accent_hover: 0x1E40AF,
    accent_pressed: 0x1E3A8A,
    on_accent: 0xFFFFFF,
    border_subtle: 0xD5DBE3,
    border_strong: 0x7B8798,
    status: [
        StatusColor::new(0x1E40AF, 0x2563EB), // downloading：藍，與 accent 同色系
        StatusColor::new(0x14532D, 0x166534), // seeding：綠
        StatusColor::new(0x854D0E, 0xB45309), // stalled：琥珀
        StatusColor::new(0x475569, 0x64748B), // paused：中性灰
        StatusColor::new(0x5B6678, 0x738091), // queued：淺灰
        StatusColor::new(0x6B21A8, 0x9333EA), // checking：紫
        StatusColor::new(0x991B1B, 0xDC2626), // error：紅
        StatusColor::new(0x166534, 0x16904A), // completed：綠，比 seeding 淡
    ],
    shadow: (0x0F172A, 0.18),
    scrim: (0x0F172A, 0.40),
};

/// 深色主題：底色用深灰不用純黑；狀態色與強調色降低飽和度、提高亮度
/// （Material Design 深色主題指引），避免在暗底上刺眼。
pub static DARK: Palette = Palette {
    is_dark: true,
    bg_base: 0x141414,
    bg_sidebar: 0x191919,
    bg_panel: 0x1C1C1C,
    bg_list: 0x1F1F1F,
    bg_header: 0x191919,
    bg_elevated: 0x262626,
    bg_hover: 0x2A2A2A,
    bg_selected: 0x22324D,
    bg_input: 0x191919,
    bg_track: 0x383838,
    text_primary: 0xE6E6E6,
    text_secondary: 0xA8A8A8,
    text_disabled: 0x6E6E6E,
    accent: 0x8AB4F8,
    accent_hover: 0xA3C4FA,
    accent_pressed: 0x74A3F0,
    on_accent: 0x0B1B33,
    border_subtle: 0x303030,
    border_strong: 0x7A7A7A,
    status: [
        StatusColor::new(0x9CC0FA, 0x8AB4F8), // downloading
        StatusColor::new(0x8FD4A4, 0x6FC08A), // seeding
        StatusColor::new(0xEBC777, 0xE0B85C), // stalled
        StatusColor::new(0xB4B4B4, 0x9A9A9A), // paused
        StatusColor::new(0xA0A0A0, 0x808080), // queued
        StatusColor::new(0xCDB0F5, 0xBD98F0), // checking
        StatusColor::new(0xF5A3A3, 0xF08A8A), // error
        StatusColor::new(0xB0DEBD, 0xA5D6B4), // completed
    ],
    shadow: (0x000000, 0.50),
    scrim: (0x000000, 0.55),
};

impl Palette {
    /// 網頁用的 CSS 變數：`--bg-base: #e9edf2;`、`--status-error-text: …`。
    pub fn css(&self) -> String {
        let solid = [
            ("bg-base", self.bg_base),
            ("bg-sidebar", self.bg_sidebar),
            ("bg-panel", self.bg_panel),
            ("bg-list", self.bg_list),
            ("bg-header", self.bg_header),
            ("bg-elevated", self.bg_elevated),
            ("bg-hover", self.bg_hover),
            ("bg-selected", self.bg_selected),
            ("bg-input", self.bg_input),
            ("bg-track", self.bg_track),
            ("text-primary", self.text_primary),
            ("text-secondary", self.text_secondary),
            ("text-disabled", self.text_disabled),
            ("accent", self.accent),
            ("accent-hover", self.accent_hover),
            ("accent-pressed", self.accent_pressed),
            ("on-accent", self.on_accent),
            ("border-subtle", self.border_subtle),
            ("border-strong", self.border_strong),
        ];
        let mut css: String = solid
            .iter()
            .map(|(name, color)| format!("--{name}:#{color:06x};"))
            .collect();
        for (group, color) in StatusGroup::ALL.iter().zip(self.status) {
            let name = group.name();
            css += &format!(
                "--{name}-text:#{:06x};--{name}-icon:#{:06x};",
                color.text, color.icon
            );
        }
        for (name, (rgb, alpha)) in [("shadow", self.shadow), ("scrim", self.scrim)] {
            css += &format!(
                "--{name}:rgba({},{},{},{alpha});",
                rgb >> 16,
                rgb >> 8 & 0xff,
                rgb & 0xff
            );
        }
        css + if self.is_dark {
            "color-scheme:dark;"
        } else {
            "color-scheme:light;"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_has_every_color() {
        let css = LIGHT.css();
        for part in [
            "--bg-list:#ffffff;",
            "--accent:#1d4ed8;",
            "--error-icon:#dc2626;",
            "--scrim:rgba(15,23,42,0.4);",
        ] {
            assert!(css.contains(part), "{part} 不在 {css}");
        }
        assert_eq!(css.matches("--").count(), DARK.css().matches("--").count());
    }
}
