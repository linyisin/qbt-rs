// qbt-rs — RSS 2.0／Atom 解析
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent src/base/rss/rss_parser.cpp（2026-11-17 版）：
//   Copyright (C) 2015-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2012  Christophe Dumez <chris@qbittorrent.org>
//   GNU General Public License version 2 or later.
// 日期解析（`parse_date`）在 qBittorrent 裡註明「Ported to Qt from KDElibs4」。
//
// 行為照原版：
// - 根元素是 <rss> 就找第一個 <channel>；是 <feed> 就當 Atom。
// - channel 的 lastBuildDate（Atom 是 updated）和上次一樣時，視為沒有更新，不讀文章。
// - 種子網址：type 為 application/x-bittorrent 的 enclosure；沒有就用沒標 type 的 enclosure；
//   <link> 是 magnet: 開頭時也當成種子網址；最後都沒有就用文章連結。
// - 文章識別碼：guid（Atom 是 id），沒有就用種子網址，再沒有就用標題；都沒有就略過。
//   同一份 feed 裡重複的識別碼只保留第一個。
// - 回傳的文章順序和 qBittorrent 一樣是「文件順序反過來」（原版用 prepend）。
//
// 和原版不同的地方：Qt 的 readElementText() 遇到子元素會報錯並中止整份 feed 的解析，
// 這裡一律把子元素的文字也收進來（只影響格式本來就有問題的 feed）。不認得的具名實體保留原文。

use quick_xml::encoding::DecodingReader;
use quick_xml::events::Event;
use quick_xml::Reader;

use qbt_core::entities;

/// 解析出來的一篇文章。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedArticle {
    pub id: String,
    pub title: String,
    pub link: String,
    pub torrent_url: String,
    pub description: String,
    pub author: String,
    /// Unix 毫秒（UTC）。`None` 表示沒有日期（之後由 feed 補上）。
    pub date: Option<i64>,
}

/// 一次解析的結果（對應 qBittorrent 的 `ParsingResult`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsingResult {
    pub title: String,
    pub last_build_date: String,
    pub articles: Vec<ParsedArticle>,
    /// 解析錯誤的說明；有錯誤時 `articles` 仍可能有解析到的部分。
    pub error: Option<String>,
}

/// 解析一份 feed。`last_build_date` 是上次記下的值（沒變就不讀文章），`now` 是沒辦法解析的
/// 日期要用的時間（Unix 毫秒）。
pub fn parse(data: &[u8], last_build_date: &str, now: i64) -> ParsingResult {
    let mut parser = Parser {
        xml: Xml::new(data),
        result: ParsingResult { last_build_date: last_build_date.to_string(), ..Default::default() },
        ids: std::collections::HashSet::new(),
        fallback_date: now,
        base_url: String::new(),
    };
    parser.run();
    parser.result.articles.reverse();
    parser.result
}

// ───────────────────────────── XML 讀取 ─────────────────────────────

/// 簡化過的 XML 記號：開始標籤（含屬性）、結束標籤、文字。名稱是去掉命名空間前綴的本地名稱
/// （同 Qt 的 `QXmlStreamReader::name()`）；屬性的鍵保留完整名稱（`xml:base`）。
#[derive(Debug)]
enum Tok {
    Start { name: String, attrs: Vec<(String, String)> },
    End,
    Text(String),
    Eof,
}

struct Xml<'a> {
    /// quick-xml 0.43 只讀 UTF-8；`DecodingReader` 依 BOM（UTF-16）或 XML 宣告的 encoding 轉成 UTF-8。
    reader: Reader<DecodingReader<&'a [u8]>>,
    buf: Vec<u8>,
    /// 已經讀過第一個事件了嗎。只有第一個事件是 XML 宣告時才換編碼：文件中間再出現一個宣告
    /// （格式錯誤的 feed）時換編碼，後面的文字會用錯的編碼解成亂碼；`DecodingReader::set_encoding`
    /// 的文件也說，已經開始解碼宣告之後的內容才換編碼會 panic。
    started: bool,
    /// 空元素（`<a/>`）在開始標籤之後補一個結束標籤。
    pending_end: bool,
    error: Option<String>,
}

