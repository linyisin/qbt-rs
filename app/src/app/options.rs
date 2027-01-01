// qbt-rs — 主程式：啟動選項與介面設定
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 主題偏好。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemePref {
    /// 跟隨系統（預設）。
    System,
    Light,
    Dark,
}

/// 執行個體名稱最多幾個字（避免標題列被撐爆；qBittorrent 沒有限制，這是 qbt-rs 自訂的）。
/// 應用程式 ID：Linux 視窗的 app_id（Wayland）／WM_CLASS（X11）、.desktop 檔與圖示的檔名都用它，
/// 桌面環境才對得上（工作列的圖示、「用 qbt-rs 開啟」）。
pub const APP_ID: &str = "qbt-rs";
pub const MAX_INSTANCE_NAME: usize = 64;

/// 「設定 → 進階」裡 App 自己存的設定（ui.json）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdvancedPrefs {
    /// 接在視窗標題後面，用來分辨同時開著的多個 qbt-rs（qBittorrent「自訂應用程式執行個體名稱」）。
    pub instance_name: String,
    /// 重新檢查前先確認（qBittorrent `confirmTorrentRecheck`，預設開啟）。
    pub confirm_recheck: bool,
    /// 移除所有標籤前先確認（qBittorrent `confirmRemoveAllTags`，預設開啟）。
    pub confirm_remove_all_tags: bool,
}

impl Default for AdvancedPrefs {
    fn default() -> Self {
        AdvancedPrefs { instance_name: String::new(), confirm_recheck: true, confirm_remove_all_tags: true }
    }
}

/// 「設定 → 進階」的修改。
#[derive(Clone, Debug)]
pub enum AdvancedChange {
    InstanceName(String),
    ConfirmRecheck(bool),
    ConfirmRemoveAllTags(bool),
}

/// 使用者設定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub theme: ThemePref,
    pub units: UnitSystem,
    /// 減少動態效果：所有過場動畫改為立即切換。
    pub reduce_motion: bool,
    pub show_toolbar: bool,
    pub show_sidebar: bool,
    pub show_details: bool,
    pub show_status_bar: bool,
    /// 關閉視窗時縮到通知區域，不結束程式（qBittorrent `CloseToTray`，預設開啟）。
    /// 沒有通知區域可用時，關閉視窗一律結束。
    pub close_to_tray: bool,
    /// 在標題列顯示速度（qBittorrent「檢視 → 在標題列顯示速度」，預設關閉）。
    pub speed_in_title: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemePref::System,
            units: UnitSystem::Binary,
            reduce_motion: false,
            show_toolbar: true,
            show_sidebar: true,
            show_details: true,
            show_status_bar: true,
            close_to_tray: true,
            speed_in_title: false,
        }
    }
}

/// 啟動參數。
#[derive(Clone, Debug)]
pub struct Options {
    /// 用哪個後端。預設（`Options::default()`，單元測試用）是假資料；命令列預設是 librqbit。
    pub backend: BackendChoice,
    pub mock_count: usize,
    pub seed: u64,
    /// 主題；沒有指定時用上次保存的（或跟隨系統）。
    pub theme: Option<ThemePref>,
    /// 除錯用：畫面穩定後存成 PNG 再結束。
    pub screenshot: Option<PathBuf>,
    /// 除錯用：啟動時選取第幾列。
    pub select: Option<usize>,
    /// 詳細面板一開始的分頁與視窗大小；沒有指定時用上次保存的。
    pub tab: Option<DetailTab>,
    pub window_size: Option<Size>,
    /// 啟動後要加入的 .torrent 檔或磁力連結（命令列參數）。
    pub add: Vec<String>,
    /// 除錯用：啟動時開啟這個選單（截圖檢查用）。
    pub menu: Option<MenuId>,
    /// 除錯用：啟動時開啟這個對話框（截圖檢查用）。
    pub dialog: Option<StartDialog>,
    /// 截圖檢查用：設定對話框開在哪一頁。
    pub settings_page: SettingsPage,
    /// 在通知區域（系統匣）顯示圖示。
    pub tray: bool,
    /// 除錯用：啟動時顯示的分頁。
    pub page: Page,
    /// 這次執行在 127.0.0.1 的這個連接埠開啟網頁介面，用臨時的密碼（寫在 stderr）。
    pub webui: Option<u16>,
}

/// 要用的後端。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendChoice {
    /// 假資料（`--backend mock`），介面開發與截圖用。
    Mock,
    /// 真正的 BT 引擎。
    Librqbit(EngineConfig),
}

/// `--dialog` 可以指定的對話框。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartDialog {
    AddLink,
    AddFile,
    Remove,
    Settings,
    About,
    RssDownloader,
    SearchSources,
    Creator,
    ShareLimits,
    Category,
    TorrentOptions,
    Statistics,
    AutoConfirm,
    /// 設定鎖定密碼的對話框。
    LockPassword,
    /// 鎖定畫面（截圖用：密碼是隨便產生的，mock 模式也不會保存）。
    Locked,
    /// 「Torrent 已經存在」詢問是否合併 tracker。
    MergeTrackers,
    /// 「確認重新檢查」（截圖用）。
    ConfirmRecheck,
    AddTrackers,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            backend: BackendChoice::Mock,
            mock_count: crate::backend::mock::DEFAULT_COUNT,
            seed: 20_261_117,
            theme: None,
            screenshot: None,
            select: None,
            tab: None,
            window_size: None,
            add: Vec::new(),
            menu: None,
            dialog: None,
            settings_page: SettingsPage::Behavior,
            tray: false,
            page: Page::Transfers,
            webui: None,
        }
    }
}
