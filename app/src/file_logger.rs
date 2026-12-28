// qbt-rs — 把執行紀錄寫進檔案（qBittorrent「選項 → 行為 → 記錄檔」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/app/filelogger.{h,cpp}：記錄檔放在指定的資料夾（相對路徑以資料目錄為準），一行一則
//     「(I) 2026-12-01T10:00:00 - 訊息」；超過大小就改名成 .bak、.bak1…再開新的；刪除太舊的備份；
//     開啟時先寫入目前已有的紀錄；寫入後最多 2 秒才寫到磁碟（這裡由 App 每秒的 Tick 呼叫 flush）。
//   - src/app/application.cpp 的 FileLogger 設定：預設開啟、資料夾 logs、備份、65 KiB、
//     刪除超過 1 個月的備份；大小限制在 1 KiB～1000 MiB、時間 1～365。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2026  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2016  sledgehammer999 <hammered999@gmail.com>
// (application.cpp: Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>,
//                   Copyright (C) 2006  Christophe Dumez)
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, write to the Free Software
// Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
//
// In addition, as a special exception, the copyright holders give permission to
// link this program with the OpenSSL project's "OpenSSL" library (or with
// modified versions of it that use the same license as the "OpenSSL" library),
// and distribute the linked executables. You must obey the GNU General Public
// License in all respects for all of the code used other than "OpenSSL".  If you
// modify file(s), you may extend this exception to your version of the file(s),
// but you are not obligated to do so. If you do not wish to do so, delete this
// exception statement from your version.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use chrono::{DateTime, Local};
use serde_json::{json, Value};

use crate::log::{Msg, MsgType};

/// 記錄檔名稱（qBittorrent 是 `qbittorrent.log`）。
pub const LOG_FILE_NAME: &str = "qbt-rs.log";
/// 預設資料夾（相對於資料目錄，同 qBittorrent `LOG_FOLDER`）。
pub const DEFAULT_FOLDER: &str = "logs";
/// 備份大小的範圍與預設值（qBittorrent `MIN_FILELOG_SIZE`、`MAX_FILELOG_SIZE`、`DEFAULT_FILELOG_SIZE`）。
pub const MIN_MAX_SIZE: u64 = 1024;
pub const MAX_MAX_SIZE: u64 = 1000 * 1024 * 1024;
pub const DEFAULT_MAX_SIZE: u64 = 65 * 1024;
/// 備份保留時間的範圍（qBittorrent `setFileLoggerAge` 的 clamp）。
pub const MIN_AGE: u32 = 1;
pub const MAX_AGE: u32 = 365;

/// 備份保留時間的單位（qBittorrent `FileLogger::FileLogAgeType`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AgeType {
    Days,
    #[default]
    Months,
    Years,
}

impl AgeType {
    pub const ALL: [AgeType; 3] = [AgeType::Days, AgeType::Months, AgeType::Years];

    /// 存檔用的數字（同 qBittorrent 的 AgeType 0／1／2）。
    pub fn code(self) -> u64 {
        match self {
            AgeType::Days => 0,
            AgeType::Months => 1,
            AgeType::Years => 2,
        }
    }

    /// 不認得的數字用「月」（同 qBittorrent `fileLoggerAgeType`）。
    pub fn from_code(code: u64) -> AgeType {
        match code {
            0 => AgeType::Days,
            2 => AgeType::Years,
            _ => AgeType::Months,
        }
    }
}

impl std::fmt::Display for AgeType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            AgeType::Days => "天",
            AgeType::Months => "個月",
            AgeType::Years => "年",
        })
    }
}

/// 記錄檔的設定（qBittorrent `Application` 的 FileLogger 設定）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogSettings {
    pub enabled: bool,
    /// 資料夾；相對路徑以資料目錄為準。
    pub path: String,
    /// 超過 `max_size` 時備份。
    pub backup: bool,
    /// 位元組。
    pub max_size: u64,
    /// 刪除超過 `age` 的備份。
    pub delete_old: bool,
    pub age: u32,
    pub age_type: AgeType,
}

impl Default for FileLogSettings {
    fn default() -> Self {
        FileLogSettings {
            enabled: true,
            path: DEFAULT_FOLDER.to_string(),
            backup: true,
            max_size: DEFAULT_MAX_SIZE,
            delete_old: true,
            age: 1,
            age_type: AgeType::Months,
        }
    }
}