impl<'a> Xml<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut reader = Reader::from_reader(DecodingReader::new(data));
        // 結束標籤名稱不對應時不要報錯（很多 feed 都有這種問題，Qt 也是盡量往下讀）。
        reader.config_mut().check_end_names = false;
        Xml { reader, buf: Vec::new(), started: false, pending_end: false, error: None }
    }

    fn next(&mut self) -> Tok {
        if self.pending_end {
            self.pending_end = false;
            return Tok::End;
        }
        if self.error.is_some() {
            return Tok::Eof;
        }
        loop {
            self.buf.clear();
            let event = match self.reader.read_event_into(&mut self.buf) {
                Ok(event) => event,
                Err(error) => {
                    self.error = Some(format!("{error}（位置：第 {} 個位元組）", self.reader.error_position()));
                    return Tok::Eof;
                }
            };
            let first = !std::mem::replace(&mut self.started, true);
            let (start, empty) = match event {
                Event::Start(e) => (Some(e), false),
                Event::Empty(e) => (Some(e), true),
                other => {
                    return match other {
                        Event::End(_) => Tok::End,
                        Event::Text(t) => Tok::Text(t.xml10_content().into_owned()),
                        Event::CData(t) => Tok::Text(t.xml10_content().into_owned()),
                        Event::Decl(d) => {
                            // 不認得的編碼名稱維持 UTF-8（同 0.41 時的行為）。
                            if first {
                                if let Some(encoding) = d.encoder() {
                                    self.reader.get_mut().set_encoding(encoding);
                                }
                            }
                            continue;
                        }
                        Event::GeneralRef(r) => Tok::Text(resolve_reference(&r)),
                        Event::Eof => Tok::Eof,
                        // 宣告、註解、處理指令、DOCTYPE 都略過。
                        _ => continue,
                    };
                }
            };
            return match start {
                Some(e) => {
                    let name = e.local_name().as_ref().to_string();
                    let attrs = e
                        .attributes()
                        .flatten()
                        .map(|a| {
                            let key = a.key.as_ref().to_string();
                            let value = a
                                .normalized_value_with(quick_xml::XmlVersion::Implicit1_0, 8, entities::resolve)
                                .map(std::borrow::Cow::into_owned)
                                .unwrap_or_else(|_| a.value.to_string());
                            (key, value)
                        })
                        .collect();
                    self.pending_end = empty;
                    Tok::Start { name, attrs }
                }
                None => Tok::Eof,
            };
        }
    }

    /// 讀到下一個開始標籤；先遇到結束標籤（目前元素結束）或檔尾就回傳 `None`。
    fn next_start_element(&mut self) -> Option<(String, Vec<(String, String)>)> {
        loop {
            match self.next() {
                Tok::Start { name, attrs } => return Some((name, attrs)),
                Tok::End | Tok::Eof => return None,
                Tok::Text(_) => {}
            }
        }
    }

    /// 跳過目前元素剩下的內容（已經讀過它的開始標籤）。
    fn skip_current_element(&mut self) {
        let mut depth = 1usize;
        while depth > 0 {
            match self.next() {
                Tok::Start { .. } => depth += 1,
                Tok::End => depth -= 1,
                Tok::Eof => return,
                Tok::Text(_) => {}
            }
        }
    }

    /// 讀目前元素的文字（含子元素裡的文字），讀到它的結束標籤為止。
    fn element_text(&mut self) -> String {
        let mut text = String::new();
        let mut depth = 1usize;
        while depth > 0 {
            match self.next() {
                Tok::Start { .. } => depth += 1,
                Tok::End => depth -= 1,
                Tok::Eof => break,
                Tok::Text(t) => text.push_str(&t),
            }
        }
        text
    }
}

/// 字元參照（`&#160;`）、XML 預先定義的五個實體，以及 XHTML 的具名實體；都不是就保留原文。
fn resolve_reference(r: &quick_xml::events::BytesRef<'_>) -> String {
    if let Ok(Some(c)) = r.resolve_char_ref() {
        return c.to_string();
    }
    let name = r.xml10_content().into_owned();
    match name.as_str() {
        "lt" => "<".into(),
        "gt" => ">".into(),
        "amp" => "&".into(),
        "apos" => "'".into(),
        "quot" => "\"".into(),
        other => entities::resolve(other).map(str::to_string).unwrap_or_else(|| format!("&{other};")),
    }
}

