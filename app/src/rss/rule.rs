// qbt-rs — RSS 自動下載規則
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent src/base/rss/rss_autodownloadrule.cpp 與 rss_autodownloader.cpp（2026-11-17 版）：
//   Copyright (C) 2017-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2010  Christophe Dumez <chris@qbittorrent.org>
//   GNU General Public License version 2 or later.
//
// 比對順序同原版 `AutoDownloadRule::matches`：忽略天數 → 必須包含 → 不能包含 → 集數篩選 → 智慧集數篩選。
// 「必須包含／不能包含」不用正規表示式時，以 `|` 分成多組，每組再以空白分成多個萬用字元樣式
// （* 任意字串、? 任一字元、[...] 字元集合），一組裡的樣式全部符合才算這組符合；都不分大小寫。
//
// 萬用字元的轉換照 Qt 6 的 `QRegularExpression::wildcardToRegularExpression`
// （UnanchoredWildcardConversion | NonPathWildcardConversion，qBittorrent `Utils::String::wildcardToRegexPattern`）。
// Qt 的原始碼不在 ref 裡，這裡依 Qt 文件描述的規則重寫，並用單元測試確認行為。
// 正規表示式引擎不同：Qt 用 PCRE2，這裡用 Rust 的 regex crate；一般的樣式結果相同，
// 但 regex crate 不支援回溯參照與環視（lookaround），用到這些的規則在這裡會被當成不符合。

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

/// 一天的毫秒數。
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// qBittorrent 預設的智慧集數篩選樣式（`AutoDownloader::smartEpisodeFilters`）。
pub const DEFAULT_SMART_FILTERS: [&str; 4] = [
    r"s(\d+)e(\d+)",                    // s01e01
    r"(\d+)x(\d+)",                     // 01x01
    r"(\d{4}[.\-]\d{1,2}[.\-]\d{1,2})", // 2017.01.01
    r"(\d{1,2}[.\-]\d{1,2}[.\-]\d{4})", // 01.01.2017
];

/// 智慧集數篩選的設定（qBittorrent 裡是 AutoDownloader 的全域設定）。
#[derive(Clone, Debug)]
pub struct SmartFilter {
    regex: Option<Regex>,
    /// 已經下載過的集數，標題含 REPACK 或 PROPER 時再下載一次。
    pub download_repacks: bool,
}

impl SmartFilter {
    pub fn new(filters: &[&str], download_repacks: bool) -> Self {
        // `(?:_|\b)(?:樣式1|樣式2…)(?:_|\b)`，不分大小寫、x 模式、Unicode（同原版的旗標）。
        let pattern = format!(r"(?:_|\b)(?:{})(?:_|\b)", filters.join("|"));
        let regex = RegexBuilder::new(&pattern).case_insensitive(true).ignore_whitespace(true).build().ok();
        SmartFilter { regex, download_repacks }
    }

    /// 從標題算出集數，例如「Show.S01E05」→「1x5」；認不出來就回傳空字串。
    pub fn episode_name(&self, title: &str) -> String {
        let Some(captures) = self.regex.as_ref().and_then(|r| r.captures(title)) else {
            return String::new();
        };
        captures
            .iter()
            .skip(1)
            .flatten()
            .map(|m| m.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<i64>().map(|n| n.to_string()).unwrap_or_else(|_| s.to_string()))
            .collect::<Vec<_>>()
            .join("x")
    }
}

impl Default for SmartFilter {
    fn default() -> Self {
        SmartFilter::new(&DEFAULT_SMART_FILTERS, true)
    }
}

/// 一條自動下載規則。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    /// 數字小的先比對（`AutoDownloader::sortRules`）。
    pub priority: i32,
    pub use_regex: bool,
    /// 原始字串；不用正規表示式時以 `|` 分成多組。
    pub must_contain: String,
    pub must_not_contain: String,
    /// 例如 `1x2;8-15;20-;`。
    pub episode_filter: String,
    pub smart_filter: bool,
    /// 套用到哪些 feed（網址）。
    pub feed_urls: Vec<String>,
    /// 符合一次之後，這麼多天內的文章都略過；0 表示不限制。
    pub ignore_days: i32,
    /// 上次符合的文章日期（Unix 毫秒）。
    pub last_match: Option<i64>,
    /// 智慧篩選已經下載過的集數。
    pub previously_matched: Vec<String>,
    /// 新增 torrent 的參數；空字串表示用預設。
    pub save_path: String,
    pub category: String,
    /// `None`：照全域設定；`Some(true)`：加入後停止；`Some(false)`：加入後開始。
    pub add_stopped: Option<bool>,
}

