// qbt-rs — 用 JSON 設定檔描述一個可以搜尋的網站
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 取代 qBittorrent 的 Python 外掛（nova3）。設定檔只有資料：要開哪個網址、結果在回應的哪裡，不能執行程式，
// 所以匯入別人寫的設定檔不會讓它在這台電腦上執行任何東西。格式說明見 docs/search-sources.md。

use std::collections::BTreeMap;

use serde_json::Value;

use super::SearchResult;

/// 支援的格式版本。
const FORMAT: u64 = 1;
/// 一次搜尋最多讀幾頁。
const MAX_PAGES: u64 = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub url: String,
    /// 我們的分類代碼 → 網站自己的寫法。
    pub categories: BTreeMap<String, String>,
    search_url: Template,
    pub first_page: u64,
    pub pages: u64,
    kind: Kind,
    /// 每一筆結果在哪裡：JSON 的路徑，或 HTML 的 CSS 選擇器。
    rows: String,
    fields: Fields,
    /// 列表頁沒有 torrent 連結的網站：結果的 `link` 是說明頁，下載時到那一頁找這個連結（HTML）。
    download: Option<Template>,
    /// 原本的內容，存檔用。
    raw: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Json,
    Html,
}

#[derive(Clone, Debug, PartialEq)]
struct Fields {
    name: Template,
    link: Template,
    description: Option<Template>,
    size: Option<Template>,
    seeders: Option<Template>,
    leechers: Option<Template>,
    date: Option<Template>,
    /// chrono 的日期格式；沒有寫就自動判斷常見的幾種。
    date_format: Option<String>,
}

/// 夾著 `{…}` 的文字；`{…}` 裡是變數名稱、JSON 路徑或 CSS 選擇器。
#[derive(Clone, Debug, PartialEq)]
struct Template(Vec<Part>);

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    Expression(String),
}

impl Template {
    fn parse(text: &str) -> Result<Template, String> {
        let mut parts = Vec::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let end = rest[start..].find('}').ok_or_else(|| format!("「{text}」少了右大括號"))? + start;
            if start > 0 {
                parts.push(Part::Text(rest[..start].to_string()));
            }
            parts.push(Part::Expression(rest[start + 1..end].trim().to_string()));
            rest = &rest[end + 1..];
        }
        if !rest.is_empty() {
            parts.push(Part::Text(rest.to_string()));
        }
        Ok(Template(parts))
    }

    fn expressions(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|p| match p {
            Part::Expression(e) => Some(e.as_str()),
            Part::Text(_) => None,
        })
    }

    /// 代換每個 `{…}`；有一個找不到就整個算沒有。
    fn fill(&self, lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
        let mut out = String::new();
        for part in &self.0 {
            match part {
                Part::Text(text) => out.push_str(text),
                Part::Expression(e) => out.push_str(&lookup(e)?),
            }
        }
        Some(out.trim().to_string()).filter(|s| !s.is_empty())
    }
}

