// qbt-rs — 設計系統：所有色值、字級、尺寸、元件樣式都集中在這個檔案
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 依據：
// - CLAUDE.md「視覺風格規則」（本專案的設計規範；與下列查詢結果衝突時以它為準）。
// - ui-ux-pro-max 的查詢結果（2026-11-17）：
//     STYLE       Data-Dense Dashboard（列的 hover 高亮、tooltip、最小留白）
//     COLORS      藍色主色 #1E40AF／#3B82F6、底色 #F8FAFC、卡片 #FFFFFF、次要文字 #475569、
//                 破壞性操作 #DC2626；建議的琥珀強調色不採用（CLAUDE.md 規定只有一個藍色強調色，
//                 琥珀只用在「停滯」狀態）
//     TYPOGRAPHY  建議 Fira Code／Fira Sans，不採用（CLAUDE.md 規定內嵌 Noto Sans TC，
//                 數字欄用等寬字型）；保留「資料用等寬字」的概念
//     chart       即時串流折線：緩衝最近 60–300 秒、線條除了顏色還要用線型與文字標示區分
//     ux          對比 4.5:1、每個可操作元件要有可見焦點框、支援多選批次操作
// - 元件裡不得寫死色碼或尺寸：一律取用這裡的 token。

use iced::font::{Family, Weight};
use iced::theme::Palette;
use iced::widget::{button, checkbox, container, progress_bar, rule, scrollable, svg, text, text_input};
use iced::{Background, Border, Color, Font, Shadow, Theme, Vector};

use crate::model::{Column, StatusGroup};

// ───────────────────────────── 字型 ─────────────────────────────

/// 內嵌字型檔（SIL OFL 1.1；授權檔在 app/assets/fonts/）。
pub const FONT_BYTES: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/NotoSansTC-Regular.otf"),
    include_bytes!("../assets/fonts/NotoSansTC-Medium.otf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Medium.ttf"),
];

/// 介面字型：Noto Sans TC Regular（400）。
pub const FONT_UI: Font = Font::with_name("Noto Sans TC");
/// 介面字型：Noto Sans TC Medium（500）。字重只用 Regular 與 Medium 兩種。
pub const FONT_UI_MEDIUM: Font = Font {
    family: Family::Name("Noto Sans TC"),
    weight: Weight::Medium,
    ..Font::DEFAULT
};
/// 數字欄字型：JetBrains Mono。
/// iced 0.14 的 `Font` 沒有 OpenType feature 欄位（已讀 iced_core/src/font.rs 確認），
/// 無法啟用 Noto Sans TC 的 tabular figures，所以數字改用等寬字型，避免速度跳動時左右抖動。
pub const FONT_MONO: Font = Font::with_name("JetBrains Mono");
pub const FONT_MONO_MEDIUM: Font = Font {
    family: Family::Name("JetBrains Mono"),
    weight: Weight::Medium,
    ..Font::DEFAULT
};

// ───────────────────────────── 尺寸 ─────────────────────────────

/// 字級與尺寸（單位：邏輯像素）。經驗值，要調整只改這裡。
pub mod size {
    /// 內文、對話框、設定頁。
    pub const TEXT_BODY: f32 = 14.0;
    /// 表格內容、側欄項目。
    pub const TEXT_TABLE: f32 = 13.0;
    /// 表頭、次要資訊、狀態列。
    pub const TEXT_SMALL: f32 = 12.0;
    /// 最小字級（不得更小）。
    pub const TEXT_MIN: f32 = 11.0;

    /// 表格列高。
    pub const ROW_HEIGHT: f32 = 28.0;
    /// 表頭高度。
    pub const HEADER_HEIGHT: f32 = 26.0;
    /// 工具列按鈕（正方形）。這是滑鼠操作的桌面工具，不採用手機的 44px 觸控目標。
    pub const TOOLBAR_BUTTON: f32 = 28.0;
    /// 列內進度條（位於名稱下方）。
    pub const PROGRESS_HEIGHT: f32 = 4.0;
    pub const PROGRESS_RADIUS: f32 = 2.0;

    /// 間距：4px 的倍數。
    pub const SPACE_1: f32 = 4.0;
    pub const SPACE_2: f32 = 8.0;
    pub const SPACE_3: f32 = 12.0;
    pub const SPACE_4: f32 = 16.0;
    pub const SPACE_6: f32 = 24.0;

    /// 圓角：控制項 6px、對話框 10px。
    pub const RADIUS_CONTROL: f32 = 6.0;
    pub const RADIUS_DIALOG: f32 = 10.0;

    /// 焦點框寬度（accent 色）。
    pub const FOCUS_RING: f32 = 2.0;
    /// 分隔線寬度。
    pub const DIVIDER: f32 = 1.0;

    pub const ICON: f32 = 16.0;
    pub const ICON_SMALL: f32 = 14.0;