impl Rule {
    /// 新規則的預設值同 qBittorrent 的 `AutoDownloadRuleData`：啟用、優先度 0。
    pub fn new(name: impl Into<String>) -> Self {
        Rule {
            name: name.into(),
            enabled: true,
            priority: 0,
            use_regex: false,
            must_contain: String::new(),
            must_not_contain: String::new(),
            episode_filter: String::new(),
            smart_filter: false,
            feed_urls: Vec::new(),
            ignore_days: 0,
            last_match: None,
            previously_matched: Vec::new(),
            save_path: String::new(),
            category: String::new(),
            add_stopped: None,
        }
    }

    fn tokens(&self, raw: &str) -> Vec<String> {
        let list: Vec<String> =
            if self.use_regex { vec![raw.to_string()] } else { raw.split('|').map(str::to_string).collect() };
        if list.len() == 1 && list[0].is_empty() {
            Vec::new()
        } else {
            list
        }
    }

    fn matches_expression(&self, title: &str, expression: &str, cache: &mut RegexCache) -> bool {
        if expression.is_empty() {
            return true;
        }
        if self.use_regex {
            return cache.get(expression, true).is_some_and(|r| r.is_match(title));
        }
        expression.split_whitespace().all(|wildcard| cache.get(wildcard, false).is_some_and(|r| r.is_match(title)))
    }

    fn matches_must_contain(&self, title: &str, cache: &mut RegexCache) -> bool {
        let list = self.tokens(&self.must_contain);
        list.is_empty() || list.iter().any(|e| self.matches_expression(title, e, cache))
    }

    fn matches_must_not_contain(&self, title: &str, cache: &mut RegexCache) -> bool {
        let list = self.tokens(&self.must_not_contain);
        list.is_empty() || !list.iter().any(|e| self.matches_expression(title, e, cache))
    }

    fn matches_episode_filter(&self, title: &str, cache: &mut RegexCache) -> bool {
        if self.episode_filter.is_empty() {
            return true;
        }
        static FILTER: LazyLock<Regex> = LazyLock::new(|| {
            RegexBuilder::new(r"(^\d{1,4})x(.*;$)").case_insensitive(true).build().expect("固定的正規表示式")
        });
        let Some(c) = FILTER.captures(&self.episode_filter) else {
            return false;
        };
        let season = c.get(1).map_or("", |m| m.as_str());
        let season_ours: i64 = season.parse().unwrap_or(0);
        for raw in c.get(2).map_or("", |m| m.as_str()).split(';') {
            let mut episode = raw;
            if episode.is_empty() {
                continue;
            }
            while episode.len() > 1 && episode.starts_with('0') {
                episode = &episode[1..];
            }
            if episode.contains('-') {
                // 範圍：從標題裡找出季與集。
                const P1: &str = r"\bs0?(\d{1,4})[ -_\.]?e(0?\d{1,4})(?:\D|\b)";
                const P2: &str = r"\b(\d{1,4})x(0?\d{1,4})(?:\D|\b)";
                let found = [P1, P2]
                    .into_iter()
                    .find_map(|p| cache.get(p, true).and_then(|r| r.captures(title)).map(|c| (int(&c, 1), int(&c, 2))));
                if let Some((season_theirs, episode_theirs)) = found {
                    if let Some(start) = episode.strip_suffix('-') {
                        // 沒有上限的範圍
                        let episode_ours: i64 = start.parse().unwrap_or(0);
                        if (season_theirs == season_ours && episode_theirs >= episode_ours)
                            || season_theirs > season_ours
                        {
                            return true;
                        }
                    } else {
                        let parts: Vec<&str> = episode.split('-').collect();
                        let first: i64 = parts.first().and_then(|s| s.parse().ok()).unwrap_or(0);
                        let last: i64 = parts.last().and_then(|s| s.parse().ok()).unwrap_or(0);
                        if first > last {
                            continue; // 這一段整個忽略
                        }
                        if season_theirs == season_ours && first <= episode_theirs && last >= episode_theirs {
                            return true;
                        }
                    }
                }
            } else {
                let pattern = format!(r"\b(?:s0?{season}[ -_\.]?e0?{episode}|{season}x0?{episode})(?:\D|\b)");
                if cache.get(&pattern, true).is_some_and(|r| r.is_match(title)) {
                    return true;
                }
            }
        }
        false
    }

