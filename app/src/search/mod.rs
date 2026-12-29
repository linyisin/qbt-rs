// qbt-rs — 搜尋引擎
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent src/base/search（searchpluginmanager.cpp、searchhandler.cpp、
// searchdownloadhandler.cpp，2026-11-17 版）：
//   Copyright (C) 2015-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
//   GNU General Public License version 2 or later.
// 同時搜尋選到的來源、結果陸續出現、三分鐘沒結束就停止、可以個別停用。
//
// 和 qBittorrent 不同：它的搜尋外掛是 Python 程式（nova3）。這裡全部用 Rust，不需要安裝 Python，也不能
// 執行 .py 外掛（2026-12-29 決定）。一個「來源」是下面兩種之一：
//   - Torznab（torznab.rs）：接 Jackett、Prowlarr 等工具，它們再去搜尋各網站。
//   - 設定檔（definition.rs）：用 JSON 描述一個網站的搜尋網址與結果的位置。內建的 Internet Archive 也是
//     這樣寫的（app/assets/search/）。
// 清單存在資料資料夾的 search/sources.json。

pub mod definition;
pub mod storage;
pub mod torznab;

use std::path::{Path, PathBuf};
use std::time::Duration;

use iced::futures::stream::FuturesUnordered;
use iced::futures::{SinkExt, Stream, StreamExt};
use serde_json::{json, Value};

pub use definition::Definition;
pub use torznab::Torznab;

/// 內建的來源。只放提供合法內容的網站；其他的由使用者自己加。
const BUILT_IN: [&str; 1] = [include_str!("../../assets/search/internet-archive.json")];
/// 分類的代碼（同 nova3）。
pub const CATEGORIES: [&str; 9] = ["all", "anime", "books", "games", "movies", "music", "pictures", "software", "tv"];
/// 一次搜尋最久跑多久（同 `SearchHandler` 的 m_searchTimeout）。
const SEARCH_TIMEOUT: Duration = Duration::from_secs(180);
/// 一個請求最久等多久。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
/// 一個回應的大小上限。
pub const MAX_RESPONSE: usize = 10 * 1024 * 1024;
/// 一個來源最多留幾筆結果：清單太長沒有意義，也防止惡意的伺服器塞爆記憶體。
const MAX_RESULTS: usize = 2000;
/// 下載時最多跟著轉址幾次。
const MAX_REDIRECTS: usize = 10;

/// 分類的顯示名稱（`SearchPluginManager::categoryFullName`）。
pub fn category_name(category: &str) -> &str {
    match category {
        "all" => "所有分類",
        "anime" => "動畫",
        "books" => "書籍",
        "games" => "遊戲",
        "movies" => "電影",
        "music" => "音樂",
        "pictures" => "圖片",
        "software" => "軟體",
        "tv" => "電視節目",
        other => other,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub file_url: String,
    pub name: String,
    /// 位元組；-1 表示不知道。
    pub size: i64,
    /// -1 表示不知道。
    pub seeders: i64,
    pub leechers: i64,
    /// 顯示的搜尋引擎名稱。
    pub engine: String,
    /// 來源的代碼（`Source::id`），下載時用。
    pub source: String,
    pub site_url: String,
    pub desc_link: String,
    /// Unix 秒。
    pub pub_date: Option<i64>,
}

/// 搜尋過程中的事件。
#[derive(Clone, Debug)]
pub enum SearchEvent {
    Results(Vec<SearchResult>),
    /// 全部結束。
    Finished(SearchOutcome),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchOutcome {
    Done,
    /// 有些來源失敗，其他的有搜到。
    Partial(String),
    Failed(String),
}

/// 下載結果得到的東西。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    Magnet(String),
    /// 下載好的 .torrent 檔。
    File(PathBuf),
}

pub fn is_web_url(text: &str) -> bool {
    let start = |scheme: &str| text.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme));
    start("http://") || start("https://")
}

fn is_magnet(text: &str) -> bool {
    text.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("magnet:"))
}

/// 結果裡的連結轉成完整網址；只接受網頁與磁力連結，不能指到本機檔案或別的協定。
fn absolute_link(base: &str, link: &str) -> Option<String> {
    let link = link.trim();
    if link.is_empty() {
        return None;
    }
    if is_magnet(link) {
        return Some(link.to_string());
    }
    let url = reqwest::Url::parse(base).ok()?.join(link).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.to_string())
}

