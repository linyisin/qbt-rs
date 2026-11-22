// qbt-rs — 搜尋分頁的保存：搜尋紀錄、開著的分頁與結果、搜尋設定
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 檔案與格式同 qBittorrent 的 SearchWidget（src/gui/search/searchwidget.cpp，Copyright (C) 2015-2025
// Vladimir Golovnev 等，GPLv2+）：資料資料夾的 SearchUI/ 底下
//   - History.txt：一行一筆搜尋關鍵字，舊的在前；最多 `Search/HistoryLength` 筆（預設 50，0 表示不保存）
//   - Session.json：{"Tabs": [{"ID", "SearchPattern"}], "CurrentTab": ID}（`Search/StoreSearchJobs`，預設關閉）
//   - <ID>.json：那個分頁的結果（`Search/StoreSearchJobResults`，預設關閉），鍵名 FileName、FileURL、
//     FileSize、SeedersCount、LeechersCount、EngineName、SiteURL、DescrLink、PubDate
// qBittorrent 的這三個設定在「選項 → 進階」與搜尋分頁；這裡放在 SearchUI/settings.json，連同搜尋外掛
// 用的 proxy（qBittorrent 用全域 proxy 設定，qbt-rs 還沒有全域 proxy）。

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::SearchResult;

/// 檔案最大多大（同原版的 10 MiB 上限）。
const MAX_FILE_SIZE: u64 = 10 * 1024 * 1024;

/// 搜尋紀錄最多幾筆（同原版 `Preferences::setSearchHistoryLength` 的上限 99）。
pub const MAX_HISTORY_LENGTH: usize = 99;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSettings {
    /// 保留幾筆搜尋紀錄；0 表示不保存。
    pub history_length: usize,
    /// 結束時記住開著的分頁，下次啟動時恢復。
    pub store_tabs: bool,
    /// 連同分頁的結果一起記住。
    pub store_results: bool,
    /// 搜尋外掛用的 proxy：`http://主機:埠` 或 `socks5://主機:埠`（也可以 socks4、socks5h）；空字串表示不用。
    pub proxy: String,
}

impl Default for SearchSettings {
    fn default() -> Self {
        SearchSettings { history_length: 50, store_tabs: false, store_results: false, proxy: String::new() }
    }
}

impl SearchSettings {
    /// 執行 Python 外掛時要加的環境變數（同 `SearchPluginManager::applyProxySettings`：HTTP proxy 給
    /// urllib 用的 http_proxy／https_proxy，SOCKS 給 nova3 helpers 的 qbt_socks_proxy）。
    pub fn proxy_env(&self) -> Vec<(&'static str, String)> {
        let proxy = self.proxy.trim();
        if proxy.is_empty() {
            return Vec::new();
        }
        if proxy.starts_with("socks") {
            vec![("qbt_socks_proxy", proxy.to_string())]
        } else {
            vec![("http_proxy", proxy.to_string()), ("https_proxy", proxy.to_string())]
        }
    }

    /// 檢查 proxy 網址；錯誤訊息是「發生什麼事＋怎麼處理」。
    pub fn check_proxy(text: &str) -> Result<String, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(String::new());
        }
        match reqwest::Url::parse(text) {
            Ok(url)
                if matches!(url.scheme(), "http" | "socks4" | "socks5" | "socks5h")
                    && url.host().is_some()
                    && url.port().is_some() =>
            {
                Ok(text.to_string())
            }
            _ => Err("proxy 的格式不對，請輸入像「http://127.0.0.1:8080」或「socks5://127.0.0.1:1080」這樣含連接埠的網址".into()),
        }
    }
}

fn ui_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("SearchUI")
}

fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_SIZE {
        return None;
    }
    std::fs::read(path).ok()
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

pub fn load_settings(data_dir: &Path) -> SearchSettings {
    let d = SearchSettings::default();
    let Some(value) = read_limited(&ui_dir(data_dir).join("settings.json")).and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return d;
    };
    SearchSettings {
        history_length: value["HistoryLength"].as_u64().map_or(d.history_length, |v| (v as usize).min(MAX_HISTORY_LENGTH)),
        store_tabs: value["StoreSearchJobs"].as_bool().unwrap_or(d.store_tabs),
        store_results: value["StoreSearchJobResults"].as_bool().unwrap_or(d.store_results),
        proxy: value["Proxy"].as_str().unwrap_or_default().to_string(),
    }
}