    /// 智慧集數篩選：同一集只下載一次。符合時回傳要記下的集數。
    fn matches_smart_filter(&self, title: &str, smart: &SmartFilter) -> Option<Vec<String>> {
        if !self.smart_filter {
            return Some(Vec::new());
        }
        let episode = smart.episode_name(title);
        if episode.is_empty() {
            return None; // 認不出集數的文章不下載
        }
        if !self.previously_matched.contains(&episode) {
            return Some(vec![episode]);
        }
        if !smart.download_repacks {
            return None;
        }
        let upper = title.to_uppercase();
        let is_repack = upper.contains("REPACK");
        let is_proper = upper.contains("PROPER");
        if !is_repack && !is_proper {
            return None;
        }
        let full =
            format!("{episode}{}{}", if is_repack { "-REPACK" } else { "" }, if is_proper { "-PROPER" } else { "" });
        if self.previously_matched.contains(&full) {
            return None;
        }
        let mut computed = vec![full];
        if is_repack && is_proper {
            computed.push(format!("{episode}-REPACK"));
            computed.push(format!("{episode}-PROPER"));
        }
        Some(computed)
    }

    /// 文章是否符合這條規則（不改變規則的狀態）。符合時回傳智慧篩選要記下的集數。
    pub fn matches(&self, title: &str, date: i64, smart: &SmartFilter, cache: &mut RegexCache) -> Option<Vec<String>> {
        if self.ignore_days > 0 {
            if let Some(last) = self.last_match {
                if date < last + i64::from(self.ignore_days) * DAY_MS {
                    return None;
                }
            }
        }
        if !self.matches_must_contain(title, cache)
            || !self.matches_must_not_contain(title, cache)
            || !self.matches_episode_filter(title, cache)
        {
            return None;
        }
        self.matches_smart_filter(title, smart)
    }

    /// 比對並接受：符合時記下比對日期與集數（`AutoDownloadRule::accepts`）。
    pub fn accepts(&mut self, title: &str, date: i64, smart: &SmartFilter, cache: &mut RegexCache) -> bool {
        let Some(episodes) = self.matches(title, date, smart, cache) else {
            return false;
        };
        self.last_match = Some(date);
        self.previously_matched.extend(episodes);
        true
    }
}

fn int(c: &regex::Captures<'_>, i: usize) -> i64 {
    c.get(i).and_then(|m| m.as_str().parse().ok()).unwrap_or(0)
}

/// 編譯過的正規表示式快取（同原版的 `cachedRegexes`）。無效的樣式記成 `None`。
#[derive(Default)]
pub struct RegexCache {
    map: HashMap<(String, bool), Option<Regex>>,
}

impl RegexCache {
    fn get(&mut self, expression: &str, is_regex: bool) -> Option<&Regex> {
        self.map
            .entry((expression.to_string(), is_regex))
            .or_insert_with(|| {
                let pattern = if is_regex { expression.to_string() } else { wildcard_to_regex(expression) };
                RegexBuilder::new(&pattern).case_insensitive(true).build().ok()
            })
            .as_ref()
    }
}

/// 萬用字元樣式轉成（不錨定的）正規表示式：`*` → `.*`、`?` → `.`、`[!a-c]` → `[^a-c]`，
/// 其他字元照字面比對。
pub fn wildcard_to_regex(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut rx = String::with_capacity(pattern.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match c {
            '*' => rx.push_str(".*"),
            '?' => rx.push('.'),
            '[' => {
                rx.push('[');
                if i < chars.len() && chars[i] == '!' {
                    rx.push('^');
                    i += 1;
                }
                if i < chars.len() && chars[i] == ']' {
                    rx.push_str(r"\]");
                    i += 1;
                }
                while i < chars.len() && chars[i] != ']' {
                    // 字元集合裡的反斜線與 regex crate 會特別處理的符號都照字面。
                    if matches!(chars[i], '\\' | '[' | '&' | '~') {
                        rx.push('\\');
                    }
                    rx.push(chars[i]);
                    i += 1;
                }
                // 沒有收尾的 `[` 留著，讓整個樣式無效（同 Qt：不符合任何標題）。
                if i < chars.len() {
                    rx.push(']');
                    i += 1;
                }
            }
            _ => rx.push_str(&regex::escape(&c.to_string())),
        }
    }
    rx
}

