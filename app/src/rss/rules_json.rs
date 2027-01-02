// qbt-rs — 自動下載規則的匯入／匯出
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 檔案格式同 qBittorrent 的「匯出規則（JSON）」：`AutoDownloader::exportRules` 產生
// `{ "規則名稱": { ...AutoDownloadRule::toJsonObject()... } }`，鍵名照
// src/base/rss/rss_autodownloadrule.cpp（Copyright (C) 2017-2024 Vladimir Golovnev，GPLv2+）。
// 匯入同 `fromJsonObject`：缺少的欄位用預設值；「affectedFeeds」與「previouslyMatchedEpisodes」
// 可以是字串或陣列；新增參數優先讀 `torrentParams`，沒有才讀舊的 savePath／assignedCategory／
// addPaused。qBittorrent 的舊格式（.rssrules，Qt 二進位）不支援。

use serde_json::{json, Map, Value};

use super::parser::parse_date;
use super::rule::Rule;

/// RFC 2822 日期（同 Qt::RFC2822Date）。
pub fn rfc2822(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.to_rfc2822()).unwrap_or_default()
}

pub fn rule_to_json(rule: &Rule) -> Value {
    let stopped = match rule.add_stopped {
        Some(v) => Value::Bool(v),
        None => Value::Null,
    };
    let mut params = Map::new();
    if !rule.category.is_empty() {
        params.insert("category".into(), json!(rule.category));
    }
    if !rule.save_path.is_empty() {
        params.insert("save_path".into(), json!(rule.save_path));
        params.insert("use_auto_tmm".into(), json!(false));
    }
    if let Some(v) = rule.add_stopped {
        params.insert("stopped".into(), json!(v));
    }
    json!({
        "enabled": rule.enabled,
        "priority": rule.priority,
        "useRegex": rule.use_regex,
        "mustContain": rule.must_contain,
        "mustNotContain": rule.must_not_contain,
        "episodeFilter": rule.episode_filter,
        "affectedFeeds": rule.feed_urls,
        "lastMatch": rule.last_match.map(rfc2822).unwrap_or_default(),
        "ignoreDays": rule.ignore_days,
        "smartFilter": rule.smart_filter,
        "previouslyMatchedEpisodes": rule.previously_matched,
        "addPaused": stopped,
        "savePath": rule.save_path,
        "assignedCategory": rule.category,
        "torrentParams": Value::Object(params),
    })
}

/// 匯出成 qBittorrent 的 JSON 格式。
pub fn export_rules(rules: &[Rule]) -> String {
    let mut root = Map::new();
    for rule in rules {
        root.insert(rule.name.clone(), rule_to_json(rule));
    }
    serde_json::to_string_pretty(&Value::Object(root)).unwrap_or_else(|_| "{}".into())
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(items)) => items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    }
}

fn optional_bool(value: Option<&Value>) -> Option<bool> {
    value.and_then(Value::as_bool)
}

pub fn rule_from_json(name: &str, obj: &Map<String, Value>) -> Rule {
    let text = |key: &str| obj.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let int =
        |key: &str| obj.get(key).and_then(Value::as_i64).unwrap_or(0).clamp(i32::MIN.into(), i32::MAX.into()) as i32;
    let mut rule = Rule::new(name);
    rule.enabled = obj.get("enabled").and_then(Value::as_bool).unwrap_or(true);
    rule.priority = int("priority");
    rule.use_regex = obj.get("useRegex").and_then(Value::as_bool).unwrap_or(false);
    rule.must_contain = text("mustContain");
    rule.must_not_contain = text("mustNotContain");
    rule.episode_filter = text("episodeFilter");
    rule.last_match = parse_date(&text("lastMatch"), None);
    rule.ignore_days = int("ignoreDays");
    rule.smart_filter = obj.get("smartFilter").and_then(Value::as_bool).unwrap_or(false);
    rule.feed_urls = string_list(obj.get("affectedFeeds"));
    rule.previously_matched = string_list(obj.get("previouslyMatchedEpisodes"));
    match obj.get("torrentParams").and_then(Value::as_object) {
        Some(params) => {
            rule.save_path = params.get("save_path").and_then(Value::as_str).unwrap_or_default().to_string();
            rule.category = params.get("category").and_then(Value::as_str).unwrap_or_default().to_string();
            rule.add_stopped = optional_bool(params.get("stopped"));
        }
        None => {
            rule.save_path = text("savePath");
            rule.category = text("assignedCategory");
            rule.add_stopped = optional_bool(obj.get("addPaused"));
        }
    }
    rule
}

/// 讀 qBittorrent 匯出的 JSON。錯誤訊息寫成「發生什麼事＋怎麼處理」。
pub fn import_rules(text: &str) -> Result<Vec<Rule>, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| "這個檔案不是 JSON 格式的規則，請選 qBittorrent 或 qbt-rs 匯出的 .json 檔".to_string())?;
    let Value::Object(root) = value else {
        return Err("檔案的內容不是規則清單，請選 qBittorrent 或 qbt-rs 匯出的 .json 檔".into());
    };
    let mut rules = Vec::new();
    for (name, value) in &root {
        // 同原版：規則名稱優先用鍵，空的才用物件裡的 "name"。
        let Value::Object(obj) = value else {
            return Err(format!("規則「{name}」的格式不對，請確認檔案沒有被修改過"));
        };
        let name = if name.is_empty() { obj.get("name").and_then(Value::as_str).unwrap_or_default() } else { name };
        if name.trim().is_empty() {
            return Err("檔案裡有沒有名稱的規則，請確認檔案沒有被修改過".into());
        }
        rules.push(rule_from_json(name, obj));
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut rule = Rule::new("動畫");
        rule.must_contain = "1080p|BD".into();
        rule.episode_filter = "1x2;8-15;".into();
        rule.feed_urls = vec!["https://a.example/rss".into()];
        rule.previously_matched = vec!["1x02".into()];
        rule.category = "影片".into();
        rule.save_path = "/data/動畫".into();
        rule.add_stopped = Some(true);
        rule.last_match = Some(1_763_000_000_000);
        rule.ignore_days = 3;
        rule.priority = 5;
        let text = export_rules(std::slice::from_ref(&rule));
        assert!(text.contains("\"mustContain\": \"1080p|BD\""));
        let back = import_rules(&text).unwrap();
        assert_eq!(back, vec![rule]);
    }

    #[test]
    fn reads_qbittorrent_exports_with_old_keys_and_strings() {
        let text = r#"{ "舊規則": {
            "enabled": false, "mustContain": "x", "affectedFeeds": "https://b.example/rss",
            "previouslyMatchedEpisodes": "1x01", "savePath": "/old", "assignedCategory": "c",
            "addPaused": false, "lastMatch": "Sat, 07 Sep 2002 00:00:01 +0800" } }"#;
        let rules = import_rules(text).unwrap();
        let r = &rules[0];
        assert_eq!(r.name, "舊規則");
        assert!(!r.enabled);
        assert_eq!(r.feed_urls, vec!["https://b.example/rss".to_string()]);
        assert_eq!(r.previously_matched, vec!["1x01".to_string()]);
        assert_eq!((r.save_path.as_str(), r.category.as_str(), r.add_stopped), ("/old", "c", Some(false)));
        assert!(r.last_match.is_some());
    }

    #[test]
    fn bad_files_are_explained() {
        assert!(import_rules("not json").unwrap_err().contains("JSON"));
        assert!(import_rules("[1,2]").unwrap_err().contains("不是規則清單"));
        assert!(import_rules(r#"{"a": 1}"#).unwrap_err().contains("「a」"));
    }
}