    pub const MENU_BAR_HEIGHT: f32 = 28.0;
    pub const MENU_ITEM_HEIGHT: f32 = 28.0;
    pub const MENU_WIDTH: f32 = 240.0;
    pub const TOOLBAR_HEIGHT: f32 = 40.0;
    pub const STATUS_BAR_HEIGHT: f32 = 26.0;
    pub const TAB_BAR_HEIGHT: f32 = 30.0;
    pub const SIDEBAR_WIDTH: f32 = 212.0;
    pub const SIDEBAR_ITEM_HEIGHT: f32 = 26.0;
    /// RSS 分頁：feed 列表與文章列表的寬度（文章內容佔剩下的空間）。
    pub const RSS_FEED_LIST_WIDTH: f32 = 232.0;
    pub const RSS_ARTICLE_LIST_WIDTH: f32 = 380.0;
    /// 搜尋外掛對話框的寬度。
    pub const SEARCH_PLUGINS_WIDTH: f32 = 640.0;
    /// 「製作 torrent」對話框：寬度、內容最高多高（超過就捲動）、多行輸入框的高度。
    pub const CREATOR_WIDTH: f32 = 640.0;
    pub const CREATOR_MAX_HEIGHT: f32 = 560.0;
    pub const CREATOR_EDITOR_HEIGHT: f32 = 72.0;
    /// 「HTTP 來源」分頁的網址輸入框寬度。
    pub const WEB_SEED_INPUT_WIDTH: f32 = 420.0;
    /// RSS 下載器：對話框大小、規則清單與兩個側欄的寬度。
    pub const RULE_EDITOR_WIDTH: f32 = 1100.0;
    pub const RULE_EDITOR_HEIGHT: f32 = 520.0;
    pub const RULE_LIST_WIDTH: f32 = 190.0;
    pub const RULE_SIDE_WIDTH: f32 = 200.0;
    /// 未讀文章前面的圓點直徑。
    pub const UNREAD_DOT: f32 = 6.0;
    pub const SEARCH_WIDTH: f32 = 220.0;
    pub const CONTROL_HEIGHT: f32 = 28.0;
    pub const DIALOG_WIDTH: f32 = 480.0;
    /// 設定對話框：左邊頁面清單＋右邊內容。
    pub const SETTINGS_DIALOG_WIDTH: f32 = 760.0;
    pub const SETTINGS_NAV_WIDTH: f32 = 140.0;
    /// 「分享限制」對話框：每一列有三段選擇＋數值欄。
    pub const SHARE_DIALOG_WIDTH: f32 = 560.0;
    /// 分享限制的數值欄。
    pub const SHARE_VALUE_WIDTH: f32 = 96.0;
    /// 設定頁裡和輸入框並排的下拉選單（例如郵件的加密方式）。
    pub const SETTINGS_CHOICE_WIDTH: f32 = 180.0;
    /// 設定頁裡跟在數值後面的單位下拉選單（例如記錄檔備份的「天／個月／年」）。
    pub const SETTINGS_UNIT_WIDTH: f32 = 104.0;
    /// 鎖定畫面的卡片寬度。
    pub const LOCK_CARD_WIDTH: f32 = 360.0;
    /// 設定頁做種限制的核取方塊欄（最長的「不活動做種時間達到」放得下，三個數值欄對齊）。
    pub const SEEDING_LIMIT_LABEL_WIDTH: f32 = 200.0;

    /// 欄寬下限與調整把手的寬度。
    pub const COLUMN_MIN_WIDTH: f32 = 40.0;
    pub const RESIZE_HANDLE: f32 = 6.0;
    /// 儲存格左右內距。
    pub const CELL_PADDING: f32 = 8.0;
    /// 捲軸寬度。
    pub const SCROLLBAR: f32 = 10.0;

    /// 速度圖保留的秒數（ui-ux-pro-max chart：緩衝最近 60–300 秒）。
    pub const SPEED_HISTORY_SECS: usize = 300;
    pub const CHART_LINE: f32 = 1.5;
}

/// 過場動畫時間（毫秒）：只用在狀態改變時的淡入淡出，150–200ms。
pub const FADE_MS: u64 = 160;
/// tooltip 出現前的延遲（毫秒）。
pub const TOOLTIP_DELAY_MS: u64 = 400;

/// 應用程式圖示（通知區域、視窗）要產生的邊長（px）。通知區域常見 16／22／24／32，
/// 高 DPI 時會挑 48／64。
pub const APP_ICON_SIZES: [u32; 6] = [16, 22, 24, 32, 48, 64];
/// 安裝到桌面（hicolor 圖示主題）的應用程式圖示邊長（px）：選單、工作列、檔案管理員會挑合適的。
pub const INSTALL_ICON_SIZES: [u32; 8] = [16, 22, 24, 32, 48, 64, 128, 256];

/// 應用程式圖示的顏色：(底色, 箭頭)。用淺色主題的強調色，在深淺兩種面板上都清楚。
pub fn app_icon_colors() -> (Color, Color) {
    (LIGHT.accent, LIGHT.on_accent)
}

/// 欄位的預設寬度。
pub fn column_width(column: Column) -> f32 {
    match column {
        Column::QueuePosition => 44.0,
        Column::Name => 320.0,
        Column::Size | Column::TotalSize => 88.0,
        Column::Progress => 72.0,
        Column::Status => 132.0,
        Column::Seeds | Column::Peers => 84.0,
        Column::DlSpeed | Column::UpSpeed => 104.0,
        Column::DlLimit | Column::UpLimit => 104.0,
        Column::Eta => 96.0,
        Column::Ratio | Column::RatioLimit | Column::Popularity | Column::Availability => 80.0,
        Column::Category => 112.0,
        Column::Tags => 140.0,
        Column::AddDate | Column::SeedDate | Column::CreateDate | Column::SeenCompleteDate => 136.0,
        Column::Tracker => 200.0,
        Column::AmountDownloaded
        | Column::AmountUploaded
        | Column::AmountDownloadedSession
        | Column::AmountUploadedSession
        | Column::AmountLeft
        | Column::Completed => 104.0,
        Column::TimeElapsed => 160.0,
        Column::SavePath | Column::DownloadPath => 240.0,
        Column::LastActivity | Column::Reannounce => 104.0,
        Column::InfoHashV1 | Column::InfoHashV2 => 280.0,
        Column::Private => 60.0,
    }
}

// ───────────────────────────── 顏色 token ─────────────────────────────

/// 一個狀態群組的兩階顏色。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatusColor {
    /// 狀態文字：同色系最深（深色主題為最亮）的一階，對背景 ≥ 4.5:1。
    pub text: Color,
    /// 圖示與進度條：對背景 ≥ 3:1。
    pub icon: Color,
}