pub fn save_settings(data_dir: &Path, s: &SearchSettings) -> Result<(), String> {
    let value = json!({
        "HistoryLength": s.history_length,
        "StoreSearchJobs": s.store_tabs,
        "StoreSearchJobResults": s.store_results,
        "Proxy": s.proxy,
    });
    write(&ui_dir(data_dir).join("settings.json"), serde_json::to_string_pretty(&value).unwrap_or_default().as_bytes())
}

pub fn load_history(data_dir: &Path) -> Vec<String> {
    read_limited(&ui_dir(data_dir).join("History.txt"))
        .map(|b| String::from_utf8_lossy(&b).split('\n').filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// 把 `pattern` 放到紀錄最後（已經有就移過去），超過長度就丟掉最舊的（同 `SearchWidget::updateHistory`）。
pub fn add_to_history(history: &mut Vec<String>, pattern: &str, length: usize) {
    if length == 0 {
        history.clear();
        return;
    }
    history.retain(|p| p != pattern);
    history.push(pattern.to_string());
    if history.len() > length {
        let excess = history.len() - length;
        history.drain(..excess);
    }
}

pub fn save_history(data_dir: &Path, history: &[String]) -> Result<(), String> {
    let path = ui_dir(data_dir).join("History.txt");
    if history.is_empty() {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    write(&path, history.join("\n").as_bytes())
}

/// 存下來的一個分頁。
#[derive(Clone, Debug, PartialEq)]
pub struct StoredTab {
    pub id: String,
    pub pattern: String,
    pub results: Vec<SearchResult>,
}

fn result_to_json(r: &SearchResult, engine_name: &str) -> Value {
    json!({
        "FileName": r.name,
        "FileURL": r.file_url,
        "FileSize": r.size,
        "SeedersCount": r.seeders,
        "LeechersCount": r.leechers,
        "EngineName": engine_name,
        "SiteURL": r.site_url,
        "DescrLink": r.desc_link,
        // qBittorrent 存 ISO 日期字串；這裡也寫成 ISO（UTC），讀的時候兩種都接受。
        "PubDate": r.pub_date.and_then(|s| chrono::DateTime::from_timestamp(s, 0)).map(|d| d.to_rfc3339()).unwrap_or_default(),
    })
}

fn result_from_json(v: &Value) -> Option<SearchResult> {
    let int = |key: &str| v[key].as_i64().unwrap_or(-1);
    let pub_date = match &v["PubDate"] {
        Value::String(s) if !s.is_empty() => chrono::DateTime::parse_from_rfc3339(s)
            .map(|d| d.timestamp())
            .ok()
            .or_else(|| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").ok().map(|d| d.and_utc().timestamp())),
        Value::Number(n) => n.as_i64(),
        _ => None,
    };
    Some(SearchResult {
        file_url: v["FileURL"].as_str()?.to_string(),
        name: v["FileName"].as_str()?.to_string(),
        size: int("FileSize"),
        seeders: int("SeedersCount"),
        leechers: int("LeechersCount"),
        site_url: v["SiteURL"].as_str().unwrap_or_default().to_string(),
        desc_link: v["DescrLink"].as_str().unwrap_or_default().to_string(),
        pub_date,
    })
}

/// 存開著的分頁（`results`：要不要連結果一起存）。`engine_name` 把結果的網站換成外掛名稱。
pub fn save_session(
    data_dir: &Path,
    tabs: &[StoredTab],
    current: Option<&str>,
    results: bool,
    engine_name: impl Fn(&str) -> String,
) -> Result<(), String> {
    let dir = ui_dir(data_dir);
    // 先清掉舊的結果檔（關掉的分頁）。
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".json") && name != "Session.json" && name != "settings.json" {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let session = json!({
        "Tabs": tabs.iter().map(|t| json!({"ID": t.id, "SearchPattern": t.pattern})).collect::<Vec<_>>(),
        "CurrentTab": current.unwrap_or_default(),
    });
    write(&dir.join("Session.json"), serde_json::to_string_pretty(&session).unwrap_or_default().as_bytes())?;
    if results {
        for tab in tabs {
            let list: Vec<Value> = tab.results.iter().map(|r| result_to_json(r, &engine_name(&r.site_url))).collect();
            write(&dir.join(format!("{}.json", tab.id)), serde_json::to_string(&list).unwrap_or_default().as_bytes())?;
        }
    }
    Ok(())
}

/// 不再保存分頁：刪掉 Session.json 與結果檔。
pub fn remove_session(data_dir: &Path) {
    let dir = ui_dir(data_dir);
    let _ = std::fs::remove_file(dir.join("Session.json"));
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".json") && name != "settings.json" {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// 讀存下來的分頁：（分頁, 目前的分頁 ID）。格式不對就當作沒有（同原版只記錄錯誤）。
pub fn load_session(data_dir: &Path, results: bool) -> (Vec<StoredTab>, Option<String>) {
    let dir = ui_dir(data_dir);
    let Some(value) = read_limited(&dir.join("Session.json")).and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        return (Vec::new(), None);
    };
    let Some(list) = value["Tabs"].as_array() else {
        return (Vec::new(), None);
    };
    let mut tabs = Vec::new();
    for tab in list {
        let (Some(id), Some(pattern)) = (tab["ID"].as_str(), tab["SearchPattern"].as_str()) else {
            return (Vec::new(), None);
        };
        // 分頁 ID 會變成檔名：只接受英數字與 - _。
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        let results = if results {
            read_limited(&dir.join(format!("{id}.json")))
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v.as_array().map(|a| a.iter().filter_map(result_from_json).collect()))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        tabs.push(StoredTab { id: id.to_string(), pattern: pattern.to_string(), results });
    }
    (tabs, value["CurrentTab"].as_str().map(str::to_string))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("qbt-rs-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn history_keeps_the_newest() {
        let mut h = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        add_to_history(&mut h, "a", 3);
        assert_eq!(h, ["b", "c", "a"]);
        add_to_history(&mut h, "d", 3);
        assert_eq!(h, ["c", "a", "d"]);
        add_to_history(&mut h, "e", 0);
        assert!(h.is_empty());

        let d = dir("history");
        save_history(&d, &["甲".to_string(), "乙".to_string()]).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("SearchUI/History.txt")).unwrap(), "甲\n乙");
        assert_eq!(load_history(&d), ["甲", "乙"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn session_round_trip_and_settings() {
        let d = dir("session");
        let result = SearchResult {
            file_url: "magnet:?xt=urn:btih:1".into(),
            name: "ubuntu".into(),
            size: 123,
            seeders: 4,
            leechers: -1,
            site_url: "https://demo.example".into(),
            desc_link: "https://demo.example/1".into(),
            pub_date: Some(1_790_000_000),
        };
        let tabs = vec![StoredTab { id: "1".into(), pattern: "ubuntu".into(), results: vec![result] }];
        save_session(&d, &tabs, Some("1"), true, |_| "demo".into()).unwrap();
        let (loaded, current) = load_session(&d, true);
        assert_eq!(loaded, tabs);
        assert_eq!(current.as_deref(), Some("1"));
        let (no_results, _) = load_session(&d, false);
        assert!(no_results[0].results.is_empty());
        remove_session(&d);
        assert!(load_session(&d, true).0.is_empty());

        let s = SearchSettings { history_length: 10, store_tabs: true, store_results: false, proxy: "socks5://127.0.0.1:1080".into() };
        save_settings(&d, &s).unwrap();
        assert_eq!(load_settings(&d), s);
        assert_eq!(s.proxy_env(), vec![("qbt_socks_proxy", "socks5://127.0.0.1:1080".to_string())]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn proxy_urls_are_checked() {
        assert_eq!(SearchSettings::check_proxy(" ").unwrap(), "");
        assert!(SearchSettings::check_proxy("http://127.0.0.1:8080").is_ok());
        assert!(SearchSettings::check_proxy("socks5h://proxy.example:1080").is_ok());
        assert!(SearchSettings::check_proxy("127.0.0.1:8080").is_err());
        assert!(SearchSettings::check_proxy("ftp://x:1").is_err());
        assert!(SearchSettings::check_proxy("http://x").is_err(), "要有連接埠");
        let http = SearchSettings { proxy: "http://p:3128".into(), ..Default::default() };
        assert_eq!(http.proxy_env().len(), 2);
    }
}