impl Definition {
    /// 讀一份設定檔。錯誤說明寫出是哪一欄，讓寫設定檔的人知道要改哪裡。
    pub fn parse(text: &str) -> Result<Definition, String> {
        let raw: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("這個檔案不是正確的 JSON（第 {} 行）", e.line()))?;
        Self::from_json(raw)
    }

    pub fn from_json(raw: Value) -> Result<Definition, String> {
        if raw["format"].as_u64() != Some(FORMAT) {
            return Err(format!("這不是 qbt-rs 的搜尋來源設定檔，或是較新的版本（「format」要是 {FORMAT}）"));
        }
        let text = |value: &Value, name: &str| -> Result<String, String> {
            value.as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or(format!("缺少「{name}」"))
        };
        let id = text(&raw["id"], "id")?;
        if id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("「id」只能用英文字母、數字、- 與 _，最多 64 個字".into());
        }
        let url = text(&raw["url"], "url")?;
        if !super::is_web_url(&url) {
            return Err("「url」要是 http:// 或 https:// 開頭的網址".into());
        }

        let mut categories = BTreeMap::new();
        if let Some(map) = raw["categories"].as_object() {
            for (key, value) in map {
                if !super::CATEGORIES.contains(&key.as_str()) {
                    return Err(format!("不認得分類「{key}」，可以用的是 {}", super::CATEGORIES.join("、")));
                }
                let value = value.as_str().ok_or(format!("分類「{key}」的值要是文字"))?;
                categories.insert(key.clone(), value.to_string());
            }
        }

        let search = &raw["search"];
        let search_url = Template::parse(&text(&search["url"], "search.url")?)?;
        if let Some(unknown) = search_url.expressions().find(|e| !["query", "category", "page"].contains(e)) {
            return Err(format!("「search.url」不認得 {{{unknown}}}，只能用 {{query}}、{{category}}、{{page}}"));
        }
        if !search_url.expressions().any(|e| e == "query") {
            return Err("「search.url」裡要有 {query}".into());
        }
        // 主機不能由關鍵字決定。
        match search_url.0.first() {
            Some(Part::Text(start)) if super::is_web_url(start) => {}
            _ => return Err("「search.url」要是 http:// 或 https:// 開頭的網址".into()),
        }

        let results = &raw["results"];
        let kind = match results["type"].as_str() {
            Some("json") => Kind::Json,
            Some("html") => Kind::Html,
            _ => return Err("「results.type」要是 json 或 html".into()),
        };
        let rows = match kind {
            Kind::Json => results["rows"].as_str().unwrap_or_default().to_string(),
            Kind::Html => text(&results["rows"], "results.rows")?,
        };
        if kind == Kind::Html {
            check_selector(&rows).map_err(|e| format!("「results.rows」{e}"))?;
        }
        let field = |name: &str| -> Result<Option<Template>, String> {
            let Some(value) = results.get(name) else { return Ok(None) };
            let template = Template::parse(&text(value, &format!("results.{name}"))?)?;
            if kind == Kind::Html {
                for expression in template.expressions() {
                    check_selector(split_attribute(expression).0).map_err(|e| format!("「results.{name}」{e}"))?;
                }
            }
            Ok(Some(template))
        };
        let required = |name: &str| field(name)?.ok_or(format!("缺少「results.{name}」"));
        let fields = Fields {
            name: required("name")?,
            link: required("link")?,
            description: field("description")?,
            size: field("size")?,
            seeders: field("seeders")?,
            leechers: field("leechers")?,
            date: field("date")?,
            date_format: results["date_format"].as_str().map(str::to_string),
        };
        let download = match raw.get("download") {
            None => None,
            Some(value) => {
                let template = Template::parse(&text(value, "download")?)?;
                for expression in template.expressions() {
                    check_selector(split_attribute(expression).0).map_err(|e| format!("「download」{e}"))?;
                }
                Some(template)
            }
        };
        Ok(Definition {
            name: text(&raw["name"], "name")?,
            first_page: search["first_page"].as_u64().unwrap_or(1),
            pages: search["pages"].as_u64().unwrap_or(1).clamp(1, MAX_PAGES),
            id,
            url,
            categories,
            search_url,
            kind,
            rows,
            fields,
            download,
            raw,
        })
    }

    pub fn to_json(&self) -> &Value {
        &self.raw
    }

    /// 第 `page` 頁的網址；網站不支援這個分類時回傳 `None`。
    pub fn page_url(&self, query: &str, category: &str, page: u64) -> Option<String> {
        let category = match self.categories.get(category) {
            Some(value) => value.as_str(),
            None if category == "all" => "",
            None => return None,
        };
        self.search_url.fill(|name| {
            Some(match name {
                "query" => crate::net::percent_encode(query),
                "category" => crate::net::percent_encode(category),
                _ => page.to_string(),
            })
        })
    }

    /// 從回應裡取出結果。看不懂的那幾筆跳過。
    pub fn parse_results(&self, body: &[u8]) -> Result<Vec<SearchResult>, String> {
        let text = String::from_utf8_lossy(body);
        match self.kind {
            Kind::Json => {
                let value: Value =
                    serde_json::from_str(&text).map_err(|_| "網站的回應不是 JSON，可能改版了或暫時無法使用")?;
                let rows = if self.rows.is_empty() { Some(&value) } else { value.pointer(&pointer(&self.rows)) };
                let rows = rows.and_then(Value::as_array).ok_or("網站的回應裡找不到結果清單，可能改版了")?;
                Ok(rows.iter().filter_map(|row| self.result(|path| json_text(row, path))).collect())
            }
            Kind::Html => {
                let page = scraper::Html::parse_document(&text);
                let rows = scraper::Selector::parse(&self.rows).map_err(|_| "設定檔的選擇器有誤")?;
                Ok(page.select(&rows).filter_map(|row| self.result(|e| html_text(row, e))).collect())
            }
        }
    }

    fn result(&self, lookup: impl Fn(&str) -> Option<String>) -> Option<SearchResult> {
        let get = |field: &Option<Template>| field.as_ref().and_then(|t| t.fill(&lookup));
        let absolute = |link: String| super::absolute_link(&self.url, &link);
        let number = |field: &Option<Template>| get(field).and_then(|t| parse_count(&t)).unwrap_or(-1);
        Some(SearchResult {
            file_url: self.fields.link.fill(&lookup).and_then(absolute)?,
            name: self.fields.name.fill(&lookup)?,
            size: get(&self.fields.size).and_then(|t| parse_size(&t)).unwrap_or(-1),
            seeders: number(&self.fields.seeders),
            leechers: number(&self.fields.leechers),
            engine: self.name.clone(),
            source: self.id.clone(),
            site_url: self.url.clone(),
            desc_link: get(&self.fields.description)
                .and_then(absolute)
                .filter(|l| super::is_web_url(l))
                .unwrap_or_default(),
            pub_date: get(&self.fields.date).and_then(|t| parse_date(&t, self.fields.date_format.as_deref())),
        })
    }

    /// 下載前要先到說明頁找連結嗎。
    pub fn needs_page(&self) -> bool {
        self.download.is_some()
    }

    /// 說明頁裡的 torrent 或磁力連結。
    pub fn download_link(&self, page_url: &str, body: &[u8]) -> Option<String> {
        let page = scraper::Html::parse_document(&String::from_utf8_lossy(body));
        let link = self.download.as_ref()?.fill(|e| html_text(page.root_element(), e))?;
        super::absolute_link(page_url, &link)
    }
}