/// 語意色 token。深淺兩套主題用同一組名稱，只換值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub is_dark: bool,

    // 背景層級：用深淺區分區塊，少畫框線。
    // 由低到高：base（選單列、工具列、狀態列）→ sidebar → panel（詳細面板）→ list（torrent 列表）
    // → elevated（選單、對話框、tooltip）。淺色主題越上層越白，深色主題越上層越亮。
    pub bg_base: Color,
    pub bg_sidebar: Color,
    pub bg_panel: Color,
    pub bg_list: Color,
    pub bg_header: Color,
    pub bg_elevated: Color,
    /// 滑鼠移過：中性底色（比 list 暗／亮一階）。
    pub bg_hover: Color,
    /// 選取列：accent 的淡底色（亮度與 hover 不同，不只差在色相）。
    pub bg_selected: Color,
    pub bg_input: Color,
    /// 進度條的軌道。
    pub bg_track: Color,

    pub text_primary: Color,
    pub text_secondary: Color,
    /// 停用的文字（WCAG 對停用元件不要求對比度）。
    pub text_disabled: Color,

    /// 唯一的強調色（藍）：只用在選取、焦點框、主要按鈕、連結。
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_pressed: Color,
    pub on_accent: Color,

    /// 1px 淡色分隔線。
    pub border_subtle: Color,
    /// 輸入框、核取方塊的外框（非文字元素，對背景 ≥ 3:1）。
    pub border_strong: Color,

    /// 八個狀態群組的顏色，順序同 `StatusGroup::ALL`。
    pub status: [StatusColor; 8],

    pub shadow: Color,
    /// 對話框後方的遮罩。
    pub scrim: Color,
}

const fn hex(value: u32) -> Color {
    Color::from_rgb8((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

const fn status(text: u32, icon: u32) -> StatusColor {
    StatusColor { text: hex(text), icon: hex(icon) }
}

/// 淺色主題。
pub static LIGHT: Tokens = Tokens {
    is_dark: false,
    bg_base: hex(0xE9EDF2),
    bg_sidebar: hex(0xF1F4F8),
    bg_panel: hex(0xF8FAFC),
    bg_list: hex(0xFFFFFF),
    bg_header: hex(0xF1F4F8),
    bg_elevated: hex(0xFFFFFF),
    bg_hover: hex(0xEDF1F5),
    bg_selected: hex(0xDBEAFE),
    bg_input: hex(0xFFFFFF),
    bg_track: hex(0xDDE3EA),
    text_primary: hex(0x0F172A),
    text_secondary: hex(0x475569),
    text_disabled: hex(0x94A3B8),
    accent: hex(0x1D4ED8),
    accent_hover: hex(0x1E40AF),
    accent_pressed: hex(0x1E3A8A),
    on_accent: hex(0xFFFFFF),
    border_subtle: hex(0xD5DBE3),
    border_strong: hex(0x7B8798),
    status: [
        status(0x1E40AF, 0x2563EB), // downloading：藍，與 accent 同色系
        status(0x14532D, 0x166534), // seeding：綠
        status(0x854D0E, 0xB45309), // stalled：琥珀
        status(0x475569, 0x64748B), // paused：中性灰
        status(0x5B6678, 0x738091), // queued：淺灰
        status(0x6B21A8, 0x9333EA), // checking：紫
        status(0x991B1B, 0xDC2626), // error：紅
        status(0x166534, 0x16904A), // completed：綠，比 seeding 淡
    ],
    shadow: Color::from_rgba8(15, 23, 42, 0.18),
    scrim: Color::from_rgba8(15, 23, 42, 0.40),
};

/// 深色主題：底色用深灰不用純黑；狀態色與強調色降低飽和度、提高亮度
/// （Material Design 深色主題指引），避免在暗底上刺眼。
pub static DARK: Tokens = Tokens {
    is_dark: true,
    bg_base: hex(0x141414),
    bg_sidebar: hex(0x191919),
    bg_panel: hex(0x1C1C1C),
    bg_list: hex(0x1F1F1F),
    bg_header: hex(0x191919),
    bg_elevated: hex(0x262626),
    bg_hover: hex(0x2A2A2A),
    bg_selected: hex(0x22324D),
    bg_input: hex(0x191919),
    bg_track: hex(0x383838),
    text_primary: hex(0xE6E6E6),
    text_secondary: hex(0xA8A8A8),
    text_disabled: hex(0x6E6E6E),
    accent: hex(0x8AB4F8),
    accent_hover: hex(0xA3C4FA),
    accent_pressed: hex(0x74A3F0),
    on_accent: hex(0x0B1B33),
    border_subtle: hex(0x303030),
    border_strong: hex(0x7A7A7A),
    status: [
        status(0x9CC0FA, 0x8AB4F8), // downloading
        status(0x8FD4A4, 0x6FC08A), // seeding
        status(0xEBC777, 0xE0B85C), // stalled
        status(0xB4B4B4, 0x9A9A9A), // paused
        status(0xA0A0A0, 0x808080), // queued
        status(0xCDB0F5, 0xBD98F0), // checking
        status(0xF5A3A3, 0xF08A8A), // error
        status(0xB0DEBD, 0xA5D6B4), // completed
    ],
    shadow: Color::from_rgba8(0, 0, 0, 0.50),
    scrim: Color::from_rgba8(0, 0, 0, 0.55),
};

impl Tokens {
    /// 依 iced 主題的明暗取得對應的 token。
    pub fn of(theme: &Theme) -> &'static Tokens {
        if theme.extended_palette().is_dark {
            &DARK
        } else {
            &LIGHT
        }
    }

    pub fn for_dark(is_dark: bool) -> &'static Tokens {
        if is_dark {
            &DARK
        } else {
            &LIGHT
        }
    }

    /// 某個狀態群組的顏色（`status.downloading` 等）。
    pub fn status(&self, group: StatusGroup) -> StatusColor {
        let index = StatusGroup::ALL.iter().position(|g| *g == group).unwrap_or(0);
        self.status[index]
    }

    /// 下載速度的固定顏色（＝`status.downloading`）：狀態列、速度圖、詳細面板都用它。
    pub fn download(&self) -> StatusColor {
        self.status(StatusGroup::Downloading)
    }

    /// 上傳速度的固定顏色（＝`status.seeding`）。
    pub fn upload(&self) -> StatusColor {
        self.status(StatusGroup::Seeding)
    }

    /// 轉成 iced 的 `Theme`，讓沒有另外指定樣式的內建元件也有一致的基本配色。
    pub fn to_iced_theme(&self) -> Theme {
        let palette = Palette {
            background: self.bg_list,
            text: self.text_primary,
            primary: self.accent,
            success: self.status(StatusGroup::Seeding).icon,
            warning: self.status(StatusGroup::Stalled).icon,
            danger: self.status(StatusGroup::Error).icon,
        };
        let name = if self.is_dark { "qbt-rs 深色" } else { "qbt-rs 淺色" };
        Theme::custom(name.to_string(), palette)
    }
}

// ───────────────────────────── 對比度（WCAG 2.x） ─────────────────────────────

/// 相對亮度（WCAG 2.x 定義，sRGB）。
pub fn relative_luminance(color: Color) -> f32 {
    fn linear(channel: f32) -> f32 {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// 對比度 (L1 + 0.05) / (L2 + 0.05)，範圍 1–21。
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

// ───────────────────────────── 元件樣式 ─────────────────────────────

/// 版面區塊（背景層級）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Base,
    Sidebar,
    Panel,
    List,
    Header,
}

fn radius(value: f32) -> iced::border::Radius {
    iced::border::Radius::from(value)
}

/// 區塊底色。
pub fn surface(kind: Surface) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = Tokens::of(theme);
        let background = match kind {
            Surface::Base => t.bg_base,
            Surface::Sidebar => t.bg_sidebar,
            Surface::Panel => t.bg_panel,
            Surface::List => t.bg_list,
            Surface::Header => t.bg_header,
        };
        container::Style {
            text_color: Some(t.text_primary),
            background: Some(Background::Color(background)),
            ..container::Style::default()
        }
    }
}