/// 檢查「必須包含／不能包含」的樣式（`AutomatedRssDownloader::updateMustLineValidity`）。
/// 回傳錯誤說明；萬用字元模式只回報「樣式有誤」（同原版不顯示細節）。
pub fn validate_expression(text: &str, use_regex: bool) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    if use_regex {
        return RegexBuilder::new(text).case_insensitive(true).build().map(|_| ()).map_err(|e| match e {
            regex::Error::Syntax(detail) => detail.lines().last().unwrap_or("").trim().to_string(),
            _ => "樣式太複雜".to_string(),
        });
    }
    for token in text.split('|') {
        for wildcard in token.split_whitespace() {
            if RegexBuilder::new(&wildcard_to_regex(wildcard)).case_insensitive(true).build().is_err() {
                return Err(String::new());
            }
        }
    }
    Ok(())
}

/// 集數篩選的格式（`AutomatedRssDownloader` 的 m_episodeRegex）：`1x2;8-15;20-;`。
pub fn is_valid_episode_filter(text: &str) -> bool {
    static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
        RegexBuilder::new(r"^(^\d{1,4}x(\d{1,4}(-(\d{1,4})?)?;){1,}){1,1}")
            .case_insensitive(true)
            .build()
            .expect("固定的正規表示式")
    });
    text.is_empty() || FORMAT.is_match(text)
}

/// 依優先度排序（數字小的在前；同優先度維持原本順序）。
pub fn sort_rules(rules: &mut [Rule]) {
    rules.sort_by_key(|r| r.priority);
}

/// qBittorrent `Article::isSupportedTorrentURL`：HTTP(S) 網址、磁力連結或 info hash。
pub fn is_supported_torrent_url(url: &str) -> bool {
    let lower = url.get(..7).map(str::to_ascii_lowercase).unwrap_or_default();
    lower.starts_with("http:")
        || lower.starts_with("https:")
        || lower.starts_with("magnet:")
        || ((url.len() == 40 || url.len() == 64) && url.chars().all(|c| c.is_ascii_hexdigit()))
}