/// `response/docs` → JSON Pointer（RFC 6901）。
fn pointer(path: &str) -> String {
    format!("/{}", path.trim_start_matches('/'))
}

fn json_text(row: &Value, path: &str) -> Option<String> {
    let value = row.pointer(&pointer(path))?;
    // 有些網站同一欄有時是文字、有時是清單：用第一個。
    let value = value.as_array().map_or(Some(value), |list| list.first())?;
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// `選擇器@屬性` → (選擇器, 屬性)。沒有 `@` 時取文字。
fn split_attribute(expression: &str) -> (&str, Option<&str>) {
    match expression.rsplit_once('@') {
        Some((selector, name))
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
        {
            (selector.trim(), Some(name))
        }
        _ => (expression, None),
    }
}

/// 空的選擇器表示那一列自己。
fn check_selector(selector: &str) -> Result<(), String> {
    if selector.is_empty() || scraper::Selector::parse(selector).is_ok() {
        Ok(())
    } else {
        Err(format!("的選擇器「{selector}」不是正確的 CSS 選擇器"))
    }
}

fn html_text(row: scraper::ElementRef<'_>, expression: &str) -> Option<String> {
    let (selector, attribute) = split_attribute(expression);
    let element =
        if selector.is_empty() { row } else { row.select(&scraper::Selector::parse(selector).ok()?).next()? };
    let text = match attribute {
        Some(name) => element.value().attr(name)?.to_string(),
        None => element.text().collect::<Vec<_>>().join(" "),
    };
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// 「1,234」→ 1234。
pub fn parse_count(text: &str) -> Option<i64> {
    let digits: String = text.chars().filter(|c| !matches!(c, ',' | ' ' | '\u{a0}')).collect();
    digits.parse::<i64>().ok().filter(|n| *n >= 0)
}

/// 「1.4 GiB」「700MB」「1234」→ 位元組。單位一律以 1024 計，同 nova3 的 `anySizeToBytes`。
pub fn parse_size(text: &str) -> Option<i64> {
    let compact: String = text.chars().filter(|c| !matches!(c, ',' | ' ' | '\u{a0}')).collect();
    let split = compact.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(compact.len());
    let number: f64 = compact[..split].parse().ok()?;
    let power = match compact[split..].chars().next().map(|c| c.to_ascii_lowercase()) {
        None | Some('b') => 0,
        Some('k') => 1,
        Some('m') => 2,
        Some('g') => 3,
        Some('t') => 4,
        Some('p') => 5,
        Some(_) => return None,
    };
    let bytes = number * 1024f64.powi(power);
    (bytes.is_finite() && bytes >= 0.0 && bytes < i64::MAX as f64).then_some(bytes as i64)
}

/// 日期 → Unix 秒。
pub fn parse_date(text: &str, format: Option<&str>) -> Option<i64> {
    use chrono::{DateTime, NaiveDate, NaiveDateTime};
    let seconds = |d: NaiveDateTime| d.and_utc().timestamp();
    if let Some(format) = format {
        return NaiveDateTime::parse_from_str(text, format)
            .map(seconds)
            .ok()
            .or_else(|| NaiveDate::parse_from_str(text, format).ok()?.and_hms_opt(0, 0, 0).map(seconds));
    }
    if let Ok(number) = text.parse::<i64>() {
        // 13 位數的是毫秒。
        return Some(if number > 100_000_000_000 { number / 1000 } else { number }).filter(|n| *n > 0);
    }
    if let Ok(date) = DateTime::parse_from_rfc3339(text).or_else(|_| DateTime::parse_from_rfc2822(text)) {
        return Some(date.timestamp());
    }
    ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
        .or_else(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0))
        .map(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTML: &str = r#"{
      "format": 1, "id": "example", "name": "範例", "url": "https://example.org",
      "categories": {"all": "0", "movies": "a&b"},
      "search": {"url": "https://example.org/s?q={query}&c={category}&p={page}", "pages": 3, "first_page": 0},
      "results": {"type": "html", "rows": "table tr.item",
        "name": "{td.name a}", "link": "{td.name a@href}", "description": "{td.name a@href}",
        "size": "{td:nth-child(2)}", "seeders": "{.seeds}", "leechers": "{.peers}",
        "date": "{time@datetime}", "date_format": "%d/%m/%Y"},
      "download": "{a.magnet@href}"
    }"#;

    #[test]
    fn html_site() {
        let site = Definition::parse(HTML).unwrap();
        assert_eq!((site.first_page, site.pages, site.needs_page()), (0, 3, true));
        assert_eq!(
            site.page_url("a b&c", "movies", 2).unwrap(),
            "https://example.org/s?q=a%20b%26c&c=a%26b&p=2",
            "關鍵字與分類都要編碼"
        );
        assert_eq!(site.page_url("a", "tv", 0), None, "網站沒有這個分類");
        let page = r#"<table>
          <tr class="head"><td>標題</td></tr>
          <tr class="item"><td class="name"><a href="/t/1">Big  <b>Buck</b>
             Bunny</a></td><td>1.5 GiB</td><td class="seeds">1,234</td><td class="peers">-</td>
             <td><time datetime="29/12/2026"></time></td></tr>
          <tr class="item"><td class="name">沒有連結</td></tr>
          <tr class="item"><td class="name"><a href="javascript:alert(1)">壞連結</a></td></tr>
        </table>"#;
        let results = site.parse_results(page.as_bytes()).unwrap();
        assert_eq!(results.len(), 1, "沒有連結、不是網址的都不要");
        let r = &results[0];
        assert_eq!((r.name.as_str(), r.file_url.as_str()), ("Big Buck Bunny", "https://example.org/t/1"));
        assert_eq!((r.size, r.seeders, r.leechers), (1536 << 20, 1234, -1));
        assert_eq!(r.pub_date, parse_date("2026-12-29", None));
        assert_eq!((r.engine.as_str(), r.source.as_str()), ("範例", "example"));

        let page = br#"<p><a class="magnet" href="magnet:?xt=urn:btih:abc&amp;dn=x">Get</a></p>"#;
        let link = site.download_link("https://example.org/t/1", page).unwrap();
        assert_eq!(link, "magnet:?xt=urn:btih:abc&dn=x");
        assert_eq!(site.download_link("https://example.org/t/1", b"<p></p>"), None);
    }

    #[test]
    fn built_in_definitions_are_valid() {
        let site = Definition::parse(include_str!("../../assets/search/internet-archive.json")).unwrap();
        let url = site.page_url("night of the living dead", "movies", 1).unwrap();
        assert!(url.contains("title%3A(night%20of") && url.contains("mediatype%3Amovies"), "{url}");
        assert!(reqwest::Url::parse(&url).is_ok());
        let body = br#"{"response": {"numFound": 2, "docs": [
            {"identifier": "abc", "title": ["A title"], "item_size": 1234, "publicdate": "2020-01-02T03:04:05Z"},
            {"identifier": "no-title"}]}}"#;
        let results = site.parse_results(body).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].file_url, "https://archive.org/download/abc/abc_archive.torrent");
        assert_eq!(results[0].desc_link, "https://archive.org/details/abc");
        assert_eq!((results[0].size, results[0].pub_date), (1234, Some(1_577_934_245)));
        assert!(site.parse_results(b"<html>").unwrap_err().contains("不是 JSON"));
        assert!(site.parse_results(b"{}").unwrap_err().contains("找不到結果"));
    }

    #[test]
    fn mistakes_are_explained() {
        let with = |from: &str, to: &str| {
            let text = HTML.replace(from, to);
            assert_ne!(text, HTML, "{from}");
            Definition::parse(&text).unwrap_err()
        };
        assert!(Definition::parse("{").unwrap_err().contains("JSON"));
        assert!(with(r#""format": 1"#, r#""format": 2"#).contains("較新的版本"));
        assert!(with(r#""id": "example""#, r#""id": "../x""#).contains("id"));
        assert!(with("q={query}", "q=x").contains("{query}"));
        assert!(with("c={category}", "c={cat}").contains("{cat}"));
        assert!(with("https://example.org/s?q={query}", "{query}/").contains("search.url"), "主機不能由關鍵字決定");
        assert!(with(r#""movies""#, r#""films""#).contains("films"));
        assert!(with("table tr.item", "tr[").contains("results.rows"));
        assert!(with("{.seeds}", "{td[}").contains("results.seeders"));
        assert!(with("{.seeds}", "{.seeds").contains("右大括號"));
        assert!(with(r#""link": "{td.name a@href}","#, "").contains("results.link"));
    }

    #[test]
    fn sizes_counts_and_dates() {
        for (text, bytes) in
            [("1234", 1234), ("1.5 GiB", 1536 << 20), ("700MB", 700 << 20), ("1,024 KB", 1 << 20), ("0 B", 0)]
        {
            assert_eq!(parse_size(text), Some(bytes), "{text}");
        }
        assert_eq!((parse_size("?"), parse_size("12 apples"), parse_size("")), (None, None, None));
        assert_eq!((parse_count("1,234"), parse_count("-3"), parse_count("N/A")), (Some(1234), None, None));
        assert_eq!(parse_date("1577934245", None), Some(1_577_934_245));
        assert_eq!(parse_date("1577934245000", None), Some(1_577_934_245));
        assert_eq!(parse_date("Thu, 02 Jan 2020 03:04:05 +0000", None), Some(1_577_934_245));
        assert_eq!(parse_date("2020-01-02", None), Some(1_577_923_200));
        assert_eq!(parse_date("昨天", None), None);
    }
}
