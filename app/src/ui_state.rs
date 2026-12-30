// qbt-rs — 保存介面的設定與版面（下次啟動時還原）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 存在 qBittorrent.ini 的介面設定（src/base/preferences.cpp、src/gui/mainwindow.cpp）：
//   - 主題、工具列／狀態列／篩選側欄／詳細面板顯示與否（Preferences/General/ToolbarDisplayed、
//     StatusbarDisplayed、GUI/MainWindow/FiltersSidebarVisible、TorrentProperties/Visible）、
//     關閉視窗縮到通知區域（CloseToTray）。
//   - 執行紀錄（GUI/Log/Enabled、GUI/Log/Types）。
//   - 列表的欄寬、顯示的欄、排序（TransferList/HeaderState）。
//   - 列表與詳細面板的比例、目前的分頁（TorrentProperties/SplitterSizes、CurrentTab）。
//   - 視窗大小（MainWindow/geometry；Wayland 不能指定視窗位置，所以只存大小）。
//   - 下載完成後的動作與「結束」不再確認（ShutdownqBTWhenDownloadsComplete 等、DontConfirmAutoExit）。
//
// 存成資料資料夾裡的 ui.json；讀取時缺少、看不懂或超出範圍的值都用預設值，壞掉的檔案不會讓
// 程式無法啟動。寫入時先寫暫存檔再改名，不會留下寫到一半的檔案。

use std::path::{Path, PathBuf};

use iced::Size;
use serde_json::{json, Value};

use crate::app::{ColumnState, DetailTab, Settings, ThemePref};
use crate::format::UnitSystem;
use crate::log::MsgTypes;
use crate::model::{Column, FileColumn, FileSort, SortSpec};
use crate::theme::size;

const FILE_NAME: &str = "ui.json";
/// 檔案大小上限（正常只有幾 KiB）。
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// 要保存的介面狀態。
#[derive(Clone, Debug, PartialEq)]
pub struct UiState {
    pub settings: Settings,
    pub log_enabled: bool,
    pub log_types: MsgTypes,
    pub columns: Vec<ColumnState>,
    pub sort: SortSpec,
    /// 「內容」分頁與新增對話框的檔案清單（TorrentContentWidget 的表頭狀態）。
    pub file_sort: FileSort,
    pub add_file_sort: FileSort,
    /// 列表佔上下分隔的比例（0～1）。
    pub details_ratio: f32,
    pub detail_tab: DetailTab,
    pub window_size: Size,
    pub auto_action: crate::power::AutoAction,
    pub dont_confirm_auto_exit: bool,
    /// 記錄檔（qBittorrent「選項 → 行為 → 記錄檔」）。
    pub file_log: crate::file_logger::FileLogSettings,
    /// 介面鎖定密碼（「salt:key」，同 qBittorrent `Locking/password_PBKDF2`）與是否鎖著（`Locking/locked`）。
    pub lock_password: Option<String>,
    pub locked: bool,
    /// 「進階」頁裡 App 自己存的設定。
    pub advanced: crate::app::AdvancedPrefs,
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

fn key<T: std::fmt::Debug>(value: T) -> String {
    format!("{value:?}")
}

fn find<T: Copy + std::fmt::Debug>(all: &[T], text: Option<&str>) -> Option<T> {
    let text = text?;
    all.iter().copied().find(|v| key(*v) == text)
}

fn file_sort_to_json(sort: FileSort) -> Value {
    json!({ "column": key(sort.column), "descending": sort.descending })
}

fn file_sort_from_json(value: &Value, base: FileSort) -> FileSort {
    FileSort {
        column: find(&FileColumn::ALL, value["column"].as_str()).unwrap_or(base.column),
        descending: value["descending"].as_bool().unwrap_or(base.descending),
    }
}

impl UiState {
    pub fn to_json(&self) -> Value {
        let s = &self.settings;
        json!({
            "version": 1,
            "theme": key(s.theme),
            "units": key(s.units),
            "reduce_motion": s.reduce_motion,
            "show_toolbar": s.show_toolbar,
            "show_sidebar": s.show_sidebar,
            "show_details": s.show_details,
            "show_status_bar": s.show_status_bar,
            "close_to_tray": s.close_to_tray,
            "speed_in_title": s.speed_in_title,
            "log": { "enabled": self.log_enabled, "types": self.log_types.bits() },
            "columns": self.columns.iter().map(|c| json!({ "column": key(c.column), "width": c.width, "visible": c.visible })).collect::<Vec<_>>(),
            "sort": {
                "column": key(self.sort.column),
                "descending": self.sort.descending,
                "sub_column": key(self.sort.sub_column),
                "sub_descending": self.sort.sub_descending,
            },
            "file_sort": file_sort_to_json(self.file_sort),
            "add_file_sort": file_sort_to_json(self.add_file_sort),
            "details_ratio": self.details_ratio,
            "detail_tab": key(self.detail_tab),
            "window": { "width": self.window_size.width, "height": self.window_size.height },
            "on_downloads_done": self.auto_action.key(),
            "dont_confirm_auto_exit": self.dont_confirm_auto_exit,
            "file_log": self.file_log.to_json(),
            "lock": { "password_pbkdf2": self.lock_password, "locked": self.locked },
            "advanced": {
                "instance_name": self.advanced.instance_name,
                "confirm_recheck": self.advanced.confirm_recheck,
                "confirm_remove_all_tags": self.advanced.confirm_remove_all_tags,
            },
        })
    }