/// 可取得鍵盤焦點的區塊外框：有焦點時畫 2px 的 accent 焦點框。
pub fn focus_frame(kind: Surface, focused: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = Tokens::of(theme);
        let mut style = surface(kind)(theme);
        style.border = Border {
            color: if focused { t.accent } else { Color::TRANSPARENT },
            width: size::FOCUS_RING,
            radius: radius(0.0),
        };
        style
    }
}

/// 選單、右鍵選單等浮層。
pub fn elevated(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        text_color: Some(t.text_primary),
        background: Some(Background::Color(t.bg_elevated)),
        border: Border { color: t.border_subtle, width: size::DIVIDER, radius: radius(size::RADIUS_CONTROL) },
        shadow: Shadow { color: t.shadow, offset: Vector::new(0.0, 4.0), blur_radius: 16.0 },
        ..container::Style::default()
    }
}

/// 對話框。
pub fn dialog(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        border: Border { color: t.border_subtle, width: size::DIVIDER, radius: radius(size::RADIUS_DIALOG) },
        shadow: Shadow { color: t.shadow, offset: Vector::new(0.0, 8.0), blur_radius: 32.0 },
        ..elevated(theme)
    }
}

/// 對話框後方的遮罩。
pub fn scrim(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        background: Some(Background::Color(t.scrim)),
        ..container::Style::default()
    }
}

/// tooltip。
/// 清單裡鍵盤游標所在的列：選取底色＋accent 框（同選單項目的鍵盤焦點）；其他列不加底色。
pub fn cursor_row(active: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = Tokens::of(theme);
        if !active {
            return container::Style::default();
        }
        container::Style {
            background: Some(Background::Color(t.bg_selected)),
            border: Border { color: t.accent, width: size::FOCUS_RING, radius: radius(size::RADIUS_CONTROL) },
            ..container::Style::default()
        }
    }
}

/// 未讀文章前面的圓點：主要文字色（不是狀態色，也不是 accent），搭配 Medium 字重，不只靠顏色表示。
pub fn unread_dot(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        background: Some(Background::Color(t.text_primary)),
        border: Border { radius: radius(size::UNREAD_DOT / 2.0), ..Border::default() },
        ..container::Style::default()
    }
}

pub fn tooltip(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        text_color: Some(t.text_primary),
        background: Some(Background::Color(t.bg_elevated)),
        border: Border { color: t.border_strong, width: size::DIVIDER, radius: radius(size::RADIUS_CONTROL) },
        shadow: Shadow { color: t.shadow, offset: Vector::new(0.0, 2.0), blur_radius: 8.0 },
        ..container::Style::default()
    }
}

/// 列內進度條的軌道與填色（填色用狀態色）。
pub fn progress(group: StatusGroup) -> impl Fn(&Theme) -> progress_bar::Style {
    move |theme| {
        let t = Tokens::of(theme);
        progress_bar::Style {
            background: Background::Color(t.bg_track),
            bar: Background::Color(t.status(group).icon),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(size::PROGRESS_RADIUS) },
        }
    }
}

/// 進度條：指定填色（詳細面板的整體進度、檔案進度用）。
pub fn progress_with(color: fn(&Tokens) -> Color) -> impl Fn(&Theme) -> progress_bar::Style {
    move |theme| {
        let t = Tokens::of(theme);
        progress_bar::Style {
            background: Background::Color(t.bg_track),
            bar: Background::Color(color(t)),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(size::PROGRESS_RADIUS) },
        }
    }
}

/// 1px 淡色分隔線。
pub fn divider(theme: &Theme) -> rule::Style {
    let t = Tokens::of(theme);
    rule::Style {
        color: t.border_subtle,
        radius: radius(0.0),
        fill_mode: rule::FillMode::Full,
        snap: true,
    }
}

pub fn text_primary(theme: &Theme) -> text::Style {
    text::Style { color: Some(Tokens::of(theme).text_primary) }
}

pub fn text_secondary(theme: &Theme) -> text::Style {
    text::Style { color: Some(Tokens::of(theme).text_secondary) }
}

pub fn text_accent(theme: &Theme) -> text::Style {
    text::Style { color: Some(Tokens::of(theme).accent) }
}

