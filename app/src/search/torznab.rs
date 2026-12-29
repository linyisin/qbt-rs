// qbt-rs — Torznab：Jackett、Prowlarr 等工具提供的搜尋介面
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 依 https://torznab.github.io/spec-1.3-draft/ 實作：`t=caps` 列出支援的分類，`t=search` 搜尋，結果是 RSS，
// 種子數等資料放在 `<torznab:attr name="…" value="…"/>`。分類對照 qBittorrent 官方外掛 jackett.py 的
// supported_categories（BSD），書籍另外加上規格裡的 7000。

use quick_xml::events::{BytesStart, Event};

use super::definition::{parse_count, parse_date};
use super::SearchResult;

/// 我們的分類代碼 → Newznab 的分類編號。
const CATEGORY_IDS: [(&str, &[u32]); 7] = [
    ("anime", &[5070]),
    ("books", &[7000, 8000]),
    ("games", &[1000, 4050]),
    ("movies", &[2000]),
    ("music", &[3000]),
    ("software", &[4000]),
    ("tv", &[5000]),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Torznab {
    pub url: String,
    pub api_key: String,
    /// 伺服器支援的分類（`t=caps`）。
    pub categories: Vec<String>,
}

/// `t=caps` 的結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub title: String,
    pub categories: Vec<String>,
}

impl Torznab {
    /// API 的網址。Jackett 的「Copy Torznab Feed」給的網址後面沒有 `/api`，自動補上。
    fn endpoint(&self) -> Result<reqwest::Url, String> {
        let mut url = reqwest::Url::parse(self.url.trim())
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
            .ok_or("網址不正確，請輸入 http:// 或 https:// 開頭的 Torznab 網址")?;
        let path = url.path().trim_end_matches('/').to_string();
        url.set_path(&if path.ends_with("/api") { path } else { format!("{path}/api") });
        Ok(url)
    }

    fn request(&self, parameters: &[(&str, &str)]) -> Result<reqwest::Url, String> {
        let mut url = self.endpoint()?;
        let key = self.api_key.trim();
        url.query_pairs_mut().extend_pairs(parameters).extend_pairs((!key.is_empty()).then_some(("apikey", key)));
        Ok(url)
    }

    pub fn caps_url(&self) -> Result<reqwest::Url, String> {
        self.request(&[("t", "caps")])
    }

    pub fn search_url(&self, query: &str, category: &str) -> Result<reqwest::Url, String> {
        let ids: Vec<String> = CATEGORY_IDS
            .iter()
            .filter(|(name, _)| *name == category)
            .flat_map(|(_, ids)| ids.iter().map(u32::to_string))
            .collect();
        let ids = ids.join(",");
        let mut parameters = vec![("t", "search"), ("q", query), ("extended", "1"), ("limit", "500")];
        if !ids.is_empty() {
            parameters.push(("cat", &ids));
        }
        self.request(&parameters)
    }
}

/// 元素的屬性值（已經解開 `&amp;` 等跳脫）。
fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    let found = element.attributes().flatten().find(|a| a.key.as_ref() == name)?;
    let raw = found.value.to_string();
    Some(quick_xml::escape::unescape(&raw).map(std::borrow::Cow::into_owned).unwrap_or(raw))
}

/// 伺服器用 `<error code="100" description="…"/>` 說明失敗的原因。
fn error_message(element: &BytesStart<'_>) -> String {
    match attribute(element, "code").as_deref() {
        Some("100" | "101" | "102") => "API 金鑰不正確，請重新複製".into(),
        _ => match attribute(element, "description") {
            Some(text) if !text.is_empty() => format!("伺服器回報：{}", text.chars().take(200).collect::<String>()),
            _ => "伺服器回報錯誤".into(),
        },
    }
}

const NOT_TORZNAB: &str = "回應不是 Torznab 的格式，請確認網址";

pub fn parse_caps(body: &[u8]) -> Result<Capabilities, String> {
    let text = String::from_utf8_lossy(body);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut caps = Capabilities::default();
    let mut ids: Vec<u32> = Vec::new();
    let mut found = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e) | Event::Empty(e)) => match e.local_name().as_ref() {
                "caps" => found = true,
                "error" => return Err(error_message(&e)),
                "server" => caps.title = attribute(&e, "title").unwrap_or_default(),
                "category" | "subcat" => ids.extend(attribute(&e, "id").and_then(|id| id.parse::<u32>().ok())),
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => return Err(NOT_TORZNAB.into()),
            _ => {}
        }
    }
    if !found {
        return Err(NOT_TORZNAB.into());
    }
    caps.categories = CATEGORY_IDS
        .iter()
        .filter(|(_, wanted)| wanted.iter().any(|id| ids.contains(id)))
        .map(|(name, _)| (*name).to_string())
        .collect();
    Ok(caps)
}

