// qbt-rs — 自動從資料夾加入 torrent（qBittorrent「選項 → 下載 → 自動從這些資料夾加入 torrent」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）src/base/torrentfileswatcher.cpp：
//   - 每 10 秒（WATCH_INTERVAL）看一次監視的資料夾裡的 *.torrent 與 *.magnet。
//   - .torrent：讀得懂就加入並刪除檔案；讀不懂（可能還在下載）的記下來，之後再試，試了 5 次
//     （MAX_FAILED_RETRIES）還是不行就改名成 .qbt_rejected。
//   - .magnet：一行一個磁力連結（檔案最大 100 MiB），讀完就刪除；看不懂的那一行寫進執行紀錄。
//   - 「包含子資料夾」時，子資料夾裡的 torrent 存到「儲存路徑／子資料夾的相對路徑」（沒有自動 torrent
//     管理時的作法）；本身也是監視資料夾的子資料夾跳過。
//
// 和 qBittorrent 不同：一律定時檢查（qBittorrent 本機的資料夾用 QFileSystemWatcher 立刻知道）；
// 每個資料夾只有儲存路徑、分類、包含子資料夾三個選項。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2021-2023  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2010  Christian Kandeler, Christophe Dumez <chris@qbittorrent.org>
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

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 多久檢查一次（qBittorrent `WATCH_INTERVAL`）。
pub const WATCH_INTERVAL: Duration = Duration::from_secs(10);
/// 讀不懂的 .torrent 最多再試幾次（qBittorrent `MAX_FAILED_RETRIES`）。
pub const MAX_FAILED_RETRIES: u32 = 5;
/// .magnet 檔最大多大。
const MAGNET_FILE_MAX: u64 = 100 * 1024 * 1024;
/// .torrent 檔最大多大（librqbit 也不會接受更大的）。
const TORRENT_FILE_MAX: u64 = 100 * 1024 * 1024;

/// 一個監視的資料夾。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchedFolder {
    pub path: String,
    /// 包含子資料夾。
    pub recursive: bool,
    /// 存到哪裡；空字串表示預設儲存路徑。
    pub save_path: String,
    pub category: String,
}

impl WatchedFolder {
    pub fn new(path: &str) -> Self {
        WatchedFolder { path: path.to_string(), recursive: false, save_path: String::new(), category: String::new() }
    }
}

/// 存進設定的格式（JSON 陣列；qBittorrent 也是存成 watched_folders.json）。
pub fn to_json(folders: &[WatchedFolder]) -> String {
    let list: Vec<serde_json::Value> = folders
        .iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "recursive": f.recursive,
                "save_path": f.save_path,
                "category": f.category,
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// 讀回 `to_json` 存的；格式不對的項目略過。
pub fn from_json(text: &str) -> Vec<WatchedFolder> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(text) else { return Vec::new() };
    let text = |v: &serde_json::Value, key: &str| v.get(key).and_then(|s| s.as_str()).unwrap_or_default().to_string();
    list.iter()
        .filter(|v| v.get("path").is_some_and(serde_json::Value::is_string))
        .map(|v| WatchedFolder {
            path: text(v, "path"),
            recursive: v.get("recursive").and_then(serde_json::Value::as_bool).unwrap_or(false),
            save_path: text(v, "save_path"),
            category: text(v, "category"),
        })
        .collect()
}

/// 檢查監視的資料夾（qBittorrent `TorrentFilesWatcher::doSetWatchedFolder`：不能空白、要是絕對路徑、
/// 不能重複、資料夾要存在）。
pub fn validate(folders: &[WatchedFolder]) -> Result<(), crate::backend::BackendError> {
    (0..folders.len()).try_for_each(|i| check(folders, i))
}

/// 檢查第 `i` 個（設定頁在每一列底下即時顯示問題）。
pub fn check(folders: &[WatchedFolder], i: usize) -> Result<(), crate::backend::BackendError> {
    use crate::backend::BackendError;
    if let Some(f) = folders.get(i) {
        let path = f.path.trim();
        if path.is_empty() {
            return Err(BackendError::new(
                "有一個監視的資料夾沒有填路徑",
                "請輸入資料夾的完整路徑，或按「移除」刪掉這一列",
            ));
        }
        if !Path::new(path).is_absolute() {
            return Err(BackendError::new(
                format!("監視的資料夾「{path}」不是完整路徑"),
                format!("請輸入完整的路徑，例如 {}", crate::platform::example_path("torrents")),
            ));
        }
        if folders[..i].iter().any(|g| Path::new(g.path.trim()) == Path::new(path)) {
            return Err(BackendError::new(
                format!("資料夾「{path}」重複了"),
                "同一個資料夾只要監視一次，請刪掉重複的那一列",
            ));
        }
        if !Path::new(path).is_dir() {
            return Err(BackendError::new(format!("找不到資料夾「{path}」"), "請確認路徑正確，或先建立這個資料夾"));
        }
        let save = f.save_path.trim();
        if !save.is_empty() && !Path::new(save).is_absolute() {
            return Err(BackendError::new(
                format!("「{path}」的儲存路徑不是完整路徑"),
                "請輸入完整的路徑，或留空使用預設儲存路徑",
            ));
        }
    }
    Ok(())
}