/// 狀態文字：同色系最深（深色主題為最亮）的一階。
pub fn status_text(group: StatusGroup) -> impl Fn(&Theme) -> text::Style {
    move |theme| text::Style { color: Some(Tokens::of(theme).status(group).text) }
}

/// 圖示顏色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconTone {
    Primary,
    Secondary,
    Disabled,
    Accent,
    OnAccent,
    Status(StatusGroup),
}

pub fn icon_color(t: &Tokens, tone: IconTone) -> Color {
    match tone {
        IconTone::Primary => t.text_primary,
        IconTone::Secondary => t.text_secondary,
        IconTone::Disabled => t.text_disabled,
        IconTone::Accent => t.accent,
        IconTone::OnAccent => t.on_accent,
        IconTone::Status(group) => t.status(group).icon,
    }
}

pub fn icon(tone: IconTone) -> impl Fn(&Theme, svg::Status) -> svg::Style {
    move |theme, _status| svg::Style { color: Some(icon_color(Tokens::of(theme), tone)) }
}

fn flat_button(background: Option<Color>, text_color: Color, border: Border) -> button::Style {
    button::Style {
        background: background.map(Background::Color),
        text_color,
        border,
        shadow: Shadow::default(),
        snap: true,
    }
}

fn control_border(color: Color, width: f32) -> Border {
    Border { color, width, radius: radius(size::RADIUS_CONTROL) }
}

/// 工具列的純圖示按鈕（一定要搭配 tooltip）。
pub fn toolbar_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let none = control_border(Color::TRANSPARENT, 0.0);
    match status {
        button::Status::Active => flat_button(None, t.text_primary, none),
        button::Status::Hovered => flat_button(Some(t.bg_hover), t.text_primary, control_border(t.border_subtle, size::DIVIDER)),
        button::Status::Pressed => flat_button(Some(t.bg_selected), t.text_primary, control_border(t.accent, size::DIVIDER)),
        button::Status::Disabled => flat_button(None, t.text_disabled, none),
    }
}

/// 主要按鈕（accent 底色）。
pub fn primary_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let border = control_border(Color::TRANSPARENT, 0.0);
    match status {
        button::Status::Active => flat_button(Some(t.accent), t.on_accent, border),
        button::Status::Hovered => flat_button(Some(t.accent_hover), t.on_accent, border),
        button::Status::Pressed => flat_button(Some(t.accent_pressed), t.on_accent, border),
        button::Status::Disabled => flat_button(Some(t.bg_track), t.text_disabled, border),
    }
}

/// 次要按鈕（外框）。
pub fn secondary_button(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let border = control_border(t.border_strong, size::DIVIDER);
    match status {
        button::Status::Active => flat_button(Some(t.bg_elevated), t.text_primary, border),
        button::Status::Hovered => flat_button(Some(t.bg_hover), t.text_primary, border),
        button::Status::Pressed => flat_button(Some(t.bg_selected), t.text_primary, control_border(t.accent, size::DIVIDER)),
        button::Status::Disabled => flat_button(Some(t.bg_elevated), t.text_disabled, control_border(t.border_subtle, size::DIVIDER)),
    }
}

/// 選單列上的根項目（檔案、編輯…）。
pub fn menu_root(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let border = control_border(Color::TRANSPARENT, 0.0);
    match status {
        button::Status::Active => flat_button(None, t.text_primary, border),
        button::Status::Hovered | button::Status::Pressed => flat_button(Some(t.bg_hover), t.text_primary, border),
        button::Status::Disabled => flat_button(None, t.text_disabled, border),
    }
}

/// 選單裡的項目。
/// 開著選單的根項目：固定用 hover 底色＋accent 下緣，讓使用者知道選單是從哪裡開出來的。
pub fn menu_root_open(theme: &Theme, _status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    flat_button(Some(t.bg_hover), t.text_primary, control_border(t.border_subtle, size::DIVIDER))
}

/// 鍵盤或滑鼠停在上面的選單項目（停用的項目維持停用樣式）。
/// 選單裡目前停的項目（鍵盤上下鍵，或滑鼠移過選單列的下拉選單）。這是鍵盤操作選單時的焦點，
/// 所以跟列表的游標列一樣用選取底色＋2px accent 焦點框（CLAUDE.md §8）；只用 `bg_hover` 的話，
/// 跟背景的差異遠低於 WCAG 1.4.11 的 3:1，深色主題幾乎看不出來。
pub fn menu_item_active(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    match status {
        button::Status::Disabled => flat_button(None, t.text_disabled, control_border(Color::TRANSPARENT, 0.0)),
        _ => flat_button(Some(t.bg_selected), t.text_primary, control_border(t.accent, size::FOCUS_RING)),
    }
}

pub fn menu_item(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let border = control_border(Color::TRANSPARENT, 0.0);
    match status {
        button::Status::Active => flat_button(None, t.text_primary, border),
        button::Status::Hovered => flat_button(Some(t.bg_hover), t.text_primary, border),
        button::Status::Pressed => flat_button(Some(t.bg_selected), t.text_primary, border),
        button::Status::Disabled => flat_button(None, t.text_disabled, border),
    }
}

/// 側欄的篩選項目。
pub fn sidebar_item(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = Tokens::of(theme);
        let border = control_border(Color::TRANSPARENT, 0.0);
        if selected {
            return flat_button(Some(t.bg_selected), t.text_primary, border);
        }
        match status {
            button::Status::Hovered | button::Status::Pressed => {
                flat_button(Some(t.bg_hover), t.text_primary, border)
            }
            _ => flat_button(None, t.text_primary, border),
        }
    }
}

/// 表頭儲存格。
pub fn header_cell(theme: &Theme, status: button::Status) -> button::Style {
    let t = Tokens::of(theme);
    let border = Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(0.0) };
    match status {
        button::Status::Hovered | button::Status::Pressed => {
            flat_button(Some(t.bg_hover), t.text_primary, border)
        }
        _ => flat_button(None, t.text_secondary, border),
    }
}