impl FileLogSettings {
    pub fn to_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "path": self.path,
            "backup": self.backup,
            "max_size_bytes": self.max_size,
            "delete_old": self.delete_old,
            "age": self.age,
            "age_type": self.age_type.code(),
        })
    }

    /// 讀回來；缺少或不對的項目用預設值，數字限制在範圍內（同 qBittorrent 的 getter）。
    pub fn from_json(value: &Value) -> FileLogSettings {
        let d = FileLogSettings::default();
        let flag = |name: &str, default: bool| value[name].as_bool().unwrap_or(default);
        FileLogSettings {
            enabled: flag("enabled", d.enabled),
            path: value["path"].as_str().filter(|p| !p.trim().is_empty()).map(str::to_string).unwrap_or(d.path),
            backup: flag("backup", d.backup),
            max_size: value["max_size_bytes"]
                .as_u64()
                .map(|s| s.clamp(MIN_MAX_SIZE, MAX_MAX_SIZE))
                .unwrap_or(d.max_size),
            delete_old: flag("delete_old", d.delete_old),
            age: value["age"].as_u64().map(|a| a.clamp(MIN_AGE as u64, MAX_AGE as u64) as u32).unwrap_or(d.age),
            age_type: value["age_type"].as_u64().map(AgeType::from_code).unwrap_or(d.age_type),
        }
    }

    /// 實際的資料夾（qBittorrent `FileLogger::setPath`：相對路徑接在資料目錄後面）。
    pub fn folder(&self, data_dir: &Path) -> PathBuf {
        let path = Path::new(self.path.trim());
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            data_dir.join(path)
        }
    }
}

/// 寫入記錄檔（qBittorrent `FileLogger`）。錯誤回傳成要寫進執行紀錄的文字，由呼叫的一方在放開鎖
/// 之後再寫（避免寫紀錄時又進來寫檔）。
pub struct FileLogger {
    folder: PathBuf,
    backup: bool,
    max_size: u64,
    file: Option<BufWriter<File>>,
    /// 目前檔案的大小（開啟時的大小加上之後寫入的）。
    size: u64,
}

impl FileLogger {
    pub fn new(folder: PathBuf, backup: bool, max_size: u64) -> (FileLogger, Option<String>) {
        let mut logger = FileLogger { folder, backup, max_size, file: None, size: 0 };
        let error = logger.open();
        (logger, error)
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join(LOG_FILE_NAME)
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.file.is_some()
    }

    /// 換資料夾（同一個就不動）。
    pub fn set_path(&mut self, folder: PathBuf) -> Option<String> {
        if folder == self.folder {
            return None;
        }
        self.close();
        self.folder = folder;
        self.open()
    }

    pub fn set_backup(&mut self, backup: bool) {
        self.backup = backup;
    }

    pub fn set_max_size(&mut self, max_size: u64) {
        self.max_size = max_size;
    }