/// 找到的 torrent。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Torrent { name: String, data: Vec<u8>, save_path: String, category: String },
    Magnet { link: String, save_path: String, category: String },
}

/// 記下讀不懂的 .torrent 試了幾次。
#[derive(Clone, Debug, Default)]
pub struct WatchState {
    pub failed: HashMap<PathBuf, u32>,
}

/// 背景執行緒看完一次的結果（交回 App）。
#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub state: WatchState,
    pub found: Vec<Found>,
    pub log: Vec<String>,
}

/// 看一次全部監視的資料夾：加入的 torrent 檔刪除、試太多次的改名，回傳找到的與要寫進紀錄的
/// 訊息。`default_save_path` 是沒有填儲存路徑時用的（子資料夾要接在它後面）。
pub fn scan(folders: &[WatchedFolder], default_save_path: &str, state: &mut WatchState) -> (Vec<Found>, Vec<String>) {
    let mut found = Vec::new();
    let mut log = Vec::new();
    let watched: Vec<PathBuf> = folders.iter().map(|f| PathBuf::from(f.path.trim())).collect();
    for folder in folders {
        let root = PathBuf::from(folder.path.trim());
        process_folder(&root, &root, folder, default_save_path, &watched, state, &mut found, &mut log);
    }
    // 已經不存在的不用再記。
    state.failed.retain(|p, _| p.exists());
    (found, log)
}

#[allow(clippy::too_many_arguments)]
fn process_folder(
    path: &Path,
    root: &Path,
    folder: &WatchedFolder,
    default_save_path: &str,
    watched: &[PathBuf],
    state: &mut WatchState,
    found: &mut Vec<Found>,
    log: &mut Vec<String>,
) {
    let Ok(entries) = std::fs::read_dir(path) else { return };
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => dirs.push(p),
            Ok(t) if t.is_file() => files.push(p),
            _ => {}
        }
    }
    files.sort();
    dirs.sort();
    // 子資料夾裡的：儲存路徑接上子資料夾的相對路徑。
    let save_path = {
        let base = if folder.save_path.trim().is_empty() { default_save_path } else { folder.save_path.trim() };
        match path.strip_prefix(root) {
            Ok(rel) if !rel.as_os_str().is_empty() => Path::new(base).join(rel).display().to_string(),
            _ => folder.save_path.trim().to_string(),
        }
    };
    let category = folder.category.trim().to_string();
    for file in files {
        let ext = file.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
        match ext.as_deref() {
            Some("magnet") => match read_limited(&file, MAGNET_FILE_MAX) {
                Some(text) => {
                    for line in String::from_utf8_lossy(&text).lines().map(str::trim).filter(|l| !l.is_empty()) {
                        if line.to_ascii_lowercase().starts_with("magnet:?") {
                            found.push(Found::Magnet {
                                link: line.to_string(),
                                save_path: save_path.clone(),
                                category: category.clone(),
                            });
                        } else {
                            log.push(format!("「{}」裡有一行不是磁力連結：{line}", file.display()));
                        }
                    }
                    let _ = std::fs::remove_file(&file);
                }
                None => log.push(format!("無法讀取磁力連結檔「{}」（打不開或超過 100 MiB）", file.display())),
            },
            Some("torrent") => {
                let data = read_limited(&file, TORRENT_FILE_MAX);
                if let Some(data) = data.filter(|d| librqbit::torrent_from_bytes(d).is_ok()) {
                    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    found.push(Found::Torrent { name, data, save_path: save_path.clone(), category: category.clone() });
                    let _ = std::fs::remove_file(&file);
                    state.failed.remove(&file);
                } else {
                    // 可能還在寫入；之後再試，太多次就放棄（qBittorrent processFailedTorrents）。
                    let tries = state.failed.entry(file.clone()).or_insert(0);
                    if *tries >= MAX_FAILED_RETRIES {
                        let rejected = PathBuf::from(format!("{}.qbt_rejected", file.display()));
                        let _ = std::fs::rename(&file, &rejected);
                        state.failed.remove(&file);
                        log.push(format!("讀不懂的 torrent 檔，已改名成「{}」", rejected.display()));
                    } else {
                        *tries += 1;
                    }
                }
            }
            _ => {}
        }
    }
    if folder.recursive {
        for dir in dirs {
            // 本身也是監視資料夾的子資料夾跳過（qBittorrent 同）。
            if !watched.contains(&dir) {
                process_folder(&dir, root, folder, default_save_path, watched, state, found, log);
            }
        }
    }
}