#[derive(Default)]
struct Item {
    title: String,
    link: String,
    guid: String,
    comments: String,
    date: String,
    size: String,
    enclosure: String,
    magnet: String,
    seeders: Option<i64>,
    peers: Option<i64>,
    /// Jackett 的「全部」索引：這筆結果來自哪個網站。
    indexer: String,
}

/// 解析搜尋結果。`name`、`id`、`site`：來源的名稱、代碼與網址。
pub fn parse_results(body: &[u8], name: &str, id: &str, site: &str) -> Result<Vec<SearchResult>, String> {
    let text = String::from_utf8_lossy(body);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut out = Vec::new();
    let mut item: Option<Item> = None;
    let mut content = String::new();
    let mut found = false;
    loop {
        let event = reader.read_event().map_err(|_| NOT_TORZNAB.to_string())?;
        match event {
            Event::Start(e) => {
                content.clear();
                match e.local_name().as_ref() {
                    "rss" | "channel" => found = true,
                    "error" => return Err(error_message(&e)),
                    "item" => item = Some(Item::default()),
                    _ => item.iter_mut().for_each(|i| i.read_attributes(&e)),
                }
            }
            Event::Empty(e) => {
                if e.local_name().as_ref() == "error" {
                    return Err(error_message(&e));
                }
                item.iter_mut().for_each(|i| i.read_attributes(&e));
            }
            Event::Text(t) => content.push_str(&t.xml10_content()),
            Event::CData(t) => content.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => match r.resolve_char_ref() {
                Ok(Some(c)) => content.push(c),
                _ => content
                    .push_str(quick_xml::escape::resolve_predefined_entity(&r.xml10_content()).unwrap_or_default()),
            },
            Event::End(e) => {
                let value = content.trim().to_string();
                if e.local_name().as_ref() == "item" {
                    out.extend(item.take().and_then(|i| i.into_result(name, id, site)));
                } else if let Some(item) = &mut item {
                    match e.local_name().as_ref() {
                        "title" => item.title = value,
                        "link" => item.link = value,
                        "guid" => item.guid = value,
                        "comments" => item.comments = value,
                        "pubDate" => item.date = value,
                        "size" => item.size = value,
                        "jackettindexer" | "prowlarrindexer" => item.indexer = value,
                        _ => {}
                    }
                }
                content.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if found {
        Ok(out)
    } else {
        Err(NOT_TORZNAB.into())
    }
}

impl Item {
    fn read_attributes(&mut self, e: &BytesStart<'_>) {
        match e.local_name().as_ref() {
            "enclosure" => self.enclosure = attribute(e, "url").unwrap_or_default(),
            "attr" => {
                let (Some(name), Some(value)) = (attribute(e, "name"), attribute(e, "value")) else { return };
                match name.as_str() {
                    "seeders" => self.seeders = parse_count(&value),
                    "peers" => self.peers = parse_count(&value),
                    "magneturl" => self.magnet = value,
                    "size" if self.size.is_empty() => self.size = value,
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn into_result(self, name: &str, id: &str, site: &str) -> Option<SearchResult> {
        let link = [&self.magnet, &self.link, &self.enclosure, &self.guid]
            .into_iter()
            .find_map(|l| super::absolute_link(site, l))?;
        let desc_link = [&self.comments, &self.guid].into_iter().find(|l| super::is_web_url(l) && **l != link);
        if self.title.is_empty() {
            return None;
        }
        Some(SearchResult {
            file_url: link,
            name: self.title,
            size: parse_count(&self.size).unwrap_or(-1),
            seeders: self.seeders.unwrap_or(-1),
            // Torznab 的 peers 是種子加下載者。
            leechers: match (self.peers, self.seeders) {
                (Some(peers), seeders) => (peers - seeders.unwrap_or(0)).max(0),
                _ => -1,
            },
            engine: if self.indexer.is_empty() { name.to_string() } else { format!("{name}・{}", self.indexer) },
            source: id.to_string(),
            site_url: site.to_string(),
            desc_link: desc_link.cloned().unwrap_or_default(),
            pub_date: parse_date(&self.date, None),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(url: &str) -> Torznab {
        Torznab { url: url.into(), api_key: " k&y ".into(), categories: vec![] }
    }

    #[test]
    fn urls() {
        let t = server("http://127.0.0.1:9117/api/v2.0/indexers/all/results/torznab/");
        assert_eq!(
            t.caps_url().unwrap().as_str(),
            "http://127.0.0.1:9117/api/v2.0/indexers/all/results/torznab/api?t=caps&apikey=k%26y"
        );
        let url = server("http://localhost:9696/1/api").search_url("a b", "books").unwrap();
        assert_eq!(url.path(), "/1/api", "已經有 /api 就不再加");
        let pairs: Vec<_> = url.query_pairs().into_owned().collect();
        assert!(pairs.contains(&("q".into(), "a b".into())) && pairs.contains(&("cat".into(), "7000,8000".into())));
        let all = server("http://localhost:9696/1/api").search_url("a", "all").unwrap();
        assert!(!all.as_str().contains("cat="));
        for bad in ["", "localhost:9117", "ftp://x/y", "file:///etc/passwd"] {
            assert!(server(bad).caps_url().is_err(), "{bad}");
        }
    }

    #[test]
    fn capabilities() {
        let caps = parse_caps(
            br#"<?xml version="1.0"?><caps><server title="Jackett &amp; co"/><categories>
              <category id="2000" name="Movies"><subcat id="2030" name="SD"/></category>
              <category id="5000" name="TV"><subcat id="5070" name="Anime"/></category></categories></caps>"#,
        )
        .unwrap();
        assert_eq!(caps.title, "Jackett & co");
        assert_eq!(caps.categories, ["anime", "movies", "tv"]);
        assert!(parse_caps(br#"<error code="100" description="Invalid API Key"/>"#).unwrap_err().contains("API 金鑰"));
        assert!(parse_caps(b"<html><body>hi</body></html>").unwrap_err().contains("Torznab"));
        assert!(parse_caps(b"").is_err());
    }

    #[test]
    fn results() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:torznab="http://torznab.com/schemas/2015/feed"><channel><title>x</title>
<item><title>甲 &amp; 乙</title><guid>https://site/1</guid><jackettindexer id="a">SiteA</jackettindexer>
  <comments>https://site/1#c</comments><pubDate>Thu, 02 Jan 2020 03:04:05 +0000</pubDate><size>1234</size>
  <link>http://127.0.0.1:9117/dl/a/?x=1&amp;y=2</link>
  <torznab:attr name="seeders" value="5"/><torznab:attr name="peers" value="8"/></item>
<item><title><![CDATA[磁力]]></title><guid>g</guid><link>http://127.0.0.1/dl/b</link>
  <torznab:attr name="magneturl" value="magnet:?xt=urn:btih:abc&amp;dn=x"/><torznab:attr name="size" value="99"/></item>
<item><title>沒有連結</title></item>
<item><link>http://site/no-title</link></item>
</channel></rss>"#;
        let list = parse_results(xml.as_bytes(), "Jackett", "j", "http://127.0.0.1:9117/").unwrap();
        assert_eq!(list.len(), 2);
        let a = &list[0];
        assert_eq!((a.name.as_str(), a.engine.as_str(), a.source.as_str()), ("甲 & 乙", "Jackett・SiteA", "j"));
        assert_eq!(a.file_url, "http://127.0.0.1:9117/dl/a/?x=1&y=2");
        assert_eq!((a.size, a.seeders, a.leechers), (1234, 5, 3));
        assert_eq!((a.desc_link.as_str(), a.pub_date), ("https://site/1#c", Some(1_577_934_245)));
        let b = &list[1];
        assert_eq!((b.name.as_str(), b.file_url.as_str()), ("磁力", "magnet:?xt=urn:btih:abc&dn=x"));
        assert_eq!((b.size, b.seeders, b.leechers, b.engine.as_str()), (99, -1, -1, "Jackett"));
        assert!(parse_results(b"<html></html>", "", "", "http://x/").is_err());
        assert!(parse_results(br#"<error code="900" description="boom"/>"#, "", "", "http://x/")
            .unwrap_err()
            .contains("boom"));
    }
}