fn attr<'v>(attrs: &'v [(String, String)], key: &str) -> Option<&'v str> {
    attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn starts_with_magnet(s: &str) -> bool {
    s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("magnet:"))
}

// ───────────────────────────── 解析 ─────────────────────────────

struct Parser<'a> {
    xml: Xml<'a>,
    result: ParsingResult,
    ids: std::collections::HashSet<String>,
    fallback_date: i64,
    base_url: String,
}

impl Parser<'_> {
    fn run(&mut self) {
        let mut found_channel = false;
        while let Some((name, attrs)) = self.xml.next_start_element() {
            if name == "rss" {
                while let Some((name, _)) = self.xml.next_start_element() {
                    if name == "channel" {
                        self.parse_rss_channel();
                        found_channel = true;
                        break;
                    }
                    self.xml.skip_current_element();
                }
                break;
            }
            if name == "feed" {
                self.base_url = attr(&attrs, "xml:base").unwrap_or_default().to_string();
                self.parse_atom_channel();
                found_channel = true;
                break;
            }
            self.xml.skip_current_element();
        }

        if let Some(error) = self.xml.error.take() {
            self.result.error = Some(error);
        } else if !found_channel {
            self.result.error = Some("找不到 RSS 的 channel 或 Atom 的 feed 元素".into());
        }
    }

    fn parse_rss_channel(&mut self) {
        // 同原版：一直讀到檔尾，不是讀到 </channel> 為止。
        loop {
            match self.xml.next() {
                Tok::Eof => return,
                Tok::Start { name, .. } => match name.as_str() {
                    "title" => self.result.title = self.xml.element_text(),
                    "lastBuildDate" => {
                        let date = self.xml.element_text();
                        if !date.is_empty() {
                            if self.result.last_build_date == date {
                                return; // 沒有更新
                            }
                            self.result.last_build_date = date;
                        }
                    }
                    "item" => self.parse_rss_article(),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn parse_rss_article(&mut self) {
        let mut article = ParsedArticle::default();
        let mut alt_torrent_url = String::new();
        let mut depth = 1usize;
        loop {
            match self.xml.next() {
                Tok::Eof => break,
                Tok::End => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Text(_) => {}
                Tok::Start { name, attrs } => match name.as_str() {
                    "title" => article.title = self.xml.element_text().trim().to_string(),
                    "enclosure" => {
                        // 空元素：它的結束標籤接著就會讀到。
                        depth += 1;
                        match attr(&attrs, "type") {
                            Some("application/x-bittorrent") => {
                                article.torrent_url = attr(&attrs, "url").unwrap_or_default().to_string();
                            }
                            None | Some("") => alt_torrent_url = attr(&attrs, "url").unwrap_or_default().to_string(),
                            _ => {}
                        }
                    }
                    "link" => {
                        let text = self.xml.element_text().trim().to_string();
                        if starts_with_magnet(&text) {
                            article.torrent_url = text;
                        } else {
                            article.link = text;
                        }
                    }
                    "description" => article.description = self.xml.element_text(),
                    "pubDate" => {
                        article.date = parse_date(self.xml.element_text().trim(), Some(self.fallback_date));
                    }
                    "author" => article.author = self.xml.element_text().trim().to_string(),
                    "guid" => article.id = self.xml.element_text().trim().to_string(),
                    _ => {
                        self.xml.element_text();
                    }
                },
            }
        }
        if article.torrent_url.is_empty() {
            article.torrent_url = alt_torrent_url;
        }
        self.add_article(article);
    }

    fn parse_atom_channel(&mut self) {
        loop {
            match self.xml.next() {
                Tok::Eof => return,
                Tok::Start { name, .. } => match name.as_str() {
                    "title" => self.result.title = self.xml.element_text(),
                    "updated" => {
                        let date = self.xml.element_text();
                        if !date.is_empty() {
                            if self.result.last_build_date == date {
                                return;
                            }
                            self.result.last_build_date = date;
                        }
                    }
                    "entry" => self.parse_atom_article(),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn parse_atom_article(&mut self) {
        let mut article = ParsedArticle::default();
        let mut double_content = false;
        let mut depth = 1usize;
        loop {
            match self.xml.next() {
                Tok::Eof => break,
                Tok::End => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Tok::Text(_) => {}
                Tok::Start { name, attrs } => match name.as_str() {
                    "title" => article.title = self.xml.element_text().trim().to_string(),
                    "link" => {
                        let link = if attrs.is_empty() {
                            self.xml.element_text().trim().to_string()
                        } else {
                            depth += 1; // 結束標籤還沒讀
                            attr(&attrs, "href").unwrap_or_default().to_string()
                        };
                        if starts_with_magnet(&link) {
                            article.torrent_url = link;
                        } else {
                            // 同原版：有 xml:base 時直接接在前面。
                            article.link = format!("{}{link}", self.base_url);
                        }
                    }
                    "summary" | "content" => {
                        if double_content {
                            self.xml.skip_current_element();
                            continue;
                        }
                        let text = self.xml.element_text().trim().to_string();
                        if !text.is_empty() {
                            article.description = text;
                            double_content = true;
                        }
                    }
                    "updated" => {
                        article.date =
                            Some(parse_iso_date(self.xml.element_text().trim()).unwrap_or(self.fallback_date));
                    }
                    "author" => {
                        while let Some((name, _)) = self.xml.next_start_element() {
                            if name == "name" {
                                article.author = self.xml.element_text().trim().to_string();
                            } else {
                                self.xml.skip_current_element();
                            }
                        }
                    }
                    "id" => article.id = self.xml.element_text().trim().to_string(),
                    _ => {
                        self.xml.element_text();
                    }
                },
            }
        }
        self.add_article(article);
    }

    fn add_article(&mut self, mut article: ParsedArticle) {
        if article.torrent_url.is_empty() {
            article.torrent_url = article.link.clone();
        }
        if article.id.is_empty() {
            article.id = if !article.torrent_url.is_empty() {
                article.torrent_url.clone()
            } else if !article.title.is_empty() {
                article.title.clone()
            } else {
                return; // 沒辦法識別這篇文章
            };
        }
        if !self.ids.insert(article.id.clone()) {
            return; // feed 裡有重複的識別碼
        }
        self.result.articles.push(article);
    }
}

// ───────────────────────────── 日期 ─────────────────────────────

/// RFC 822／2822 日期（RSS 的 pubDate），也接受舊式的「Weekday, DD-Mon-YY」與
/// 「Wdy Mon DD HH:MM:SS YYYY」。照 qBittorrent 的 `parseDate`：格式不對時回傳 `fallback`；
/// 時區欄位本身有問題時回傳 `None`（原版回傳無效的日期，之後由 feed 補上時間）。
pub fn parse_date(input: &str, fallback: Option<i64>) -> Option<i64> {
    use chrono::{NaiveDate, NaiveTime};
    use regex::Regex;
    use std::sync::LazyLock;

    static RFC: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:([A-Z][a-z]+),\s*)?(\d{1,2})(\s+|-)([^-\s]+)(\s+|-)(\d{2,4})\s+(\d\d):(\d\d)(?::(\d\d))?\s+(\S+)$",
        )
        .expect("固定的正規表示式")
    });
    static ASCTIME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^([A-Z][a-z]+)\s+(\S+)\s+(\d\d)\s+(\d\d):(\d\d):(\d\d)\s+(\d\d\d\d)$").expect("固定的正規表示式")
    });
    static OFFSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([+-])(\d\d)(\d\d)$").expect("固定的正規表示式"));
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

    let s = input.trim();
    if s.is_empty() {
        return fallback;
    }

    // (年, 月, 日, 時, 分, 秒, 時區)
    let (year_str, month_str, day_str, hour_str, min_str, sec_str, zone): (
        &str,
        &str,
        &str,
        &str,
        &str,
        &str,
        Option<&str>,
    ) = if let Some(c) = RFC.captures(s) {
        // 用 '-' 分隔時，兩個分隔符號都要是 '-'。
        if (&c[3] == "-") != (&c[5] == "-") {
            return fallback;
        }
        let get = |i| c.get(i).map_or("", |m| m.as_str());
        (get(6), get(4), get(2), get(7), get(8), get(9), Some(get(10)))
    } else if let Some(c) = ASCTIME.captures(s) {
        let get = |i| c.get(i).map_or("", |m| m.as_str());
        (get(7), get(2), get(3), get(4), get(5), get(6), None)
    } else {
        return fallback;
    };
    // 上面的 get 借用了 captures；把需要的值先轉成數字。
    let (Ok(day), Ok(mut year), Ok(hour), Ok(minute)) =
        (day_str.parse::<u32>(), year_str.parse::<i32>(), hour_str.parse::<u32>(), min_str.parse::<u32>())
    else {
        return fallback;
    };
    let mut second = if sec_str.is_empty() {
        0
    } else {
        match sec_str.parse::<u32>() {
            Ok(v) => v,
            Err(_) => return fallback,
        }
    };
    let leap_second = second == 60;
    if leap_second {
        second = 59;
    }
    let Some(month) = MONTHS.iter().position(|m| *m == month_str) else {
        return fallback;
    };
    if year_str.len() < 4 {
        year += if year_str.len() == 2 && year < 50 { 2000 } else { 1900 };
    }

    let mut offset: i64 = 0;
    if let Some(zone) = zone {
        if let Some(c) = OFFSET.captures(zone) {
            let hours: i64 = c[2].parse().unwrap_or(0);
            let minutes: i64 = c[3].parse().unwrap_or(0);
            if minutes > 59 {
                return None;
            }
            offset = hours * 3600 + minutes * 60;
            if &c[1] == "-" {
                offset = -offset;
            }
        } else {
            let bytes = zone.as_bytes();
            let military = bytes.len() == 1 && bytes[0].is_ascii_alphabetic() && !bytes[0].eq_ignore_ascii_case(&b'J');
            if !military && zone != "UT" && zone != "GMT" {
                offset = match zone {
                    "EDT" => -4 * 3600,
                    "EST" | "CDT" => -5 * 3600,
                    "CST" | "MDT" => -6 * 3600,
                    "MST" | "PDT" => -7 * 3600,
                    "PST" => -8 * 3600,
                    _ => 0,
                };
                if offset == 0 && !bytes.iter().all(u8::is_ascii_alphabetic) {
                    return None;
                }
                // 其他英文字母的時區名稱：RFC 2822 視為 -0000。
            }
        }
    }

    let Some(date) = NaiveDate::from_ymd_opt(year, month as u32 + 1, day) else {
        return fallback;
    };
    let Some(time) = NaiveTime::from_hms_opt(hour, minute, second) else {
        return fallback;
    };
    if leap_second && (i64::from(hour) * 3600 + i64::from(minute) * 60 + 60 - offset + 86400 * 5) % 86400 != 0 {
        return fallback; // 閏秒只會出現在 UTC 23:59:59 之後
    }
    let utc = date.and_time(time).and_utc().timestamp_millis();
    Some(utc - offset * 1000)
}

/// ISO 8601 日期（Atom 的 updated，對應 Qt 的 `Qt::ISODate`）。沒有時區時當成本地時間。
pub fn parse_iso_date(input: &str) -> Option<i64> {
    use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone};

    let s = input.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis());
    }
    let naive = ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S%.f"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok().and_then(|d| d.and_hms_opt(0, 0, 0)))?;
    Local.from_local_datetime(&naive).earliest().map(|dt| dt.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_000;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
        chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap().and_utc().timestamp_millis()
    }

    #[test]
    fn rfc_dates_like_kdelibs() {
        assert_eq!(parse_date("Tue, 10 Jun 2003 04:00:00 GMT", None), Some(utc(2003, 6, 10, 4, 0, 0)));
        assert_eq!(parse_date("Sat, 07 Sep 2002 00:00:01 +0800", None), Some(utc(2002, 9, 6, 16, 0, 1)));
        assert_eq!(parse_date("7 Sep 2002 10:30 -0130", None), Some(utc(2002, 9, 7, 12, 0, 0)), "沒有星期、沒有秒");
        assert_eq!(
            parse_date("Sunday, 06-Nov-94 08:49:37 GMT", None),
            Some(utc(1994, 11, 6, 8, 49, 37)),
            "舊式兩位數年份"
        );
        assert_eq!(
            parse_date("Thu, 01 Jan 30 00:00:00 EST", None),
            Some(utc(2030, 1, 1, 5, 0, 0)),
            "兩位數年份 < 50 是 20xx"
        );
        assert_eq!(parse_date("Sun Nov 06 08:49:37 1994", None), Some(utc(1994, 11, 6, 8, 49, 37)), "asctime 格式");
        assert_eq!(parse_date("Sun Nov  6 08:49:37 1994", Some(NOW)), Some(NOW), "同原版：asctime 的日期要兩位數");
        assert_eq!(parse_date("Wed, 31 Dec 2008 23:59:60 +0000", None), Some(utc(2008, 12, 31, 23, 59, 59)), "閏秒");
        assert_eq!(parse_date("Wed, 31 Dec 2008 12:59:60 +0000", Some(NOW)), Some(NOW), "不在午夜的閏秒");
        assert_eq!(
            parse_date("Mon, 01 Jan 2024 00:00:00 XYZ", None),
            Some(utc(2024, 1, 1, 0, 0, 0)),
            "不認得的時區視為 0"
        );
    }

    #[test]
    fn bad_dates_fall_back() {
        assert_eq!(parse_date("", Some(NOW)), Some(NOW));
        assert_eq!(parse_date("昨天", Some(NOW)), Some(NOW));
        assert_eq!(parse_date("Mon, 01-Jan 2024 00:00:00 GMT", Some(NOW)), Some(NOW), "分隔符號不一致");
        assert_eq!(parse_date("Mon, 31 Feb 2024 00:00:00 GMT", Some(NOW)), Some(NOW), "沒有這一天");
        assert_eq!(parse_date("Mon, 01 Foo 2024 00:00:00 GMT", Some(NOW)), Some(NOW), "不認得的月份");
        assert_eq!(parse_date("Mon, 01 Jan 2024 00:00:00 +0175", Some(NOW)), None, "時區分鐘超過 59");
        assert_eq!(parse_date("Mon, 01 Jan 2024 00:00:00 G1T", Some(NOW)), None, "時區名稱有數字");
    }

    #[test]
    fn iso_dates() {
        assert_eq!(parse_iso_date("2003-12-13T18:30:02Z"), Some(utc(2003, 12, 13, 18, 30, 2)));
        assert_eq!(parse_iso_date("2003-12-13T18:30:02.25+01:00"), Some(utc(2003, 12, 13, 17, 30, 2) + 250));
        assert!(parse_iso_date("2003-12-13T18:30:02").is_some(), "沒有時區：本地時間");
        assert_eq!(parse_iso_date("not a date"), None);
    }

    const RSS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <channel>
    <title>範例 &amp; 測試</title>
    <lastBuildDate>Mon, 01 Jan 2024 00:00:00 GMT</lastBuildDate>
    <item>
      <title> 第一集 S01E01 1080p&nbsp;</title>
      <link>https://example.com/1</link>
      <enclosure url="https://example.com/1.torrent" type="application/x-bittorrent" length="1"/>
      <description><![CDATA[<p>內容 <b>粗體</b></p>]]></description>
      <pubDate>Mon, 01 Jan 2024 10:00:00 +0800</pubDate>
      <author>someone</author>
      <guid isPermaLink="false">id-1</guid>
      <dc:creator>其他欄位</dc:creator>
    </item>
    <item>
      <title>磁力連結</title>
      <link>magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567</link>
    </item>
    <item>
      <title>沒標類型的附件</title>
      <enclosure url="https://example.com/3.torrent"/>
      <enclosure url="https://example.com/3.jpg" type="image/jpeg"/>
      <pubDate>亂寫的日期</pubDate>
    </item>
    <item><title>重複</title><guid>id-1</guid></item>
    <item><description>沒有標題也沒有連結</description></item>
  </channel>