    /// 從 JSON 讀回來；每一項各自檢查，不對的那一項用 `base` 的值。
    pub fn from_json(value: &Value, base: &UiState) -> UiState {
        let flag = |name: &str, default: bool| value[name].as_bool().unwrap_or(default);
        let b = &base.settings;
        let settings = Settings {
            theme: find(&[ThemePref::System, ThemePref::Light, ThemePref::Dark], value["theme"].as_str())
                .unwrap_or(b.theme),
            units: find(&[UnitSystem::Binary, UnitSystem::Decimal], value["units"].as_str()).unwrap_or(b.units),
            reduce_motion: flag("reduce_motion", b.reduce_motion),
            show_toolbar: flag("show_toolbar", b.show_toolbar),
            show_sidebar: flag("show_sidebar", b.show_sidebar),
            show_details: flag("show_details", b.show_details),
            show_status_bar: flag("show_status_bar", b.show_status_bar),
            close_to_tray: flag("close_to_tray", b.close_to_tray),
            speed_in_title: flag("speed_in_title", b.speed_in_title),
        };
        // 欄位：照預設的順序與清單，只套用存過的寬度與顯示；名稱欄一定顯示。
        let mut columns = base.columns.clone();
        if let Some(saved) = value["columns"].as_array() {
            for entry in saved {
                let Some(column) = find(&Column::ALL, entry["column"].as_str()) else { continue };
                if let Some(state) = columns.iter_mut().find(|c| c.column == column) {
                    if let Some(w) = entry["width"].as_f64().filter(|w| w.is_finite()) {
                        state.width = (w as f32).clamp(size::COLUMN_MIN_WIDTH, 2000.0);
                    }
                    if let Some(v) = entry["visible"].as_bool() {
                        state.visible = v || !column.can_hide();
                    }
                }
            }
        }
        let sort_value = &value["sort"];
        let sort = SortSpec {
            column: find(&Column::ALL, sort_value["column"].as_str()).unwrap_or(base.sort.column),
            descending: sort_value["descending"].as_bool().unwrap_or(base.sort.descending),
            sub_column: find(&Column::ALL, sort_value["sub_column"].as_str()).unwrap_or(base.sort.sub_column),
            sub_descending: sort_value["sub_descending"].as_bool().unwrap_or(base.sort.sub_descending),
        };
        let window = &value["window"];
        let dimension =
            |v: &Value, min: f64| v.as_f64().filter(|x| x.is_finite() && *x >= min && *x <= 16384.0).map(|x| x as f32);
        UiState {
            settings,
            log_enabled: value["log"]["enabled"].as_bool().unwrap_or(base.log_enabled),
            log_types: value["log"]["types"].as_u64().map(|b| MsgTypes::from_bits(b as u8)).unwrap_or(base.log_types),
            columns,
            sort,
            file_sort: file_sort_from_json(&value["file_sort"], base.file_sort),
            add_file_sort: file_sort_from_json(&value["add_file_sort"], base.add_file_sort),
            details_ratio: value["details_ratio"]
                .as_f64()
                .filter(|r| r.is_finite())
                .map(|r| (r as f32).clamp(0.15, 0.9))
                .unwrap_or(base.details_ratio),
            detail_tab: find(&DetailTab::ALL, value["detail_tab"].as_str()).unwrap_or(base.detail_tab),
            window_size: match (dimension(&window["width"], 320.0), dimension(&window["height"], 240.0)) {
                (Some(w), Some(h)) => Size::new(w, h),
                _ => base.window_size,
            },
            auto_action: value["on_downloads_done"]
                .as_str()
                .and_then(crate::power::AutoAction::from_key)
                .filter(|a| a.available())
                .unwrap_or(base.auto_action),
            dont_confirm_auto_exit: value["dont_confirm_auto_exit"].as_bool().unwrap_or(base.dont_confirm_auto_exit),
            file_log: match &value["file_log"] {
                v if v.is_object() => crate::file_logger::FileLogSettings::from_json(v),
                _ => base.file_log.clone(),
            },
            lock_password: match &value["lock"]["password_pbkdf2"] {
                Value::String(p) if p.contains(':') => Some(p.clone()),
                Value::Null if value["lock"].is_object() => None,
                _ => base.lock_password.clone(),
            },
            locked: value["lock"]["locked"].as_bool().unwrap_or(base.locked),
            advanced: {
                let a = &value["advanced"];
                let b = &base.advanced;
                crate::app::AdvancedPrefs {
                    instance_name: a["instance_name"]
                        .as_str()
                        .map(|n| n.trim().chars().take(crate::app::MAX_INSTANCE_NAME).collect())
                        .unwrap_or_else(|| b.instance_name.clone()),
                    confirm_recheck: a["confirm_recheck"].as_bool().unwrap_or(b.confirm_recheck),
                    confirm_remove_all_tags: a["confirm_remove_all_tags"]
                        .as_bool()
                        .unwrap_or(b.confirm_remove_all_tags),
                }
            },
        }
    }
}

/// 讀取保存的狀態；沒有檔案或讀不懂時回傳 `None`。
pub fn load(data_dir: &Path) -> Option<Value> {
    let path = path(data_dir);
    let file = std::fs::File::open(&path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    serde_json::from_reader(std::io::BufReader::new(file)).ok()
}

/// 寫入（先寫暫存檔再改名）。
pub fn save(data_dir: &Path, state: &UiState) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let target = path(data_dir);
    let temp = data_dir.join(format!("{FILE_NAME}.tmp"));
    let text = serde_json::to_string_pretty(&state.to_json()).map_err(|e| e.to_string())?;
    std::fs::write(&temp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &target).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> UiState {
        UiState {
            settings: Settings::default(),
            log_enabled: false,
            log_types: MsgTypes::default(),
            columns: Column::ALL
                .iter()
                .map(|c| ColumnState {
                    column: *c,
                    width: crate::theme::column_width(*c),
                    visible: c.default_visible(),
                })
                .collect(),
            sort: SortSpec { column: Column::QueuePosition, ..SortSpec::default() },
            file_sort: FileSort::default(),
            add_file_sort: FileSort::default(),
            details_ratio: 0.62,
            detail_tab: DetailTab::General,
            window_size: Size::new(1280.0, 800.0),
            auto_action: crate::power::AutoAction::Disabled,
            dont_confirm_auto_exit: false,
            file_log: crate::file_logger::FileLogSettings::default(),
            lock_password: None,
            locked: false,
            advanced: crate::app::AdvancedPrefs::default(),
        }
    }

    #[test]
    fn round_trip() {
        let mut s = base();
        s.settings.theme = ThemePref::Dark;
        s.settings.units = UnitSystem::Decimal;
        s.settings.show_toolbar = false;
        s.log_enabled = true;
        s.log_types.set(crate::log::MsgType::Normal, false);
        s.columns.iter_mut().find(|c| c.column == Column::Size).unwrap().width = 123.0;
        s.columns.iter_mut().find(|c| c.column == Column::SavePath).unwrap().visible = true;
        s.sort =
            SortSpec { column: Column::DlSpeed, descending: true, sub_column: Column::Name, sub_descending: false };
        s.file_sort = FileSort { column: FileColumn::Remaining, descending: true };
        s.add_file_sort = FileSort { column: FileColumn::Size, descending: false };
        s.details_ratio = 0.5;
        s.detail_tab = DetailTab::Peers;
        s.window_size = Size::new(1440.0, 900.0);
        s.auto_action = crate::power::AutoAction::Exit;
        s.dont_confirm_auto_exit = true;
        s.file_log.enabled = false;
        s.file_log.path = "/var/log/qbt-rs".into();
        s.file_log.age_type = crate::file_logger::AgeType::Years;
        s.settings.speed_in_title = true;
        s.lock_password = Some("c2FsdA==:a2V5".into());
        s.locked = true;
        s.advanced = crate::app::AdvancedPrefs {
            instance_name: "公司電腦".into(),
            confirm_recheck: false,
            confirm_remove_all_tags: false,
        };
        assert_eq!(UiState::from_json(&s.to_json(), &base()), s);
    }

    #[test]
    fn bad_values_fall_back_to_defaults() {
        let value = json!({
            "theme": "紫色",
            "show_toolbar": "yes",
            "columns": [
                { "column": "Name", "visible": false, "width": 1.0 },
                { "column": "不存在", "width": 300 },
                { "column": "Size", "width": f64::NAN }
            ],
            "sort": { "column": "Eta", "descending": true },
            "file_sort": { "column": "Eta", "descending": 1 },
            "details_ratio": 5.0,
            "detail_tab": "Nope",
            "window": { "width": 10, "height": 700 },
        });
        let s = UiState::from_json(&value, &base());
        let b = base();
        assert_eq!(s.settings, b.settings);
        let name = s.columns.iter().find(|c| c.column == Column::Name).unwrap();
        assert!(name.visible, "名稱欄不能隱藏");
        assert_eq!(name.width, size::COLUMN_MIN_WIDTH, "太窄的改成最小寬度");
        assert_eq!(s.columns.len(), Column::COUNT);
        assert_eq!((s.sort.column, s.sort.descending), (Column::Eta, true));
        assert_eq!(s.file_sort, b.file_sort);
        assert_eq!(s.sort.sub_column, b.sort.sub_column, "缺少的用預設值");
        assert_eq!(s.details_ratio, 0.9);
        assert_eq!(s.detail_tab, DetailTab::General);
        assert_eq!(s.window_size, b.window_size, "太小的視窗不採用");
        assert_eq!(UiState::from_json(&json!(null), &b), b);
    }

    #[test]
    fn saves_and_loads_a_file() {
        let dir = std::env::temp_dir().join(format!("qbt-ui-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load(&dir).is_none());
        let mut s = base();
        s.settings.theme = ThemePref::Light;
        save(&dir, &s).unwrap();
        assert_eq!(UiState::from_json(&load(&dir).unwrap(), &base()), s);
        assert!(!dir.join("ui.json.tmp").exists());
        std::fs::write(path(&dir), "{壞掉的").unwrap();
        assert!(load(&dir).is_none(), "壞掉的檔案當作沒有");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