/// 表格的一列。選取＝accent 淡底；滑鼠移過＝中性底；鍵盤游標所在列＝2px accent 焦點框。
pub fn table_row(selected: bool, cursor: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = Tokens::of(theme);
        let background = if selected {
            Some(t.bg_selected)
        } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
            Some(t.bg_hover)
        } else {
            None
        };
        let border = Border {
            color: if cursor { t.accent } else { Color::TRANSPARENT },
            width: size::FOCUS_RING,
            radius: radius(0.0),
        };
        flat_button(background, t.text_primary, border)
    }
}

/// 詳細面板的分頁按鈕。
pub fn tab_button(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        let t = Tokens::of(theme);
        let border = Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(0.0) };
        if selected {
            return flat_button(Some(t.bg_panel), t.text_primary, border);
        }
        match status {
            button::Status::Hovered | button::Status::Pressed => {
                flat_button(Some(t.bg_hover), t.text_primary, border)
            }
            _ => flat_button(None, t.text_secondary, border),
        }
    }
}

/// 選取中的分頁下方的 accent 指示線。
pub fn tab_indicator(selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let t = Tokens::of(theme);
        container::Style {
            background: Some(Background::Color(if selected { t.accent } else { Color::TRANSPARENT })),
            ..container::Style::default()
        }
    }
}

/// 文字輸入框：有焦點時 2px accent 外框。
pub fn text_field(theme: &Theme, status: text_input::Status) -> text_input::Style {
    let t = Tokens::of(theme);
    let (border_color, border_width) = match status {
        text_input::Status::Focused { .. } => (t.accent, size::FOCUS_RING),
        text_input::Status::Hovered => (t.text_secondary, size::DIVIDER),
        _ => (t.border_strong, size::DIVIDER),
    };
    text_input::Style {
        background: Background::Color(t.bg_input),
        border: control_border(border_color, border_width),
        icon: t.text_secondary,
        placeholder: t.text_secondary,
        value: if matches!(status, text_input::Status::Disabled) { t.text_disabled } else { t.text_primary },
        selection: t.bg_selected,
    }
}

/// 多行輸入框（tracker 清單等），和單行的 `text_field` 同一套邊框與焦點框。
pub fn text_area(theme: &Theme, status: iced::widget::text_editor::Status) -> iced::widget::text_editor::Style {
    use iced::widget::text_editor::Status;
    let t = Tokens::of(theme);
    let (border_color, border_width) = match status {
        Status::Focused { .. } => (t.accent, size::FOCUS_RING),
        Status::Hovered => (t.text_secondary, size::DIVIDER),
        _ => (t.border_strong, size::DIVIDER),
    };
    iced::widget::text_editor::Style {
        background: Background::Color(t.bg_input),
        border: control_border(border_color, border_width),
        placeholder: t.text_secondary,
        value: if matches!(status, Status::Disabled) { t.text_disabled } else { t.text_primary },
        selection: t.bg_selected,
    }
}

/// 核取方塊。
pub fn check(theme: &Theme, status: checkbox::Status) -> checkbox::Style {
    let t = Tokens::of(theme);
    let (is_checked, hovered, disabled) = match status {
        checkbox::Status::Active { is_checked } => (is_checked, false, false),
        checkbox::Status::Hovered { is_checked } => (is_checked, true, false),
        checkbox::Status::Disabled { is_checked } => (is_checked, false, true),
    };
    let border_color = if disabled {
        t.text_disabled
    } else if is_checked || hovered {
        t.accent
    } else {
        t.border_strong
    };
    checkbox::Style {
        background: Background::Color(if is_checked && !disabled { t.accent } else { t.bg_input }),
        icon_color: if disabled { t.text_disabled } else { t.on_accent },
        border: Border { color: border_color, width: size::DIVIDER, radius: radius(4.0) },
        text_color: Some(if disabled { t.text_disabled } else { t.text_primary }),
    }
}

/// 捲軸：平常低調，移過或拖曳時加深。
pub fn scrollbar(theme: &Theme, status: scrollable::Status) -> scrollable::Style {
    let t = Tokens::of(theme);
    let (h_active, v_active) = match status {
        scrollable::Status::Active { .. } => (false, false),
        scrollable::Status::Hovered { is_horizontal_scrollbar_hovered, is_vertical_scrollbar_hovered, .. } => {
            (is_horizontal_scrollbar_hovered, is_vertical_scrollbar_hovered)
        }
        scrollable::Status::Dragged { is_horizontal_scrollbar_dragged, is_vertical_scrollbar_dragged, .. } => {
            (is_horizontal_scrollbar_dragged, is_vertical_scrollbar_dragged)
        }
    };
    let rail = |active: bool| scrollable::Rail {
        background: None,
        border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(size::SCROLLBAR / 2.0) },
        scroller: scrollable::Scroller {
            background: Background::Color(if active { t.text_secondary } else { t.border_strong }),
            border: Border { color: Color::TRANSPARENT, width: 0.0, radius: radius(size::SCROLLBAR / 2.0) },
        },
    };
    let mut style = scrollable::default(theme, status);
    style.container = container::Style::default();
    style.horizontal_rail = rail(h_active);
    style.vertical_rail = rail(v_active);
    style.gap = None;
    style
}

/// 列表與詳細面板之間的 pane_grid 分隔：平常是 1px 淡色線，移過時變成 accent
/// （非文字元素，對背景 ≥ 3:1），拖曳時加粗，讓使用者知道可以拖曳。
pub fn pane_grid(theme: &Theme) -> iced::widget::pane_grid::Style {
    let t = Tokens::of(theme);
    iced::widget::pane_grid::Style {
        hovered_region: iced::widget::pane_grid::Highlight {
            background: Background::Color(Color { a: 0.25, ..t.bg_selected }),
            border: Border { color: t.accent, width: size::FOCUS_RING, radius: radius(0.0) },
        },
        picked_split: iced::widget::pane_grid::Line { color: t.accent, width: size::FOCUS_RING },
        hovered_split: iced::widget::pane_grid::Line { color: t.accent, width: size::FOCUS_RING },
    }
}

