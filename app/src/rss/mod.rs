// qbt-rs — RSS（里程碑 6）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 引擎無關，對照翻譯 qBittorrent 的 src/base/rss（2026-11-17 版）。各檔案的檔頭註明對應的原始檔與版權。
// 這個檔案的 `Rss` 把 qBittorrent 的 `RSS::Session`（定時更新）與 `RSS::AutoDownloader`（自動下載）
// 接在一起，App 只要在每秒的 Tick 問它「哪些 feed 該更新」，下載完再把結果交給它。
//
// 更新排程（`Session::refresh`）：每個 feed 記下次更新的時間，到了就抓；間隔用 feed 自己的設定，
// 沒設定就用全域的分鐘數。同一個網站的兩次抓取至少間隔 `fetch_delay_secs` 秒
// （qBittorrent 用 `registerSequentialService` 做到同樣的事）。
//
// 自動下載（`AutoDownloader::processJob`）：新的未讀文章、有種子網址時，依優先度找第一條接受它的規則。
// 和原版的差異：原版在 .torrent 下載完、真的加入後才把文章標為已讀；這裡交給後端新增時就標為已讀
// （新增失敗時後端會另外顯示錯誤）。

pub mod fetch;
pub mod icon;
pub mod parser;
pub mod rule;
pub mod rules_json;
pub mod session;
pub mod store;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::backend::BackendError;
use rule::{RegexCache, Rule, SmartFilter};
use session::{Feed, Session};
use store::{RssSettings, RssStore};

/// 規則決定要新增的 torrent。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoAdd {
    pub url: String,
    pub save_path: String,
    pub category: String,
    pub add_stopped: Option<bool>,
    pub rule: String,
    pub title: String,
}

pub struct Rss {
    pub session: Session,
    /// 依優先度排序。
    pub rules: Vec<Rule>,
    pub settings: RssSettings,
    store: Option<RssStore>,
    smart: SmartFilter,
    cache: RegexCache,
    /// feed uid → 下次更新的時間（Unix 毫秒）。沒有記錄表示馬上更新。
    next_refresh: HashMap<String, i64>,
    /// 主機 → 上次開始抓取的時間。
    host_last_fetch: HashMap<String, i64>,
    /// 下載中的 feed。
    in_flight: HashSet<String>,
    /// 網站圖示的資料夾（`<uid>.ico`，同 qBittorrent）；`None`（mock、測試）不存檔也不下載。
    pub icon_dir: Option<std::path::PathBuf>,
    /// 網站圖示（feed uid → 畫面用的 SVG）。
    pub icons: HashMap<String, String>,
    /// 這次執行已經試過下載圖示的 feed（沒有圖示的網站不要一直重試）。
    icon_tried: HashSet<String>,
}

impl Rss {
    /// 從資料資料夾的 rss.sqlite 載入；`data_dir` 是 `None` 時只放在記憶體裡（mock 與測試）。
    pub fn load(data_dir: Option<&Path>) -> (Rss, Option<BackendError>) {
        let opened = match data_dir {
            Some(dir) => RssStore::open(&dir.join("rss.sqlite")),
            None => RssStore::open_in_memory(),
        };
        let mut error = None;
        let (store, session, rules, settings) = match opened {
            Ok(store) => {
                let session = store.load_session().unwrap_or_else(|e| {
                    error = Some(e);
                    Session::new()
                });
                let rules = store.load_rules().unwrap_or_else(|e| {
                    error.get_or_insert(e);
                    Vec::new()
                });
                let settings = store.load_settings();
                (Some(store), session, rules, settings)
            }
            Err(e) => {
                error = Some(e);
                (None, Session::new(), Vec::new(), RssSettings::default())
            }
        };
        let mut rss = Rss {
            session,
            rules,
            smart: SmartFilter::default(),
            settings,
            store,
            cache: RegexCache::default(),
            next_refresh: HashMap::new(),
            host_last_fetch: HashMap::new(),
            in_flight: HashSet::new(),
            icon_dir: data_dir.map(|d| d.join("rss-icons")),
            icons: HashMap::new(),
            icon_tried: HashSet::new(),
        };
        rule::sort_rules(&mut rss.rules);
        rss.rebuild_smart_filter();
        rss.load_icons();
        (rss, error)
    }