// ───────────────────────────── 網路 ─────────────────────────────

/// 說明失敗的原因。不附上原始錯誤：裡面有完整網址，可能含 API 金鑰。
fn request_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "等了很久沒有回應".into()
    } else {
        "連不上，請確認網址與網路連線".into()
    }
}

async fn get(url: &str) -> Result<Vec<u8>, String> {
    // 同 qBittorrent `applyProxySettings`：全域 proxy 的「一般用途」。
    let response = crate::net::client(crate::net::Purpose::General, REQUEST_TIMEOUT)
        .get(url)
        .send()
        .await
        .map_err(|e| request_error(&e))?;
    read(response).await
}

async fn read(response: reqwest::Response) -> Result<Vec<u8>, String> {
    match response.status().as_u16() {
        200..=299 => {}
        401 | 403 => return Err("網站拒絕存取（可能要登入或 API 金鑰不正確）".into()),
        429 => return Err("查詢太頻繁，網站暫時拒絕，請過一陣子再試".into()),
        code => return Err(format!("網站回應錯誤（HTTP {code}）")),
    }
    crate::net::read_limited(response, MAX_RESPONSE).await.map_err(|e| match e {
        crate::net::ReadError::TooLarge => "回應的內容太大".into(),
        crate::net::ReadError::Interrupted(_) => "下載到一半中斷了".into(),
    })
}

/// 匯入設定檔：從網址下載。
pub async fn fetch_definition(url: String) -> Result<String, String> {
    get(&url).await.map(|body| String::from_utf8_lossy(&body).into_owned())
}

/// 寫入只有自己能讀的檔案。
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, bytes)
}

/// 匯入設定檔：讀本機檔案。
pub fn read_definition(path: &Path) -> Result<String, String> {
    let size = std::fs::metadata(path).map_err(|_| "讀不到這個檔案，請確認路徑")?.len();
    if size > MAX_RESPONSE as u64 {
        return Err("這個檔案太大了，不像是搜尋來源的設定檔".into());
    }
    std::fs::read_to_string(path).map_err(|_| "讀不到這個檔案，或不是文字檔".into())
}

/// 下載 `url` 的 torrent。自己處理轉址：Jackett 的下載連結常常轉到磁力連結，HTTP client 會當成錯誤。
async fn fetch_torrent(url: &str) -> Result<Fetched, String> {
    let client = crate::net::client_without_redirects(crate::net::Purpose::General, REQUEST_TIMEOUT);
    let mut url = url.to_string();
    for _ in 0..MAX_REDIRECTS {
        if is_magnet(&url) {
            return Ok(Fetched::Magnet(url));
        }
        let response = client.get(&url).send().await.map_err(|e| request_error(&e))?;
        if response.status().is_redirection() {
            let location =
                response.headers().get("location").map(|l| String::from_utf8_lossy(l.as_bytes()).into_owned());
            url = location.and_then(|l| absolute_link(&url, &l)).ok_or("網站轉到不能下載的位址")?;
            continue;
        }
        let body = read(response).await?;
        // .torrent 檔是 bencode 的字典：d 後面接第一個鍵的長度。
        if !matches!(body[..], [b'd', b'0'..=b'9', ..]) {
            return Err("網站給的不是 .torrent 檔，可能要先登入".into());
        }
        let path = std::env::temp_dir().join(format!("qbt-rs-{}.torrent", uuid::Uuid::new_v4()));
        // 私人 tracker 的 .torrent 裡有個人的通行碼。
        write_private(&path, &body).map_err(|e| format!("無法寫入暫存檔（{e}）"))?;
        return Ok(Fetched::File(path));
    }
    Err("網站一直轉址".into())
}

// ───────────────────────────── 來源 ─────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub built_in: bool,
    pub kind: SourceKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SourceKind {
    Torznab(Torznab),
    Site(Box<Definition>),
}

impl Source {
    fn site(definition: Definition, enabled: bool, built_in: bool) -> Source {
        Source {
            id: definition.id.clone(),
            name: definition.name.clone(),
            enabled,
            built_in,
            kind: SourceKind::Site(Box::new(definition)),
        }
    }

    pub fn url(&self) -> &str {
        match &self.kind {
            SourceKind::Torznab(t) => &t.url,
            SourceKind::Site(d) => &d.url,
        }
    }