/// 區塊之間 1px 間隙露出的底色，就是分隔線的顏色（pane_grid 的 spacing 用）。
pub fn divider_background(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style { background: Some(Background::Color(t.border_subtle)), ..container::Style::default() }
}

/// 詳細面板上方的分頁列（比面板低一階）。
pub fn tab_bar(theme: &Theme) -> container::Style {
    let t = Tokens::of(theme);
    container::Style {
        text_color: Some(t.text_primary),
        background: Some(Background::Color(t.bg_header)),
        ..container::Style::default()
    }
}

/// 下拉選單（檔案優先度等）：外觀同輸入框，開啟時 2px accent 外框。
pub fn pick_list(theme: &Theme, status: iced::widget::pick_list::Status) -> iced::widget::pick_list::Style {
    use iced::widget::pick_list::Status;
    let t = Tokens::of(theme);
    let (border_color, border_width) = match status {
        Status::Opened { .. } => (t.accent, size::FOCUS_RING),
        Status::Hovered => (t.text_secondary, size::DIVIDER),
        Status::Active => (t.border_strong, size::DIVIDER),
    };
    iced::widget::pick_list::Style {
        text_color: t.text_primary,
        placeholder_color: t.text_secondary,
        handle_color: t.text_secondary,
        background: Background::Color(t.bg_input),
        border: control_border(border_color, border_width),
    }
}

/// 下拉選單展開後的清單：選取項目用 accent 淡底（同列表的選取列）。
pub fn pick_list_menu(theme: &Theme) -> iced::overlay::menu::Style {
    let t = Tokens::of(theme);
    iced::overlay::menu::Style {
        background: Background::Color(t.bg_elevated),
        border: Border { color: t.border_subtle, width: size::DIVIDER, radius: radius(size::RADIUS_CONTROL) },
        text_color: t.text_primary,
        selected_text_color: t.text_primary,
        selected_background: Background::Color(t.bg_selected),
        shadow: Shadow { color: t.shadow, offset: Vector::new(0.0, 4.0), blur_radius: 16.0 },
    }
}

/// 速度圖的格線（比分隔線再淡一點也看得到，用 border_subtle）。
pub fn chart_grid(t: &Tokens) -> Color {
    t.border_subtle
}