    fn icon_path(&self, uid: &str) -> Option<std::path::PathBuf> {
        self.icon_dir.as_ref().map(|d| d.join(format!("{uid}.ico")))
    }

    /// 讀已經存好的網站圖示。
    fn load_icons(&mut self) {
        let uids: Vec<String> = self.session.feeds().map(|(_, f)| f.uid.clone()).collect();
        for uid in uids {
            let svg = self.icon_path(&uid).and_then(|p| std::fs::read(p).ok()).and_then(|b| icon::icon_svg(&b));
            if let Some(svg) = svg {
                self.icons.insert(uid, svg);
            }
        }
    }

    /// 這個 feed 要下載圖示嗎（還沒有圖示、這次還沒試過、有地方存）。呼叫後就算試過了。
    pub fn wants_icon(&mut self, uid: &str) -> Option<String> {
        if self.icon_dir.is_none() || self.icons.contains_key(uid) || !self.icon_tried.insert(uid.to_string()) {
            return None;
        }
        self.session.feed(uid).map(|f| f.url.clone())
    }

    /// 圖示下載好了：看得懂就存檔並開始使用（同 qBittorrent：檔名是 feed 的 uid）。
    pub fn on_icon(&mut self, uid: &str, bytes: &[u8]) {
        let Some(svg) = icon::icon_svg(bytes) else {
            return;
        };
        if let Some(path) = self.icon_path(uid) {
            let _ = path.parent().map(std::fs::create_dir_all);
            if let Err(e) = std::fs::write(&path, bytes) {
                eprintln!("無法儲存 RSS 圖示：{e}");
            }
        }
        self.icons.insert(uid.to_string(), svg);
    }

    /// 網址換了或 feed 刪掉了：舊圖示不再適用。
    fn forget_icon(&mut self, uid: &str) {
        self.icons.remove(uid);
        self.icon_tried.remove(uid);
        if let Some(path) = self.icon_path(uid) {
            let _ = std::fs::remove_file(path);
        }
    }

    fn rebuild_smart_filter(&mut self) {
        let filters: Vec<&str> = self.settings.smart_filters.iter().map(String::as_str).collect();
        self.smart = SmartFilter::new(&filters, self.settings.download_repacks);
    }

    fn max_articles(&self) -> usize {
        self.settings.max_articles as usize
    }

    pub fn unread_count(&self) -> usize {
        self.session.unread_count("")
    }

    // ───────────────────────────── 存檔 ─────────────────────────────

    fn save_tree(&mut self) -> Result<(), BackendError> {
        match &mut self.store {
            Some(store) => store.save_tree(&self.session),
            None => Ok(()),
        }
    }

    fn save_feed(&mut self, uid: &str) -> Result<(), BackendError> {
        match (&mut self.store, self.session.feed(uid)) {
            (Some(store), Some(feed)) => store.save_articles(feed),
            _ => Ok(()),
        }
    }

    fn save_rules(&mut self) -> Result<(), BackendError> {
        match &mut self.store {
            Some(store) => store.save_rules(&self.rules),
            None => Ok(()),
        }
    }

    pub fn save_settings(&mut self) -> Result<(), BackendError> {
        match &mut self.store {
            Some(store) => store.save_settings(&self.settings),
            None => Ok(()),
        }
    }

    // ───────────────────────────── 更新排程 ─────────────────────────────

    fn interval_ms(&self, feed: &Feed) -> i64 {
        let secs = if feed.refresh_interval > 0 {
            feed.refresh_interval
        } else {
            u64::from(self.settings.refresh_interval_min.max(1)) * 60
        };
        // 使用者可以輸入任意大的秒數；最多一年，後面的加法才不會溢位。
        const MAX_SECS: u64 = 365 * 24 * 60 * 60;
        secs.min(MAX_SECS) as i64 * 1000
    }

