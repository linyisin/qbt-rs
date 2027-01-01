// qbt-rs — 字級與尺寸（單位：邏輯像素；網頁是 CSS px）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 依據 CLAUDE.md「視覺風格規則 §5」。經驗值，要調整只改這裡。

use crate::model::Column;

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
/// 搜尋來源對話框的寬度。
pub const SEARCH_SOURCES_WIDTH: f32 = 640.0;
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
/// 拖曳時跟著滑鼠的說明最寬多少。
pub const DRAG_HINT_WIDTH: f32 = 260.0;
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

/// 網頁用的 CSS 變數（px）。
pub fn css() -> String {
    [
        ("text-body", TEXT_BODY),
        ("text-table", TEXT_TABLE),
        ("text-small", TEXT_SMALL),
        ("row-height", ROW_HEIGHT),
        ("header-height", HEADER_HEIGHT),
        ("toolbar-button", TOOLBAR_BUTTON),
        ("toolbar-height", TOOLBAR_HEIGHT),
        ("progress-height", PROGRESS_HEIGHT),
        ("progress-radius", PROGRESS_RADIUS),
        ("radius-control", RADIUS_CONTROL),
        ("radius-dialog", RADIUS_DIALOG),
        ("focus-ring", FOCUS_RING),
        ("menu-width", MENU_WIDTH),
        ("status-bar-height", STATUS_BAR_HEIGHT),
        ("tab-bar-height", TAB_BAR_HEIGHT),
        ("sidebar-width", SIDEBAR_WIDTH),
        ("sidebar-item-height", SIDEBAR_ITEM_HEIGHT),
        ("control-height", CONTROL_HEIGHT),
        ("dialog-width", DIALOG_WIDTH),
        ("cell-padding", CELL_PADDING),
    ]
    .iter()
    .map(|(name, px)| format!("--{name}:{px}px;"))
    .collect()
}