/// iced_aw 右鍵選單的背景（不遮暗畫面）。
pub fn context_menu(_theme: &Theme, _status: iced_aw::style::Status) -> iced_aw::style::context_menu::Style {
    iced_aw::style::context_menu::Style { background: Background::Color(Color::TRANSPARENT) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 文字對背景的最低對比（WCAG 1.4.3）。
    const TEXT_MIN: f32 = 4.5;
    /// 圖示、進度條、焦點框等非文字元素的最低對比（WCAG 1.4.11）。
    const NON_TEXT_MIN: f32 = 3.0;

    fn themes() -> [(&'static str, &'static Tokens); 2] {
        [("淺色", &LIGHT), ("深色", &DARK)]
    }

    /// 內容會出現的所有背景（含 hover 與選取狀態）。
    fn backgrounds(t: &Tokens) -> [(&'static str, Color); 8] {
        [
            ("bg.base", t.bg_base),
            ("bg.sidebar", t.bg_sidebar),
            ("bg.panel", t.bg_panel),
            ("bg.list", t.bg_list),
            ("bg.header", t.bg_header),
            ("bg.elevated", t.bg_elevated),
            ("bg.hover", t.bg_hover),
            ("bg.selected", t.bg_selected),
        ]
    }

    fn assert_contrast(theme: &str, fg_name: &str, fg: Color, bg_name: &str, bg: Color, min: f32) {
        let ratio = contrast_ratio(fg, bg);
        assert!(
            ratio >= min,
            "{theme}主題：{fg_name} 對 {bg_name} 的對比度是 {ratio:.2}，低於 {min}"
        );
    }

    #[test]
    fn luminance_and_contrast_formula() {
        let black = Color::from_rgb8(0, 0, 0);
        let white = Color::from_rgb8(255, 255, 255);
        assert!((relative_luminance(black) - 0.0).abs() < 1e-6);
        assert!((relative_luminance(white) - 1.0).abs() < 1e-6);
        assert!((contrast_ratio(black, white) - 21.0).abs() < 1e-3);
        assert!((contrast_ratio(white, white) - 1.0).abs() < 1e-6);
        // WCAG 文件的常見例子：#767676 對白色約 4.54:1。
        let gray = Color::from_rgb8(0x76, 0x76, 0x76);
        assert!((contrast_ratio(gray, white) - 4.54).abs() < 0.02);
        // 與順序無關。
        assert_eq!(contrast_ratio(gray, white), contrast_ratio(white, gray));
    }

    #[test]
    fn text_is_readable_on_every_background() {
        for (name, t) in themes() {
            for (bg_name, bg) in backgrounds(t) {
                assert_contrast(name, "text.primary", t.text_primary, bg_name, bg, TEXT_MIN);
                assert_contrast(name, "text.secondary", t.text_secondary, bg_name, bg, TEXT_MIN);
            }
            assert_contrast(name, "text.primary", t.text_primary, "bg.input", t.bg_input, TEXT_MIN);
            assert_contrast(name, "text.secondary（placeholder）", t.text_secondary, "bg.input", t.bg_input, TEXT_MIN);
        }
    }

    #[test]
    fn status_text_is_readable_on_every_background() {
        for (name, t) in themes() {
            for group in StatusGroup::ALL {
                let color = t.status(group);
                for (bg_name, bg) in backgrounds(t) {
                    assert_contrast(name, &format!("{}（文字）", group.token()), color.text, bg_name, bg, TEXT_MIN);
                }
            }
        }
    }

    #[test]
    fn status_icons_and_bars_meet_non_text_contrast() {
        for (name, t) in themes() {
            for group in StatusGroup::ALL {
                let color = t.status(group);
                for (bg_name, bg) in backgrounds(t) {
                    assert_contrast(name, &format!("{}（圖示）", group.token()), color.icon, bg_name, bg, NON_TEXT_MIN);
                }
            }
        }
    }

    #[test]
    fn accent_works_as_focus_ring_button_and_link() {
        for (name, t) in themes() {
            for (bg_name, bg) in backgrounds(t) {
                assert_contrast(name, "accent（焦點框）", t.accent, bg_name, bg, NON_TEXT_MIN);
            }
            for (bg_name, bg) in [
                ("bg.base", t.bg_base),
                ("bg.sidebar", t.bg_sidebar),
                ("bg.panel", t.bg_panel),
                ("bg.list", t.bg_list),
                ("bg.elevated", t.bg_elevated),
            ] {
                assert_contrast(name, "accent（連結文字）", t.accent, bg_name, bg, TEXT_MIN);
            }
            for (state, bg) in [
                ("accent", t.accent),
                ("accent.hover", t.accent_hover),
                ("accent.pressed", t.accent_pressed),
            ] {
                assert_contrast(name, "on_accent", t.on_accent, state, bg, TEXT_MIN);
            }
        }
    }

    #[test]
    fn control_borders_meet_non_text_contrast() {
        for (name, t) in themes() {
            for (bg_name, bg) in [
                ("bg.base", t.bg_base),
                ("bg.sidebar", t.bg_sidebar),
                ("bg.panel", t.bg_panel),
                ("bg.list", t.bg_list),
                ("bg.elevated", t.bg_elevated),
                ("bg.input", t.bg_input),
            ] {
                assert_contrast(name, "border.strong", t.border_strong, bg_name, bg, NON_TEXT_MIN);
            }
        }
    }

    #[test]
    fn progress_bar_stands_out_from_its_track() {
        for (name, t) in themes() {
            for group in StatusGroup::ALL {
                let ratio = contrast_ratio(t.status(group).icon, t.bg_track);
                // 軌道是裝飾；填色對列背景已達 3:1，這裡只要求看得出與軌道的差別。
                assert!(ratio >= 1.5, "{name}主題：{} 的進度條與軌道對比 {ratio:.2} 太低", group.token());
            }
        }
    }

    #[test]
    fn selected_and_hover_differ_in_luminance() {
        for (name, t) in themes() {
            let list = relative_luminance(t.bg_list);
            let hover = relative_luminance(t.bg_hover);
            let selected = relative_luminance(t.bg_selected);
            assert!((hover - list).abs() > 0.005, "{name}：hover 要和列表底色有亮度差");
            assert!((selected - list).abs() > 0.005, "{name}：選取要和列表底色有亮度差");
            assert!((selected - hover).abs() > 0.005, "{name}：選取與 hover 不能只差在色相");
            // hover 比選取更接近列表底色（更淡一階）。
            assert!((hover - list).abs() < (selected - list).abs(), "{name}：hover 要比選取更淡");
        }
    }

    #[test]
    fn layers_get_lighter_towards_the_top() {
        for (name, t) in themes() {
            let l = |c| relative_luminance(c);
            assert!(l(t.bg_base) < l(t.bg_sidebar), "{name}：base < sidebar");
            assert!(l(t.bg_sidebar) < l(t.bg_panel), "{name}：sidebar < panel");
            assert!(l(t.bg_panel) < l(t.bg_list), "{name}：panel < list");
            assert!(l(t.bg_list) <= l(t.bg_elevated), "{name}：list <= elevated");
        }
    }

    #[test]
    fn dark_theme_is_dark_gray_not_black() {
        let [r, g, b, _] = DARK.bg_base.into_rgba8();
        assert!((0x12..=0x1E).contains(&r) && r == g && g == b, "深色底色要在 #121212–#1E1E1E 之間");
        assert!(DARK.is_dark && !LIGHT.is_dark);
        assert!(relative_luminance(DARK.text_primary) < 1.0, "深色主題的文字不用純白");
    }

    #[test]
    fn completed_is_lighter_than_seeding() {
        for (name, t) in themes() {
            let seeding = relative_luminance(t.status(StatusGroup::Seeding).icon);
            let completed = relative_luminance(t.status(StatusGroup::Completed).icon);
            assert!(completed > seeding, "{name}：completed 要比 seeding 淡");
        }
    }

    #[test]
    fn speed_colors_are_fixed_to_status_colors() {
        for (_, t) in themes() {
            assert_eq!(t.download(), t.status(StatusGroup::Downloading));
            assert_eq!(t.upload(), t.status(StatusGroup::Seeding));
        }
    }

    #[test]
    fn tokens_follow_iced_theme_mode() {
        assert!(Tokens::of(&DARK.to_iced_theme()).is_dark);
        assert!(!Tokens::of(&LIGHT.to_iced_theme()).is_dark);
    }

    #[test]
    fn sizes_follow_the_design_rules() {
        assert_eq!(size::TEXT_BODY, 14.0);
        assert_eq!(size::TEXT_TABLE, 13.0);
        assert_eq!(size::TEXT_SMALL, 12.0);
        assert_eq!(size::TEXT_MIN, 11.0);
        assert_eq!(size::ROW_HEIGHT, 28.0);
        assert_eq!(size::HEADER_HEIGHT, 26.0);
        assert_eq!(size::TOOLBAR_BUTTON, 28.0);
        assert_eq!(size::PROGRESS_HEIGHT, 4.0);
        assert_eq!(size::RADIUS_CONTROL, 6.0);
        assert_eq!(size::RADIUS_DIALOG, 10.0);
        for space in [size::SPACE_1, size::SPACE_2, size::SPACE_3, size::SPACE_4, size::SPACE_6] {
            assert_eq!(space % 4.0, 0.0, "間距必須是 4px 的倍數");
        }
        assert!((150..=200).contains(&FADE_MS));
        for column in Column::ALL {
            assert!(column_width(column) >= size::COLUMN_MIN_WIDTH);
        }
    }
}