</rss>"#;

    #[test]
    fn rss_items() {
        let r = parse(RSS.as_bytes(), "", NOW);
        assert_eq!(r.error, None);
        assert_eq!(r.title, "範例 & 測試");
        assert_eq!(r.last_build_date, "Mon, 01 Jan 2024 00:00:00 GMT");
        // 文件順序反過來；重複的 id-1 與無法識別的文章略過。
        let titles: Vec<_> = r.articles.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, ["沒標類型的附件", "磁力連結", "第一集 S01E01 1080p"]);

        let first = &r.articles[2];
        assert_eq!(first.id, "id-1");
        assert_eq!(first.link, "https://example.com/1");
        assert_eq!(first.torrent_url, "https://example.com/1.torrent");
        assert_eq!(first.description, "<p>內容 <b>粗體</b></p>");
        assert_eq!(first.author, "someone");
        assert_eq!(first.date, Some(utc(2024, 1, 1, 2, 0, 0)));

        let magnet = &r.articles[1];
        assert!(magnet.torrent_url.starts_with("magnet:?xt="));
        assert_eq!(magnet.id, magnet.torrent_url, "沒有 guid 時用種子網址");
        assert_eq!(magnet.date, None, "沒有 pubDate");

        let third = &r.articles[0];
        assert_eq!(third.torrent_url, "https://example.com/3.torrent");
        assert_eq!(third.date, Some(NOW), "看不懂的日期用目前時間");
    }

    #[test]
    fn unchanged_feed_is_not_reparsed() {
        let r = parse(RSS.as_bytes(), "Mon, 01 Jan 2024 00:00:00 GMT", NOW);
        assert_eq!(r.error, None);
        assert!(r.articles.is_empty());
        assert_eq!(r.title, "範例 & 測試");
    }

    #[test]
    fn atom_entries() {
        let atom = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xml:base="https://example.org">
  <title>Atom 範例</title>
  <updated>2024-01-02T00:00:00Z</updated>
  <entry>
    <title>文章</title>
    <link rel="alternate" href="/posts/1"/>
    <id>urn:uuid:1</id>
    <updated>2024-01-02T03:04:05Z</updated>
    <summary>摘要</summary>
    <content>全文</content>
    <author><name>作者</name><email>a@example.org</email></author>
  </entry>
  <entry>
    <title>磁力</title>
    <link href="magnet:?xt=urn:btih:abc"/>
  </entry>
</feed>"#;
        let r = parse(atom.as_bytes(), "", NOW);
        assert_eq!(r.error, None);
        assert_eq!(r.title, "Atom 範例");
        assert_eq!(r.articles.len(), 2);
        let post = &r.articles[1];
        assert_eq!(post.link, "https://example.org/posts/1");
        assert_eq!(post.torrent_url, post.link, "沒有種子網址時用文章連結");
        assert_eq!(post.description, "摘要", "summary 和 content 只取第一個");
        assert_eq!(post.author, "作者");
        assert_eq!(post.date, Some(utc(2024, 1, 2, 3, 4, 5)));
        assert_eq!(r.articles[0].torrent_url, "magnet:?xt=urn:btih:abc");
    }

    #[test]
    fn broken_and_foreign_documents() {
        assert!(parse(b"<html><body>not a feed</body></html>", "", NOW).error.is_some());
        let r = parse(b"<rss><channel><title>t</title><item><title>a</title></item>", "", NOW);
        assert_eq!(r.articles.len(), 1, "沒有結束標籤也盡量讀");
        assert!(parse(b"\xff\xfe garbage <<<", "", NOW).error.is_some());
    }

    #[test]
    fn big5_feed_is_decoded() {
        let mut doc = b"<?xml version=\"1.0\" encoding=\"Big5\"?><rss><channel><title>".to_vec();
        doc.extend_from_slice(&[0xA4, 0xA4, 0xA4, 0xE5]); // 「中文」的 Big5 編碼
        doc.extend_from_slice(b"</title></channel></rss>");
        assert_eq!(parse(&doc, "", NOW).title, "中文");
    }

    #[test]
    fn utf16_feed_with_bom_is_decoded() {
        let text = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><rss><channel><title>中文</title></channel></rss>";
        let mut doc = vec![0xFF, 0xFE];
        doc.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(parse(&doc, "", NOW).title, "中文");
    }

    #[test]
    fn second_declaration_does_not_switch_encoding() {
        // 文件中間的宣告（格式錯誤）不能換編碼：換了的話後面的文字會變成亂碼（見 `Xml::started`）。
        let doc = "<?xml version=\"1.0\" encoding=\"UTF-8\"?><rss><channel><title>中文</title>\
                   <?xml version=\"1.0\" encoding=\"Big5\"?><item><title>甲</title><guid>1</guid></item>\
                   </channel></rss>";
        let result = parse(doc.as_bytes(), "", NOW);
        assert_eq!(result.title, "中文");
        assert_eq!(result.articles.len(), 1);
        assert_eq!(result.articles[0].title, "甲");
        // 只有宣告而且不認得的編碼：維持 UTF-8。
        let doc = "<?xml version=\"1.0\" encoding=\"x-unknown\"?><rss><channel><title>中文</title></channel></rss>";
        assert_eq!(parse(doc.as_bytes(), "", NOW).title, "中文");
    }
}