    fn open(&mut self) -> Option<String> {
        let path = self.path();
        let result = std::fs::create_dir_all(&self.folder)
            .and_then(|()| OpenOptions::new().create(true).append(true).open(&path))
            .and_then(|file| Ok((file.metadata()?.len(), file)));
        match result {
            Ok((size, file)) => {
                // 同 qBittorrent：只有自己能讀寫，做不到也不說。
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                }
                self.size = size;
                self.file = Some(BufWriter::new(file));
                None
            }
            Err(e) => Some(format!(
                "無法開啟記錄檔「{}」（{e}），之後的紀錄不會寫進檔案。請在「設定 → 行為」換一個可以寫入的資料夾。",
                path.display()
            )),
        }
    }

    fn close(&mut self) {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
    }

    /// 寫一則紀錄；超過大小就備份成 .bak、.bak1…再開新的檔案（qBittorrent `addLogMessage`）。
    pub fn add(&mut self, msg: &Msg) -> Option<String> {
        let file = self.file.as_mut()?;
        let line = format_line(msg);
        if file.write_all(line.as_bytes()).is_err() {
            // 磁碟滿了之類的：關掉，免得每一則都失敗（qBittorrent 不檢查寫入結果）。
            self.file = None;
            return Some(format!(
                "無法寫入記錄檔「{}」，之後的紀錄不會寫進檔案。請確認磁碟空間。",
                self.path().display()
            ));
        }
        self.size += line.len() as u64;
        if self.backup && self.size >= self.max_size {
            self.close();
            let current = self.path();
            let mut counter = 0;
            let mut backup = self.folder.join(format!("{LOG_FILE_NAME}.bak"));
            while backup.exists() {
                counter += 1;
                backup = self.folder.join(format!("{LOG_FILE_NAME}.bak{counter}"));
            }
            let _ = std::fs::rename(&current, &backup);
            return self.open();
        }
        None
    }

    pub fn flush(&mut self) {
        if let Some(file) = &mut self.file {
            let _ = file.flush();
        }
    }

    /// 刪除超過 `age` 的備份（qBittorrent `FileLogger::deleteOld`）：從最舊的開始，遇到還沒過期的
    /// 就停。
    pub fn delete_old(&self, age: u32, age_type: AgeType, now: DateTime<Local>) {
        let Ok(entries) = std::fs::read_dir(&self.folder) else { return };
        let prefix = format!("{LOG_FILE_NAME}.bak");
        let mut backups: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                (meta.is_file() && !meta.permissions().readonly()).then_some(())?;
                Some((meta.modified().ok()?, e.path()))
            })
            .collect();
        backups.sort();
        for (modified, path) in backups {
            let modified: DateTime<Local> = modified.into();
            let expires = match age_type {
                AgeType::Days => modified.checked_add_days(chrono::Days::new(age as u64)),
                AgeType::Months => modified.checked_add_months(chrono::Months::new(age)),
                AgeType::Years => modified.checked_add_months(chrono::Months::new(age.saturating_mul(12))),
            };
            if expires.is_none_or(|e| e > now) {
                break;
            }
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for FileLogger {
    fn drop(&mut self) {
        self.close();
    }
}

/// 一行紀錄：「(I) 2026-12-01T10:00:00 - 訊息」，時間是本機時間（Qt::ISODate）。
pub fn format_line(msg: &Msg) -> String {
    let tag = match msg.kind {
        MsgType::Info => "I",
        MsgType::Warning => "W",
        MsgType::Critical => "C",
        MsgType::Normal => "N",
    };
    let time = DateTime::from_timestamp(msg.timestamp, 0)
        .map(|t| t.with_timezone(&Local).format("%Y-%m-%dT%H:%M:%S").to_string())
        .unwrap_or_default();
    // qBittorrent 用文字模式開檔：Windows 上換行是 CRLF。
    let newline = if cfg!(windows) { "\r\n" } else { "\n" };
    format!("({tag}) {time} - {}{newline}", msg.text)
}

/// 目前的記錄檔（App 開著記錄檔時才有）。
static ACTIVE: Mutex<Option<FileLogger>> = Mutex::new(None);

fn active() -> std::sync::MutexGuard<'static, Option<FileLogger>> {
    ACTIVE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 套用設定（啟動時與設定頁按「完成」時；同 qBittorrent 各個 `setFileLogger*`）：
/// 關閉就停止寫入；開啟時先寫入目前已有的紀錄；開著時換資料夾、備份規則；勾著「刪除」就刪掉
/// 過期的備份。
pub fn apply(settings: &FileLogSettings, data_dir: &Path) {
    let mut errors = Vec::new();
    {
        let mut guard = active();
        if !settings.enabled {
            *guard = None;
            return;
        }
        let folder = settings.folder(data_dir);
        match guard.as_mut() {
            Some(logger) => {
                errors.extend(logger.set_path(folder));
                logger.set_backup(settings.backup);
                logger.set_max_size(settings.max_size);
            }
            None => {
                let (mut logger, error) = FileLogger::new(folder, settings.backup, settings.max_size);
                errors.extend(error);
                if settings.delete_old {
                    logger.delete_old(settings.age, settings.age_type, Local::now());
                }
                for msg in crate::log::messages(None) {
                    errors.extend(logger.add(&msg));
                }
                *guard = Some(logger);
            }
        }
        if settings.delete_old {
            if let Some(logger) = guard.as_ref() {
                logger.delete_old(settings.age, settings.age_type, Local::now());
            }
        }
    }
    for e in errors {
        crate::log::log_msg(e, MsgType::Critical);
    }
}

/// 寫一則（`crate::log::log_msg` 呼叫）；沒開記錄檔就什麼都不做。
pub(crate) fn write(msg: &Msg) {
    let error = active().as_mut().and_then(|logger| logger.add(msg));
    if let Some(e) = error {
        crate::log::log_msg(e, MsgType::Critical);
    }
}

/// 寫到磁碟（App 每秒的 Tick 與結束前）。
pub fn flush() {
    if let Some(logger) = active().as_mut() {
        logger.flush();
    }
}

/// 目前寫入的檔案（測試用）。
#[cfg(test)]
pub fn current_path() -> Option<PathBuf> {
    active().as_ref().filter(|l| l.is_open()).map(FileLogger::path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: u64, kind: MsgType, text: &str) -> Msg {
        Msg { id, kind, timestamp: 1_764_547_200, text: text.into() }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("qbt-rs-file-logger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn line_format() {
        let time = DateTime::from_timestamp(1_764_547_200, 0)
            .unwrap()
            .with_timezone(&Local)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string();
        let nl = if cfg!(windows) { "\r\n" } else { "\n" };
        assert_eq!(format_line(&msg(0, MsgType::Info, "啟動")), format!("(I) {time} - 啟動{nl}"));
        assert!(format_line(&msg(0, MsgType::Warning, "x")).starts_with("(W) "));
        assert!(format_line(&msg(0, MsgType::Critical, "x")).starts_with("(C) "));
        assert!(format_line(&msg(0, MsgType::Normal, "x")).starts_with("(N) "));
    }

    #[test]
    fn settings_json_defaults_and_ranges() {
        let d = FileLogSettings::default();
        assert!(d.enabled && d.backup && d.delete_old);
        assert_eq!((d.path.as_str(), d.max_size, d.age, d.age_type), ("logs", 65 * 1024, 1, AgeType::Months));
        let custom = FileLogSettings {
            enabled: false,
            path: "/var/log/qbt".into(),
            backup: false,
            max_size: 2048,
            delete_old: false,
            age: 30,
            age_type: AgeType::Days,
        };
        assert_eq!(FileLogSettings::from_json(&custom.to_json()), custom);
        // 超出範圍的拉回來；空白路徑用預設；不認得的單位用「月」。
        let odd = json!({ "path": " ", "max_size_bytes": 10, "age": 9999, "age_type": 7 });
        let parsed = FileLogSettings::from_json(&odd);
        assert_eq!(
            (parsed.path.as_str(), parsed.max_size, parsed.age, parsed.age_type),
            ("logs", MIN_MAX_SIZE, MAX_AGE, AgeType::Months)
        );
        assert_eq!(FileLogSettings::from_json(&json!({ "max_size_bytes": u64::MAX })).max_size, MAX_MAX_SIZE);
        assert_eq!(FileLogSettings::from_json(&Value::Null), d);
        // 相對路徑接在資料目錄後面。
        assert_eq!(d.folder(Path::new("/data")), Path::new("/data/logs"));
        assert_eq!(custom.folder(Path::new("/data")), Path::new("/var/log/qbt"));
    }

    #[test]
    fn writes_and_backs_up_when_full() {
        let dir = temp_dir("backup");
        let (mut logger, error) = FileLogger::new(dir.clone(), true, 100);
        assert!(error.is_none());
        let line = format_line(&msg(0, MsgType::Info, "第一則"));
        logger.add(&msg(0, MsgType::Info, "第一則"));
        logger.flush();
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap(), line);
        // 寫到超過 100 位元組：改名成 .bak，再開新的；再滿一次是 .bak1。
        let long = "長".repeat(40);
        logger.add(&msg(1, MsgType::Warning, &long));
        assert!(dir.join("qbt-rs.log.bak").exists());
        assert_eq!(std::fs::metadata(dir.join(LOG_FILE_NAME)).unwrap().len(), 0);
        logger.add(&msg(2, MsgType::Warning, &long));
        assert!(dir.join("qbt-rs.log.bak1").exists());
        let first = std::fs::read_to_string(dir.join("qbt-rs.log.bak")).unwrap();
        assert!(first.starts_with(&line) && first.contains(&long));

        // 不備份：一直寫在同一個檔案。
        logger.set_backup(false);
        logger.add(&msg(3, MsgType::Info, &long));
        logger.add(&msg(4, MsgType::Info, &long));
        logger.flush();
        assert!(!dir.join("qbt-rs.log.bak2").exists());
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap().lines().count(), 2);

        // 重新開啟：接在後面寫，大小從現有的算起。
        drop(logger);
        let (mut logger, _) = FileLogger::new(dir.clone(), true, 1000);
        logger.add(&msg(5, MsgType::Info, "重新開啟"));
        logger.flush();
        assert_eq!(std::fs::read_to_string(dir.join(LOG_FILE_NAME)).unwrap().lines().count(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_can_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("mode");
        let (_logger, _) = FileLogger::new(dir.clone(), true, DEFAULT_MAX_SIZE);
        let mode = std::fs::metadata(dir.join(LOG_FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_a_folder_it_cannot_create() {
        let dir = temp_dir("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        // 資料夾的位置是一個檔案：建不起來。
        let blocker = dir.join("file");
        std::fs::write(&blocker, b"x").unwrap();
        let (mut logger, error) = FileLogger::new(blocker.join("logs"), true, DEFAULT_MAX_SIZE);
        let error = error.expect("要說明開不了");
        assert!(error.contains("無法開啟記錄檔") && error.contains("設定 → 行為"), "{error}");
        assert!(!logger.is_open());
        assert!(logger.add(&msg(0, MsgType::Info, "x")).is_none(), "沒開就不寫，也不再報錯");
        // 換到可以寫的資料夾就恢復。
        assert!(logger.set_path(dir.join("ok")).is_none());
        assert!(logger.is_open());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deletes_only_expired_backups() {
        let dir = temp_dir("delete");
        let (logger, _) = FileLogger::new(dir.clone(), true, DEFAULT_MAX_SIZE);
        let now = Local::now();
        let set_age = |name: &str, days: u64| {
            let path = dir.join(name);
            std::fs::write(&path, b"old").unwrap();
            let time = SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
            File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        };
        set_age("qbt-rs.log.bak", 400);
        set_age("qbt-rs.log.bak1", 40);
        set_age("qbt-rs.log.bak2", 3);
        set_age("other.bak", 400);
        logger.delete_old(10, AgeType::Days, now);
        assert!(!dir.join("qbt-rs.log.bak").exists());
        assert!(!dir.join("qbt-rs.log.bak1").exists());
        assert!(dir.join("qbt-rs.log.bak2").exists(), "還沒過期");
        assert!(dir.join("other.bak").exists(), "不是記錄檔的備份");
        assert!(dir.join(LOG_FILE_NAME).exists(), "目前的記錄檔不刪");

        set_age("qbt-rs.log.bak", 400);
        logger.delete_old(1, AgeType::Years, now);
        assert!(!dir.join("qbt-rs.log.bak").exists());
        assert!(dir.join("qbt-rs.log.bak2").exists());
        logger.delete_old(1, AgeType::Months, now);
        assert!(dir.join("qbt-rs.log.bak2").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 全域的記錄檔：其他測試同時在寫紀錄，所以只檢查自己寫的那幾則。
    #[test]
    fn apply_turns_the_global_log_file_on_and_off() {
        let dir = temp_dir("global");
        crate::log::log_msg("記錄檔測試：開啟前", MsgType::Info);
        let mut settings = FileLogSettings { path: "記錄".into(), ..FileLogSettings::default() };
        apply(&settings, &dir);
        assert_eq!(current_path(), Some(dir.join("記錄").join(LOG_FILE_NAME)));
        crate::log::log_msg("記錄檔測試：開啟後", MsgType::Warning);
        flush();
        let text = std::fs::read_to_string(dir.join("記錄").join(LOG_FILE_NAME)).unwrap();
        assert!(text.contains(" - 記錄檔測試：開啟前"), "開啟時寫入已有的紀錄");
        assert!(text.lines().any(|l| l.starts_with("(W) ") && l.ends_with("記錄檔測試：開啟後")));

        // 換資料夾：之後的寫到新的地方。
        settings.path = dir.join("新").to_string_lossy().into_owned();
        apply(&settings, &dir);
        crate::log::log_msg("記錄檔測試：換資料夾", MsgType::Info);
        flush();
        assert!(std::fs::read_to_string(dir.join("新").join(LOG_FILE_NAME)).unwrap().contains("記錄檔測試：換資料夾"));

        settings.enabled = false;
        apply(&settings, &dir);
        assert_eq!(current_path(), None);
        crate::log::log_msg("記錄檔測試：關閉後", MsgType::Info);
        assert!(!std::fs::read_to_string(dir.join("新").join(LOG_FILE_NAME)).unwrap().contains("記錄檔測試：關閉後"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