fn read_limited(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn temp(name: &str) -> TempDir {
        let p = std::env::temp_dir().join(format!("qbt-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    /// 一個最小的單檔 torrent（bencode）。
    pub(crate) fn torrent_bytes() -> Vec<u8> {
        let mut info = b"d6:lengthi5e4:name5:a.bin12:piece lengthi16384e6:pieces20:".to_vec();
        info.extend_from_slice(&[7u8; 20]);
        info.push(b'e');
        let mut t = b"d4:info".to_vec();
        t.extend_from_slice(&info);
        t.push(b'e');
        t
    }

    fn folder(path: &Path, recursive: bool) -> WatchedFolder {
        WatchedFolder {
            path: path.display().to_string(), recursive, save_path: String::new(), category: "監視".into()
        }
    }

    #[test]
    fn json_round_trip() {
        let folders = vec![
            WatchedFolder {
                path: "/監視".into(), recursive: true, save_path: "/存放".into(), category: "影片".into()
            },
            WatchedFolder::new("/另一個"),
        ];
        assert_eq!(from_json(&to_json(&folders)), folders);
        assert!(from_json("不是 JSON").is_empty());
        assert_eq!(from_json(r#"[{"path":"/a"},{"recursive":true}]"#), vec![WatchedFolder::new("/a")]);
    }

    #[test]
    fn validation() {
        let dir = temp("validate");
        let ok = folder(&dir.0, false);
        assert!(validate(std::slice::from_ref(&ok)).is_ok());
        assert!(validate(&[WatchedFolder::new(" ")]).is_err(), "空白");
        assert!(validate(&[WatchedFolder::new("相對/路徑")]).is_err(), "相對路徑");
        assert!(validate(&[ok.clone(), ok.clone()]).is_err(), "重複");
        assert!(validate(&[WatchedFolder::new(&dir.0.join("沒有").display().to_string())]).is_err(), "不存在");
        let mut relative_save = ok;
        relative_save.save_path = "下載".into();
        assert!(validate(&[relative_save]).is_err());
    }

    #[test]
    fn torrents_and_magnets_are_added_and_removed() {
        let dir = temp("basic");
        std::fs::write(dir.0.join("影片.torrent"), torrent_bytes()).unwrap();
        std::fs::write(
            dir.0.join("連結.magnet"),
            "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567\n\n不是連結\nMAGNET:?xt=urn:btih:abc\n",
        )
        .unwrap();
        std::fs::write(dir.0.join("說明.txt"), "略過").unwrap();
        let mut state = WatchState::default();
        let (found, log) = scan(&[folder(&dir.0, false)], &crate::platform::abs("/下載"), &mut state);
        assert_eq!(found.len(), 3);
        assert_eq!(found.iter().filter(|f| matches!(f, Found::Magnet { category, save_path, .. } if category == "監視" && save_path.is_empty())).count(), 2);
        assert!(found.iter().any(|f| matches!(f, Found::Torrent { name, .. } if name == "影片")));
        assert_eq!(log.len(), 1, "不是磁力連結的那一行");
        assert!(!dir.0.join("影片.torrent").exists() && !dir.0.join("連結.magnet").exists(), "加入後刪除");
        assert!(dir.0.join("說明.txt").exists());
    }

    #[test]
    fn broken_torrents_are_retried_then_rejected() {
        let dir = temp("broken");
        let file = dir.0.join("下載中.torrent");
        std::fs::write(&file, b"d4:info").unwrap();
        let mut state = WatchState::default();
        for _ in 0..MAX_FAILED_RETRIES {
            let (found, _) = scan(&[folder(&dir.0, false)], &crate::platform::abs("/下載"), &mut state);
            assert!(found.is_empty());
            assert!(file.exists(), "還在等它寫完");
        }
        let (_, log) = scan(&[folder(&dir.0, false)], &crate::platform::abs("/下載"), &mut state);
        assert!(!file.exists());
        assert!(dir.0.join("下載中.torrent.qbt_rejected").exists());
        assert_eq!(log.len(), 1);
        // 寫完了就加入。
        std::fs::write(&file, torrent_bytes()).unwrap();
        let (found, _) = scan(&[folder(&dir.0, false)], &crate::platform::abs("/下載"), &mut state);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn subfolders_only_when_recursive() {
        let dir = temp("recursive");
        let sub = dir.0.join("影集").join("第一季");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("a.torrent"), torrent_bytes()).unwrap();
        let mut state = WatchState::default();
        let (found, _) = scan(&[folder(&dir.0, false)], &crate::platform::abs("/下載"), &mut state);
        assert!(found.is_empty(), "沒有勾包含子資料夾");
        let (found, _) = scan(&[folder(&dir.0, true)], &crate::platform::abs("/下載"), &mut state);
        assert!(
            matches!(&found[0], Found::Torrent { save_path, .. } if *save_path == crate::platform::abs("/下載/影集/第一季")),
            "{found:?}"
        );
        // 子資料夾本身也是監視資料夾：交給它自己。
        std::fs::write(sub.join("b.torrent"), torrent_bytes()).unwrap();
        let mut sub_folder = folder(&sub, false);
        sub_folder.save_path = "/別處".into();
        let (found, _) = scan(&[folder(&dir.0, true), sub_folder], &crate::platform::abs("/下載"), &mut state);
        assert_eq!(found.len(), 1);
        assert!(matches!(&found[0], Found::Torrent { save_path, .. } if save_path == "/別處"));
    }
}