/// 找出第一條接受這篇文章的規則（依優先度；只看啟用而且套用到這個 feed 的規則），
/// 並更新那條規則的狀態。回傳規則的索引。
pub fn find_accepting_rule(
    rules: &mut [Rule],
    feed_url: &str,
    title: &str,
    date: i64,
    smart: &SmartFilter,
    cache: &mut RegexCache,
) -> Option<usize> {
    rules
        .iter_mut()
        .enumerate()
        .filter(|(_, r)| r.enabled && r.feed_urls.iter().any(|u| u == feed_url))
        .find_map(|(i, r)| r.accepts(title, date, smart, cache).then_some(i))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_700_000_000_000;

    fn rule() -> Rule {
        let mut r = Rule::new("測試");
        r.feed_urls = vec!["https://feed".into()];
        r
    }

    fn ok(r: &Rule, title: &str) -> bool {
        r.matches(title, T, &SmartFilter::default(), &mut RegexCache::default()).is_some()
    }

    #[test]
    fn wildcards() {
        assert_eq!(wildcard_to_regex("a*b?c"), "a.*b.c");
        assert_eq!(wildcard_to_regex("[!0-9]x"), "[^0-9]x");
        assert_eq!(wildcard_to_regex("1.0+(x)"), r"1\.0\+\(x\)");

        let mut r = rule();
        r.must_contain = "show*1080p".into();
        assert!(ok(&r, "My.Show.S01E01.1080p.WEB"));
        assert!(ok(&r, "MY SHOW 1080P"), "不分大小寫");
        assert!(!ok(&r, "My.Show.720p"));
    }

    #[test]
    fn groups_and_words() {
        let mut r = rule();
        // 空白分開的樣式要全部符合；| 分開的組只要一組符合。
        r.must_contain = "show 1080p|movie".into();
        assert!(ok(&r, "show 1080p"));
        assert!(ok(&r, "1080p show"), "順序不拘");
        assert!(!ok(&r, "show 720p"));
        assert!(ok(&r, "a movie"));
        r.must_not_contain = "cam|ts".into();
        assert!(!ok(&r, "a movie cam"));
        assert!(!ok(&r, "a movie ts"), "不錨定：子字串也算");
        assert!(ok(&Rule::new("空規則"), "什麼都符合"));
    }

    #[test]
    fn regex_mode() {
        let mut r = rule();
        r.use_regex = true;
        r.must_contain = r"^show\.s\d+e\d+".into();
        assert!(ok(&r, "Show.S01E02.x264"));
        assert!(!ok(&r, "The.Show.S01E02"));
        r.must_contain = "a|b".into();
        assert!(ok(&r, "b"), "正規表示式模式下 | 是交替，不是分組");
        r.must_contain = "(".into();
        assert!(!ok(&r, "("), "無效的樣式不符合");
    }

    #[test]
    fn episode_filter() {
        let mut r = rule();
        r.episode_filter = "1x2;8-15;20-;".into();
        assert!(ok(&r, "Show S01E02 1080p"));
        assert!(ok(&r, "Show 1x02"));
        assert!(!ok(&r, "Show S01E03"));
        assert!(ok(&r, "Show S01E08"));
        assert!(ok(&r, "Show S01E15"));
        assert!(!ok(&r, "Show S01E16"));
        assert!(ok(&r, "Show S01E25"), "20- 沒有上限");
        assert!(ok(&r, "Show S02E01"), "之後的季也算");
        assert!(!ok(&r, "Show S01E1"), "S01E1 只是 1，不在清單裡");
        r.episode_filter = "1x15-8;".into();
        assert!(!ok(&r, "Show S01E10"), "起點大於終點的範圍忽略");
        r.episode_filter = "壞掉".into();
        assert!(!ok(&r, "Show S01E10"), "格式不對就不符合");
    }

    #[test]
    fn smart_filter_downloads_each_episode_once() {
        let smart = SmartFilter::default();
        let mut cache = RegexCache::default();
        assert_eq!(smart.episode_name("Show.S01E05.720p"), "1x5");
        assert_eq!(smart.episode_name("Show 2017.01.31"), "2017.01.31");
        assert_eq!(smart.episode_name("沒有集數"), "");

        let mut r = rule();
        r.smart_filter = true;
        assert!(r.accepts("Show.S01E05.720p", T, &smart, &mut cache));
        assert!(!r.accepts("Show.S01E05.1080p", T, &smart, &mut cache), "同一集");
        assert!(r.accepts("Show.S01E05.REPACK", T, &smart, &mut cache), "REPACK 再下載一次");
        assert!(!r.accepts("Show.S01E05.REPACK.1080p", T, &smart, &mut cache));
        assert!(!r.accepts("沒有集數", T, &smart, &mut cache));
        assert_eq!(r.previously_matched, ["1x5", "1x5-REPACK"]);

        let no_repacks = SmartFilter::new(&DEFAULT_SMART_FILTERS, false);
        assert!(!r.accepts("Show.S01E05.PROPER", T, &no_repacks, &mut cache));
    }

    #[test]
    fn ignore_days_and_priority() {
        let smart = SmartFilter::default();
        let mut cache = RegexCache::default();
        let mut a = rule();
        a.name = "a".into();
        a.priority = 1;
        a.ignore_days = 2;
        let mut b = rule();
        b.name = "b".into();
        b.priority = 0;
        b.enabled = false;
        let mut rules = vec![a, b];
        sort_rules(&mut rules);
        assert_eq!(rules[0].name, "b");

        let first = find_accepting_rule(&mut rules, "https://feed", "x", T, &smart, &mut cache);
        assert_eq!(first, Some(1), "停用的規則跳過");
        assert_eq!(rules[1].last_match, Some(T));
        assert_eq!(
            find_accepting_rule(&mut rules, "https://feed", "y", T + DAY_MS, &smart, &mut cache),
            None,
            "兩天內略過"
        );
        assert_eq!(find_accepting_rule(&mut rules, "https://feed", "z", T + 2 * DAY_MS, &smart, &mut cache), Some(1));
        assert_eq!(
            find_accepting_rule(&mut rules, "https://other", "z", T + 9 * DAY_MS, &smart, &mut cache),
            None,
            "沒套用到的 feed"
        );
    }

    #[test]
    fn validation() {
        assert!(validate_expression("", true).is_ok());
        assert!(validate_expression(r"s\d+e\d+", true).is_ok());
        assert!(validate_expression("(unclosed", true).is_err());
        assert!(validate_expression("show* 1080p|movie", false).is_ok());
        assert!(validate_expression("[abc", false).is_err(), "沒有收尾的字元集合");
        assert!(is_valid_episode_filter(""));
        assert!(is_valid_episode_filter("1x2;8-15;5;30-;"));
        assert!(!is_valid_episode_filter("1x2"), "要以分號結尾");
        assert!(!is_valid_episode_filter("x2;"));
    }

    #[test]
    fn supported_urls() {
        assert!(is_supported_torrent_url("https://example.com/a.torrent"));
        assert!(is_supported_torrent_url("MAGNET:?xt=urn:btih:abc"));
        assert!(is_supported_torrent_url("0123456789abcdef0123456789abcdef01234567"));
        assert!(!is_supported_torrent_url("ftp://example.com/a.torrent"));
        assert!(!is_supported_torrent_url(""));
    }
}