    /// 現在該抓的 feed：（uid, 網址）。回傳的 feed 標為下載中，並排好下次更新的時間。
    /// 沒有開啟定時抓取時只回傳 `force` 指定要立即更新的。
    pub fn due_feeds(&mut self, now: i64) -> Vec<(String, String)> {
        let delay = i64::from(self.settings.fetch_delay_secs) * 1000;
        let mut due = Vec::new();
        let candidates: Vec<(String, String, i64)> =
            self.session.feeds().map(|(_, f)| (f.uid.clone(), f.url.clone(), self.interval_ms(f))).collect();
        for (uid, url, interval) in candidates {
            if self.in_flight.contains(&uid) {
                continue;
            }
            let next = self.next_refresh.get(&uid).copied();
            let scheduled = self.settings.processing_enabled && next.is_none_or(|t| now >= t.saturating_sub(1000));
            let forced = next == Some(i64::MIN);
            if !scheduled && !forced {
                continue;
            }
            let host = fetch::host_of(&url);
            if self.host_last_fetch.get(&host).is_some_and(|t| now < t + delay) {
                continue; // 同一個網站剛抓過，下一秒再試
            }
            self.host_last_fetch.insert(host, now);
            self.next_refresh.insert(uid.clone(), now + interval);
            self.in_flight.insert(uid.clone());
            if let Some(feed) = self.session.feed_mut(&uid) {
                feed.loading = true;
            }
            due.push((uid, url));
        }
        due
    }

    /// 要求立即更新 `path` 底下的 feed（「更新」與「全部更新」）；實際的抓取在下一次 `due_feeds`。
    pub fn request_refresh(&mut self, path: &str) {
        let uids: Vec<String> = self.session.feeds_under(path).map(|(_, f)| f.uid.clone()).collect();
        for uid in uids {
            self.next_refresh.insert(uid, i64::MIN);
        }
    }

    /// 下載完成：解析、合併文章、存檔，回傳規則決定要新增的 torrent。
    pub fn on_fetched(
        &mut self,
        uid: &str,
        result: Result<Vec<u8>, fetch::FetchError>,
        now: i64,
    ) -> (Vec<AutoAdd>, Option<BackendError>) {
        self.in_flight.remove(uid);
        let Some(feed) = self.session.feed(uid) else {
            return (Vec::new(), None); // 下載期間被刪掉了
        };
        let feed_url = feed.url.clone();
        let data = match result {
            Ok(data) => data,
            Err(error) => {
                // 同 qBittorrent `Feed::handleDownloadFinished`。
                crate::log::log_msg(
                    format!("無法下載 RSS feed「{feed_url}」：{}", error.message),
                    crate::log::MsgType::Warning,
                );
                self.session.fail(uid, error.message);
                return (Vec::new(), None);
            }
        };
        let parsed = parser::parse(&data, &feed.last_build_date, now);
        let parse_error = parsed.error.clone();
        let max = self.max_articles();
        let outcome = self.session.apply_result(uid, parsed, max, now);
        if let (Some(error), Some(feed)) = (parse_error, self.session.feed_mut(uid)) {
            crate::log::log_msg(format!("無法解析 RSS feed「{feed_url}」：{error}"), crate::log::MsgType::Warning);
            feed.error = Some(format!("這個網址的內容不是有效的 RSS／Atom feed，請確認網址（{error}）"));
        } else {
            crate::log::log_msg(
                format!("已更新 RSS feed「{feed_url}」，新增 {} 篇文章", outcome.new_articles.len()),
                crate::log::MsgType::Normal,
            );
        }
        let mut save_error = None;
        if outcome.renamed_to.is_some() {
            save_error = self.save_tree().err();
        }
        let adds = if self.settings.auto_download {
            self.process_articles(&feed_url, uid, &outcome.new_articles)
        } else {
            Vec::new()
        };
        for add in &adds {
            // 同 qBittorrent `AutoDownloader::processJob`。
            crate::log::log_msg(
                format!("RSS 文章「{}」符合規則「{}」，正在新增 torrent", add.title, add.rule),
                crate::log::MsgType::Normal,
            );
        }
        if let Err(e) = self.save_feed(uid) {
            save_error.get_or_insert(e);
        }
        if !adds.is_empty() {
            if let Err(e) = self.save_rules() {
                save_error.get_or_insert(e);
            }
        }
        (adds, save_error)
    }