    pub fn categories(&self) -> Vec<String> {
        match &self.kind {
            SourceKind::Torznab(t) => t.categories.clone(),
            SourceKind::Site(d) => d.categories.keys().filter(|c| *c != "all").cloned().collect(),
        }
    }

    /// 顯示的種類。
    pub fn kind_name(&self) -> &'static str {
        match (&self.kind, self.built_in) {
            (_, true) => "內建",
            (SourceKind::Torznab(_), _) => "Torznab",
            (SourceKind::Site(_), _) => "設定檔",
        }
    }

    fn to_json(&self) -> Value {
        let mut value = json!({ "id": self.id, "enabled": self.enabled });
        match &self.kind {
            _ if self.built_in => {}
            SourceKind::Torznab(t) => {
                value["name"] = json!(self.name);
                value["torznab"] = json!({ "url": t.url, "apiKey": t.api_key, "categories": t.categories });
            }
            SourceKind::Site(d) => value["definition"] = d.to_json().clone(),
        }
        value
    }

    /// 讀一筆；`None`：內建的（只存啟用與否）或看不懂的。
    fn from_json(value: &Value) -> Option<Source> {
        let enabled = value["enabled"].as_bool().unwrap_or(true);
        if value["definition"].is_object() {
            return Some(Source::site(Definition::from_json(value["definition"].clone()).ok()?, enabled, false));
        }
        let torznab = &value["torznab"];
        let text = |v: &Value| v.as_str().map(str::to_string);
        Some(Source {
            id: text(&value["id"])?,
            name: text(&value["name"])?,
            enabled,
            built_in: false,
            kind: SourceKind::Torznab(Torznab {
                url: text(&torznab["url"])?,
                api_key: text(&torznab["apiKey"]).unwrap_or_default(),
                categories: torznab["categories"].as_array()?.iter().filter_map(text).collect(),
            }),
        })
    }

    /// 搜尋；每拿到一頁就交給 `found`。
    async fn search(
        &self,
        query: &str,
        category: &str,
        mut found: impl FnMut(Vec<SearchResult>),
    ) -> Result<(), String> {
        match &self.kind {
            SourceKind::Torznab(t) => {
                let body = get(t.search_url(query, category)?.as_str()).await?;
                let mut results = torznab::parse_results(&body, &self.name, &self.id, &t.url)?;
                results.truncate(MAX_RESULTS);
                found(results);
            }
            SourceKind::Site(d) => {
                let mut total = 0;
                for page in d.first_page..d.first_page.saturating_add(d.pages) {
                    // 網站沒有這個分類：沒有結果，不是錯誤（同 nova2）。
                    let Some(url) = d.page_url(query, category, page) else { return Ok(()) };
                    let body = get(&url).await?;
                    let mut results = d.parse_results(&body)?;
                    results.truncate(MAX_RESULTS - total);
                    let count = results.len();
                    total += count;
                    found(results);
                    if count == 0 || total >= MAX_RESULTS {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// 確認來源能用，回傳給使用者看的說明。
    async fn test(self) -> Result<String, String> {
        match &self.kind {
            SourceKind::Torznab(t) => {
                torznab::parse_caps(&get(t.caps_url()?.as_str()).await?)?;
                Ok(format!("「{}」可以使用", self.name))
            }
            SourceKind::Site(_) => {
                let mut count = 0;
                self.search("linux", "all", |r| count += r.len()).await?;
                Ok(format!("「{}」可以使用（用「linux」試搜尋，第一次找到 {count} 筆）", self.name))
            }
        }
    }
}

/// 連到 Torznab 伺服器確認能用，並讀取名稱與支援的分類。
pub async fn check_torznab(url: String, api_key: String) -> Result<(Torznab, String), String> {
    let mut torznab = Torznab { url: url.trim().to_string(), api_key: api_key.trim().to_string(), categories: vec![] };
    let caps = torznab::parse_caps(&get(torznab.caps_url()?.as_str()).await?)?;
    torznab.categories = caps.categories;
    Ok((torznab, caps.title))
}

// ───────────────────────────── 引擎 ─────────────────────────────

/// 搜尋來源的清單。
#[derive(Clone, Debug, Default)]
pub struct SearchEngine {
    /// 資料資料夾；`None` 表示假資料模式，不連網路也不存檔。
    dir: Option<PathBuf>,
    pub sources: Vec<Source>,
    /// 0.2.0 以前裝的 Python 外掛的名稱，還沒告訴使用者不再支援。
    old_plugins: Vec<String>,
}

fn sources_file(dir: &Path) -> PathBuf {
    dir.join("search").join("sources.json")
}

/// 舊版的 nova3/engines/ 裡的外掛。
fn old_plugins(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir.join("nova3").join("engines"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".py")?.to_string()))
        .filter(|n| !n.starts_with('_'))
        .collect();
    names.sort();
    names
}

impl SearchEngine {
    pub fn new(data_dir: Option<&Path>) -> Self {
        let mut engine = SearchEngine {
            dir: data_dir.map(Path::to_path_buf),
            sources: BUILT_IN
                .iter()
                .filter_map(|text| Some(Source::site(Definition::parse(text).ok()?, true, true)))
                .collect(),
            old_plugins: Vec::new(),
        };
        let Some(dir) = data_dir else { return engine };
        let file = sources_file(dir);
        let saved = std::fs::read(&file).ok();
        let value = saved.as_deref().map(serde_json::from_slice::<Value>);
        match value {
            Some(Ok(value)) => engine.load(&value),
            Some(Err(_)) => {
                // 壞掉的檔案留著：裡面可能有使用者的 API 金鑰，不能被下次儲存蓋掉。
                let _ = std::fs::rename(&file, file.with_extension("json.broken"));
                crate::log::log_msg(
                    "搜尋來源的清單讀不懂，已經改名保留成 sources.json.broken",
                    crate::log::MsgType::Warning,
                );
            }
            None => engine.old_plugins = old_plugins(dir),
        }
        engine
    }

    fn load(&mut self, value: &Value) {
        for item in value["sources"].as_array().into_iter().flatten() {
            let id = item["id"].as_str().unwrap_or_default();
            if let Some(built_in) = self.sources.iter_mut().find(|s| s.built_in && s.id == id) {
                built_in.enabled = item["enabled"].as_bool().unwrap_or(true);
            } else if let Some(source) = Source::from_json(item) {
                if !self.sources.iter().any(|s| s.id == source.id) {
                    self.sources.push(source);
                }
            }
        }
    }

    fn save(&self) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        let file = sources_file(dir);
        let value = json!({ "version": 1, "sources": self.sources.iter().map(Source::to_json).collect::<Vec<_>>() });
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(file.parent().unwrap_or(dir))?;
            let tmp = file.with_extension("json.tmp");
            // 裡面有 API 金鑰。
            write_private(&tmp, &serde_json::to_vec_pretty(&value)?)?;
            std::fs::rename(&tmp, &file)
        };
        write().map_err(|e| format!("無法儲存搜尋來源（{e}），請確認資料資料夾可以寫入"))
    }

    /// 第一次用搜尋時的說明：以前裝的 Python 外掛不能再用了。只說一次。
    pub fn take_notice(&mut self) -> Option<String> {
        let names = std::mem::take(&mut self.old_plugins);
        if names.is_empty() {
            return None;
        }
        // 存檔之後就有 sources.json，下次不再提醒。
        let _ = self.save();
        Some(format!(
            "搜尋已經改寫，不再需要 Python，以前安裝的外掛（{}）也不能再用。請在「搜尋來源…」加入 Jackett 或 Prowlarr，或匯入設定檔；舊的外掛檔案沒有刪除",
            names.join("、")
        ))
    }

    /// 可以搜尋了嗎；不行的話回傳原因與處理方式。
    pub fn readiness(&self) -> Result<(), String> {
        match self.dir {
            Some(_) => Ok(()),
            None => Err("假資料模式不能搜尋，請用一般模式啟動 qbt-rs。".into()),
        }
    }

    pub fn get(&self, id: &str) -> Option<&Source> {
        self.sources.iter().find(|s| s.id == id)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        if let Some(source) = self.sources.iter_mut().find(|s| s.id == id) {
            source.enabled = enabled;
        }
        self.save()
    }

    /// 移除來源；內建的只能停用。
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.sources.retain(|s| s.built_in || s.id != id);
        self.save()
    }

    /// 加入 Torznab 伺服器；同一個網址已經有了就更新。`title`：伺服器自己的名稱，使用者沒有取名時用。
    pub fn add_torznab(&mut self, name: &str, title: &str, torznab: Torznab) -> Result<String, String> {
        let host = reqwest::Url::parse(&torznab.url).ok().and_then(|u| u.host_str().map(str::to_string));
        let name = [name, title, host.as_deref().unwrap_or_default(), "Torznab"]
            .into_iter()
            .map(str::trim)
            .find(|n| !n.is_empty())
            .unwrap_or_default()
            .to_string();
        let same = |s: &&mut Source| matches!(&s.kind, SourceKind::Torznab(t) if t.url == torznab.url);
        if let Some(source) = self.sources.iter_mut().find(same) {
            source.name.clone_from(&name);
            source.kind = SourceKind::Torznab(torznab);
        } else {
            self.sources.push(Source {
                id: uuid::Uuid::new_v4().to_string(),
                name: name.clone(),
                enabled: true,
                built_in: false,
                kind: SourceKind::Torznab(torznab),
            });
        }
        self.save().map(|()| format!("已經加入「{name}」"))
    }

    /// 匯入一份設定檔；代碼相同的換成新的。
    pub fn import(&mut self, text: &str) -> Result<String, String> {
        let definition = Definition::parse(text)?;
        let name = definition.name.clone();
        match self.sources.iter_mut().find(|s| s.id == definition.id) {
            Some(old) if old.built_in => return Err(format!("代碼「{}」和內建的來源相同，請改用別的", definition.id)),
            Some(old) => *old = Source::site(definition, old.enabled, false),
            None => self.sources.push(Source::site(definition, true, false)),
        }
        self.save().map(|()| format!("已經匯入「{name}」"))
    }

    pub fn test_task(&self, id: &str) -> impl std::future::Future<Output = Result<String, String>> + use<> {
        let source = self.get(id).cloned();
        let ready = self.readiness();
        async move {
            ready?;
            source.ok_or("這個來源已經移除了")?.test().await
        }
    }

    /// 開始搜尋，回傳事件的串流。中途丟掉串流就會停止。
    pub fn search(&self, ids: &[String], category: String, query: String) -> impl Stream<Item = SearchEvent> + use<> {
        let sources: Vec<Source> = self.sources.iter().filter(|s| ids.contains(&s.id)).cloned().collect();
        iced::stream::channel(64, async move |mut output: iced::futures::channel::mpsc::Sender<SearchEvent>| {
            let outcome = run_search(&sources, &category, &query, &mut output).await;
            let _ = output.send(SearchEvent::Finished(outcome)).await;
        })
    }

    /// 下載不是磁力連結的結果。
    pub fn download_task(
        &self,
        result: &SearchResult,
    ) -> impl std::future::Future<Output = Result<Fetched, String>> + use<> {
        let definition = self.get(&result.source).and_then(|s| match &s.kind {
            SourceKind::Site(d) if d.needs_page() => Some(d.clone()),
            _ => None,
        });
        let url = result.file_url.clone();
        async move {
            let Some(definition) = definition else { return fetch_torrent(&url).await };
            let page = get(&url).await?;
            let link = definition.download_link(&url, &page).ok_or("在說明頁找不到下載連結，網站可能改版了")?;
            fetch_torrent(&link).await
        }
    }
}

async fn run_search(
    sources: &[Source],
    category: &str,
    query: &str,
    output: &mut iced::futures::channel::mpsc::Sender<SearchEvent>,
) -> SearchOutcome {
    let (sender, mut found) = tokio::sync::mpsc::unbounded_channel();
    let mut errors: Vec<String> = Vec::new();
    let mut any = false;
    let mut running: FuturesUnordered<_> = sources
        .iter()
        .map(|source| {
            let sender = sender.clone();
            async move {
                let search = source.search(query, category, |results| drop(sender.send(results)));
                (source, search.await)
            }
        })
        .collect();
    drop(sender);
    let work = async {
        loop {
            tokio::select! {
                Some(results) = found.recv() => {
                    if !results.is_empty() {
                        any = true;
                        let _ = output.send(SearchEvent::Results(results)).await;
                    }
                }
                Some((source, result)) = running.next() => {
                    if let Err(e) = result {
                        errors.push(format!("{}：{e}", source.name));
                    }
                }
                else => break,
            }
        }
    };
    if tokio::time::timeout(SEARCH_TIMEOUT, work).await.is_err() {
        errors.push("超過三分鐘還沒結束，已經停止".into());
    }
    let text = errors.join("；");
    match (errors.is_empty(), any || errors.len() < sources.len()) {
        (true, _) => SearchOutcome::Done,
        (false, true) => SearchOutcome::Partial(text),
        (false, false) => SearchOutcome::Failed(text),
    }
}

#[cfg(test)]
mod tests;