    // ───────────────────────────── 自動下載 ─────────────────────────────

    /// 對指定的文章套用規則；接受的文章標為已讀。
    fn process_articles(&mut self, feed_url: &str, uid: &str, ids: &[String]) -> Vec<AutoAdd> {
        let mut adds = Vec::new();
        for id in ids {
            let Some(article) = self.session.feed(uid).and_then(|f| f.article(id)) else {
                continue;
            };
            if article.read || article.torrent_url.is_empty() {
                continue;
            }
            let (title, date, url) = (article.title.clone(), article.date, article.torrent_url.clone());
            let Some(index) =
                rule::find_accepting_rule(&mut self.rules, feed_url, &title, date, &self.smart, &mut self.cache)
            else {
                continue;
            };
            if !rule::is_supported_torrent_url(&url) {
                continue; // 同原版：只記錄警告，不新增
            }
            let r = &self.rules[index];
            adds.push(AutoAdd {
                url,
                save_path: r.save_path.clone(),
                category: r.category.clone(),
                add_stopped: r.add_stopped,
                rule: r.name.clone(),
                title,
            });
            self.session.mark_article_read(uid, id);
        }
        adds
    }

    /// 對所有未讀文章重新套用規則（`AutoDownloader::resetProcessingQueue`）：開啟自動下載、
    /// 規則改變、啟動時呼叫。
    pub fn process_all_unread(&mut self) -> (Vec<AutoAdd>, Option<BackendError>) {
        if !self.settings.auto_download {
            return (Vec::new(), None);
        }
        let feeds: Vec<(String, String, Vec<String>)> = self
            .session
            .feeds()
            .map(|(_, f)| {
                let unread = f.articles.iter().filter(|a| !a.read).map(|a| a.id.clone()).collect();
                (f.uid.clone(), f.url.clone(), unread)
            })
            .collect();
        let mut adds = Vec::new();
        let mut error = None;
        for (uid, url, ids) in feeds {
            let found = self.process_articles(&url, &uid, &ids);
            if !found.is_empty() {
                adds.extend(found);
                if let Err(e) = self.save_feed(&uid) {
                    error.get_or_insert(e);
                }
            }
        }
        if !adds.is_empty() {
            if let Err(e) = self.save_rules() {
                error.get_or_insert(e);
            }
        }
        (adds, error)
    }

    /// 規則目前會符合的文章（規則編輯器的「符合的 RSS 文章」預覽，`updateMatchingArticles`）：
    /// （feed 名稱, 符合的文章標題，依標題排序）。只預覽，不改變規則的狀態。
    pub fn matching_articles(&self, rule: &Rule) -> Vec<(String, Vec<String>)> {
        let mut cache = RegexCache::default();
        let mut out = Vec::new();
        for url in &rule.feed_urls {
            let Some(feed) = self.session.feed_by_url(url) else {
                continue; // feed 已經刪掉了
            };
            let mut titles: Vec<String> = feed
                .articles
                .iter()
                .filter(|a| rule.matches(&a.title, a.date, &self.smart, &mut cache).is_some())
                .map(|a| a.title.clone())
                .collect();
            if titles.is_empty() {
                continue;
            }
            titles.sort();
            titles.dedup();
            let name = self.session.path_of(&feed.uid).map(session::relative_name).unwrap_or(&feed.url).to_string();
            out.push((name, titles));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// 規則依名稱排序的複本（和規則編輯器比較有沒有改過）。
    pub fn rules_sorted_by_name(&self) -> Vec<Rule> {
        let mut rules = self.rules.clone();
        rules.sort_by(|a, b| a.name.cmp(&b.name));
        rules
    }

    pub fn set_rules(&mut self, mut rules: Vec<Rule>) -> Result<(), BackendError> {
        rule::sort_rules(&mut rules);
        self.rules = rules;
        self.cache = RegexCache::default();
        self.save_rules()
    }

    pub fn apply_settings(&mut self, settings: RssSettings) -> Result<(), BackendError> {
        let trim = settings.max_articles < self.settings.max_articles;
        let interval_changed = settings.refresh_interval_min != self.settings.refresh_interval_min;
        self.settings = settings;
        self.rebuild_smart_filter();
        if trim {
            self.session.trim_articles(self.max_articles());
            let uids: Vec<String> = self.session.feeds().map(|(_, f)| f.uid.clone()).collect();
            for uid in uids {
                self.save_feed(&uid)?;
            }
        }
        if interval_changed {
            // 同 `Session::setRefreshInterval`：從現在重新計時。
            self.next_refresh.clear();
        }
        self.save_settings()
    }

    // ───────────────────────────── 修改樹 ─────────────────────────────

    /// 新增訂閱，名稱先用網址（抓到標題後自動改名）。回傳新的 feed uid。
    pub fn add_feed(&mut self, url: &str, folder: &str) -> Result<String, BackendError> {
        let url = url.trim();
        if url.is_empty() {
            return Err(BackendError::new("沒有輸入網址", "請輸入 RSS feed 的網址"));
        }
        let mut uid = uuid::Uuid::new_v4().to_string();
        while self.session.feed(&uid).is_some() {
            uid = uuid::Uuid::new_v4().to_string();
        }
        let path = session::join_path(folder, url);
        self.session
            .add_feed(Feed::new(uid.clone(), url), &path)
            .map_err(|e| BackendError::new(e, "請換一個網址，或先刪除舊的訂閱"))?;
        self.save_tree()?;
        self.next_refresh.insert(uid.clone(), i64::MIN); // 新增後馬上抓一次
        Ok(uid)
    }

    pub fn add_folder(&mut self, parent: &str, name: &str) -> Result<String, BackendError> {
        let path = session::join_path(parent, name.trim());
        self.session.add_folder(&path).map_err(|e| BackendError::new(e, "請換一個名稱"))?;
        self.save_tree()?;
        Ok(path)
    }

    pub fn rename(&mut self, path: &str, new_name: &str) -> Result<String, BackendError> {
        let new_name = new_name.trim();
        if new_name.contains(session::SEPARATOR) {
            return Err(BackendError::new("名稱不能有反斜線（\\）", "請換一個名稱"));
        }
        let dest = session::join_path(session::parent_path(path), new_name);
        self.session.move_item(path, &dest).map_err(|e| BackendError::new(e, "請換一個名稱"))?;
        self.save_tree()?;
        Ok(dest)
    }

    /// 「Feed 選項」（qBittorrent RSSFeedDialog）：網址與這個 feed 自己的更新間隔（秒，0＝用
    /// 全域設定）。同 `Session` 的 refreshIntervalChanged：下次更新時間依新舊間隔的差調整，
    /// 間隔變短時不會比現在晚。
    pub fn set_feed_options(&mut self, path: &str, url: &str, refresh_secs: u64, now: i64) -> Result<(), BackendError> {
        let url = url.trim();
        if url.is_empty() {
            return Err(BackendError::new("沒有輸入網址", "請輸入 RSS feed 的網址"));
        }
        let Some(session::Node::Feed(feed)) = self.session.node(path) else {
            return Err(BackendError::new("找不到這個 feed", "請重新選擇要設定的 feed"));
        };
        let uid = feed.uid.clone();
        let old_interval = self.interval_ms(feed);
        let url_changed = feed.url != url;
        self.session.set_feed_url(&uid, url).map_err(|e| BackendError::new(e, "請換一個網址"))?;
        if let Some(feed) = self.session.feed_mut(&uid) {
            feed.refresh_interval = refresh_secs;
        }
        let new_interval = self.session.feed(&uid).map(|f| self.interval_ms(f)).unwrap_or(old_interval);
        if let Some(next) = self.next_refresh.get_mut(&uid).filter(|t| **t != i64::MIN) {
            *next = (*next + new_interval - old_interval).max(now.min(*next));
        }
        if url_changed {
            self.forget_icon(&uid);
            self.next_refresh.insert(uid, i64::MIN); // 新網址馬上抓一次
        }
        self.save_tree()
    }

    /// 搬到另一個資料夾（qBittorrent 用拖放；這裡另外提供選單，鍵盤也能用）。回傳新路徑。
    pub fn move_to_folder(&mut self, path: &str, folder: &str) -> Result<String, BackendError> {
        let folder = folder.trim().trim_matches(session::SEPARATOR);
        if !folder.is_empty() && !self.session.is_folder(folder) {
            return Err(BackendError::new(
                format!("沒有「{folder}」這個資料夾"),
                "請從清單裡選一個資料夾，或先新增資料夾",
            ));
        }
        let dest = session::join_path(folder, session::relative_name(path));
        self.session.move_item(path, &dest).map_err(|e| BackendError::new(e, "請換一個資料夾"))?;
        self.save_tree()?;
        Ok(dest)
    }

    /// 搬到 `dest`（完整的新路徑，可以同時改名）。
    pub fn move_item(&mut self, path: &str, dest: &str) -> Result<(), BackendError> {
        self.session.move_item(path, dest).map_err(|e| BackendError::new(e, "請換一個名稱或資料夾"))?;
        self.save_tree()
    }

    /// 所有資料夾的路徑（依名稱）；根資料夾是空字串。
    pub fn folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = self
            .session
            .items()
            .filter(|(_, n)| matches!(n, session::Node::Folder))
            .map(|(p, _)| p.to_string())
            .collect();
        folders.retain(|p| !p.is_empty());
        folders.sort();
        folders
    }

    pub fn remove(&mut self, path: &str) -> Result<(), BackendError> {
        let removed = self.session.remove_item(path).map_err(|e| BackendError::new(e, "請重新選擇要刪除的項目"))?;
        for feed in removed {
            self.next_refresh.remove(&feed.uid);
            self.in_flight.remove(&feed.uid);
            self.forget_icon(&feed.uid);
        }
        self.save_tree()
    }

    pub fn mark_read(&mut self, path: &str) -> Result<(), BackendError> {
        if self.session.mark_read(path) {
            let uids: Vec<String> = self.session.feeds_under(path).map(|(_, f)| f.uid.clone()).collect();
            for uid in uids {
                self.save_feed(&uid)?;
            }
        }
        Ok(())
    }

    pub fn mark_article_read(&mut self, uid: &str, id: &str) -> Result<(), BackendError> {
        if self.session.mark_article_read(uid, id) {
            self.save_feed(uid)?;
        }
        Ok(())
    }

    /// 介面開發與截圖用的範例資料（mock 後端）。不會連網路。
    pub fn demo(now: i64) -> Rss {
        let (mut rss, _) = Rss::load(None);
        rss.settings.show_widget = true;
        let hour = 3_600_000;
        // （名稱, 網址, 標題, [(文章標題, 內容)]）
        type Sample = (&'static str, &'static str, &'static str, &'static [(&'static str, &'static str)]);
        let samples: [Sample; 3] = [
            (
                "Linux 發行版",
                "https://distro.example/rss",
                "Linux 發行版",
                &[
                    ("ubuntu-26.10-desktop-amd64.iso", "Ubuntu 26.10 正式版發布。"),
                    ("Fedora-Workstation-Live-x86_64-44", "Fedora 44 Workstation。"),
                    ("archlinux-2026.11.01-x86_64.iso", "Arch Linux 每月映像檔。"),
                ],
            ),
            (
                "開放電影",
                "https://films.example/atom",
                "開放電影",
                &[
                    ("Big.Buck.Bunny.2008.4K", "Blender 基金會的開放電影。"),
                    ("Sintel.2010.1080p", "<p>一位少女尋找她的小龍。</p>"),
                ],
            ),
            (
                "播客",
                "https://podcast.example/feed",
                "每週科技播客",
                &[("S03E12 開源授權入門", "本集談 GPL 與 Apache。")],
            ),
        ];
        let _ = rss.session.add_folder("影音");
        for (i, (name, url, title, articles)) in samples.iter().enumerate() {
            let folder = if i == 1 { "影音" } else { "" };
            let mut feed = Feed::new(format!("demo-{i}"), *url);
            feed.title = (*title).to_string();
            feed.articles = articles
                .iter()
                .enumerate()
                .map(|(j, (t, d))| session::Article {
                    id: format!("{url}#{j}"),
                    title: (*t).to_string(),
                    link: format!("{url}/{j}"),
                    torrent_url: format!("magnet:?xt=urn:btih:{:040x}&dn={t}", i * 16 + j),
                    description: (*d).to_string(),
                    author: "qbt-rs".into(),
                    date: now - (i as i64 * 5 + j as i64 + 1) * hour,
                    read: j > 0 && i == 0,
                })
                .collect();
            let _ = rss.session.add_feed(feed, &session::join_path(folder, name));
        }
        let mut films = Rule::new("開放電影（高畫質）");
        films.must_contain = "1080p|4K".into();
        films.must_not_contain = "cam".into();
        films.feed_urls = vec!["https://films.example/atom".into()];
        films.category = "影片".into();
        let mut podcast = Rule::new("播客新集數");
        podcast.enabled = false;
        podcast.smart_filter = true;
        podcast.episode_filter = "3x10-;".into();
        podcast.feed_urls = vec!["https://podcast.example/feed".into()];
        rss.rules = vec![films, podcast];
        if let Some(feed) = rss.session.feed_mut("demo-2") {
            feed.error = Some("連不上這個網站，請確認網址與網路連線".into());
        }
        rss
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 10_000_000_000;

    fn feed_xml(items: &[(&str, &str)]) -> Vec<u8> {
        let mut s = String::from("<rss><channel><title>番劇</title>");
        for (title, url) in items {
            s.push_str(&format!(
                "<item><title>{title}</title><link>{url}</link><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item>"
            ));
        }
        s.push_str("</channel></rss>");
        s.into_bytes()
    }

    #[test]
    fn scheduling_respects_settings_hosts_and_forced_refreshes() {
        let (mut rss, error) = Rss::load(None);
        assert!(error.is_none());
        let a = rss.add_feed("https://site.example/a", "").unwrap();
        let b = rss.add_feed("https://site.example/b", "").unwrap();

        // 定時抓取關閉：只有剛新增（要求立即更新）的 feed，而且同一網站要間隔 2 秒。
        let due = rss.due_feeds(NOW);
        assert_eq!(due.len(), 1);
        assert_eq!(rss.due_feeds(NOW + 1000).len(), 0, "同一個網站還不到 2 秒");
        assert_eq!(rss.due_feeds(NOW + 2000).len(), 1);
        assert!(rss.due_feeds(NOW + 3_600_000).is_empty(), "還在下載中");

        let (_, _) = rss.on_fetched(&a, Ok(feed_xml(&[])), NOW + 4000);
        let (_, _) = rss.on_fetched(&b, Ok(feed_xml(&[])), NOW + 4000);
        // 開啟定時抓取後，30 分鐘一次。
        rss.settings.processing_enabled = true;
        assert!(rss.due_feeds(NOW + 5000).is_empty());
        let first = rss.due_feeds(NOW + 30 * 60_000 + 1000);
        assert_eq!(first.len(), 1, "兩個都到期，但同一個網站一次一個");
        rss.request_refresh("");
        let second = rss.due_feeds(NOW + 30 * 60_000 + 5000);
        assert_eq!(second.len(), 1, "手動更新另一個（第一個還在下載中）");
        assert_ne!(first[0].0, second[0].0);
    }

    #[test]
    fn fetched_articles_feed_the_auto_downloader() {
        let (mut rss, _) = Rss::load(None);
        let uid = rss.add_feed("https://anime.example/rss", "").unwrap();
        let mut rule = Rule::new("新番");
        rule.must_contain = "S01E*".into();
        rule.feed_urls = vec!["https://anime.example/rss".into()];
        rule.category = "動畫".into();
        rss.set_rules(vec![rule]).unwrap();

        // 自動下載關閉：只更新文章。
        let xml = feed_xml(&[("Show S01E01", "magnet:?xt=urn:btih:1"), ("Other", "magnet:?xt=urn:btih:2")]);
        let (adds, _) = rss.on_fetched(&uid, Ok(xml), NOW);
        assert!(adds.is_empty());
        assert_eq!(rss.session.path_of(&uid), Some("番劇"), "名稱改成標題");
        assert_eq!(rss.unread_count(), 2);

        rss.settings.auto_download = true;
        let (adds, _) = rss.process_all_unread();
        assert_eq!(adds.len(), 1);
        assert_eq!(adds[0].url, "magnet:?xt=urn:btih:1");
        assert_eq!(adds[0].category, "動畫");
        assert_eq!(rss.unread_count(), 1, "接受的文章標為已讀");
        assert!(rss.rules[0].last_match.is_some());

        // 下載失敗：記下錯誤，下次再試。
        rss.request_refresh("");
        let _ = rss.due_feeds(NOW + 60_000);
        let (adds, _) =
            rss.on_fetched(&uid, Err(fetch::FetchError { message: "連不上".into(), detail: String::new() }), NOW);
        assert!(adds.is_empty());
        assert_eq!(rss.session.feed(&uid).unwrap().error.as_deref(), Some("連不上"));
    }

    #[test]
    fn tree_edits_are_saved() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-rss-ctl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let (mut rss, error) = Rss::load(Some(&dir));
            assert!(error.is_none());
            rss.add_folder("", "資料夾").unwrap();
            let uid = rss.add_feed("https://x.example/rss", "資料夾").unwrap();
            let path = rss.session.path_of(&uid).unwrap().to_string();
            rss.rename(&path, "我的訂閱").unwrap();
            assert!(rss.rename("資料夾\\我的訂閱", "a\\b").is_err());
            rss.settings.max_articles = 7;
            rss.save_settings().unwrap();
        }
        let (rss, _) = Rss::load(Some(&dir));
        assert!(rss.session.node("資料夾\\我的訂閱").is_some());
        assert_eq!(rss.settings.max_articles, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feed_options_move_and_icons() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-rss-opts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let (mut rss, _) = Rss::load(Some(&dir));
            rss.add_folder("", "新聞").unwrap();
            let uid = rss.add_feed("https://a.example/rss", "").unwrap();
            let other = rss.add_feed("https://b.example/rss", "").unwrap();
            let path = rss.session.path_of(&uid).unwrap().to_string();

            // 「Feed 選項」：同網址已經訂閱過 → 錯誤；改間隔與網址。
            assert!(rss.set_feed_options(&path, "https://b.example/rss", 0, NOW).is_err());
            rss.set_feed_options(&path, "https://a.example/new", 600, NOW).unwrap();
            let feed = rss.session.feed(&uid).unwrap();
            assert_eq!((feed.url.as_str(), feed.refresh_interval), ("https://a.example/new", 600));

            // 移到資料夾，再移回最上層；不存在的資料夾要說明。
            let path = rss.session.path_of(&uid).unwrap().to_string();
            let moved = rss.move_to_folder(&path, "新聞").unwrap();
            assert!(moved.starts_with("新聞\\"), "{moved}");
            assert!(rss.move_to_folder(&moved, "沒有").unwrap_err().what.contains("沒有"));
            assert_eq!(rss.folders(), vec!["新聞".to_string()]);

            // 圖示：只試一次；看得懂的才存檔。
            assert!(rss.wants_icon(&other).is_some());
            assert!(rss.wants_icon(&other).is_none(), "這次執行已經試過");
            rss.on_icon(&other, b"<html>404</html>");
            assert!(!rss.icons.contains_key(&other));
            let png = {
                let mut out = Vec::new();
                let mut e = png::Encoder::new(&mut out, 1, 1);
                e.set_color(png::ColorType::Rgba);
                e.write_header().unwrap().write_image_data(&[9, 9, 9, 255]).unwrap();
                out
            };
            rss.on_icon(&other, &png);
            assert!(rss.icons[&other].contains("#090909"));
        }
        // 重新啟動後從檔案讀回來。
        let (rss, _) = Rss::load(Some(&dir));
        assert_eq!(rss.icons.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
