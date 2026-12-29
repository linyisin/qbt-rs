// qbt-rs — RSS 資料存放（SQLite）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// qBittorrent 把 feed 清單存成 feeds.json、每個 feed 的文章各一個 JSON 檔、規則存成 download_rules.json。
// 這裡改存在資料資料夾的 rss.sqlite（和 torrent 的 metadata 分開，mock 模式也能用），內容相同：
// 資料夾與 feed 的樹、每個 feed 的文章（含已讀狀態）、自動下載規則、RSS 設定。

use std::path::Path;
use std::str::FromStr;

use rusqlite::{params, Connection, OptionalExtension};

use super::rule::{Rule, DEFAULT_SMART_FILTERS};
use super::session::{Article, Feed, Node, Session};
use crate::backend::BackendError;

const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS items (
    path TEXT PRIMARY KEY,
    uid TEXT,               -- NULL：資料夾
    url TEXT,
    title TEXT NOT NULL DEFAULT '',
    last_build_date TEXT NOT NULL DEFAULT '',
    refresh_interval INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS articles (
    feed_uid TEXT NOT NULL,
    id TEXT NOT NULL,
    title TEXT NOT NULL,
    link TEXT NOT NULL,
    torrent_url TEXT NOT NULL,
    description TEXT NOT NULL,
    author TEXT NOT NULL,
    date INTEGER NOT NULL,
    read INTEGER NOT NULL,
    PRIMARY KEY (feed_uid, id)
);
CREATE TABLE IF NOT EXISTS rules (
    name TEXT PRIMARY KEY,
    enabled INTEGER NOT NULL,
    priority INTEGER NOT NULL,
    use_regex INTEGER NOT NULL,
    must_contain TEXT NOT NULL,
    must_not_contain TEXT NOT NULL,
    episode_filter TEXT NOT NULL,
    smart_filter INTEGER NOT NULL,
    feed_urls TEXT NOT NULL,          -- 一行一個
    ignore_days INTEGER NOT NULL,
    last_match INTEGER,
    previously_matched TEXT NOT NULL, -- 一行一個
    save_path TEXT NOT NULL,
    category TEXT NOT NULL,
    add_stopped INTEGER               -- NULL：照全域設定
);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// RSS 的設定。預設值同 qBittorrent（`RSS::Session` 與 `RSS::AutoDownloader` 的設定鍵）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RssSettings {
    /// 主視窗顯示 RSS 分頁（「檢視 → RSS 閱讀器」，`Preferences::isRSSWidgetEnabled`，預設關閉）。
    pub show_widget: bool,
    /// 定時抓取 feed（`RSS/Session/EnableProcessing`，預設關閉）。
    pub processing_enabled: bool,
    /// 更新間隔，分鐘（`RSS/Session/RefreshInterval`，預設 30）。
    pub refresh_interval_min: u32,
    /// 同一個網站兩次抓取之間至少間隔幾秒（`RSS/Session/FetchDelay`，預設 2）。
    pub fetch_delay_secs: u32,
    /// 每個 feed 最多保留幾篇文章（`RSS/Session/MaxArticlesPerFeed`，預設 50）。
    pub max_articles: u32,
    /// 自動下載（`RSS/AutoDownloader/EnableProcessing`，預設關閉）。
    pub auto_download: bool,
    /// 智慧集數篩選：已下載的集數遇到 REPACK／PROPER 時再下載（`RSS/AutoDownloader/DownloadRepacks`，預設開啟）。
    pub download_repacks: bool,
    /// 智慧集數篩選的樣式（`RSS/AutoDownloader/SmartEpisodeFilter`）。
    pub smart_filters: Vec<String>,
}

impl Default for RssSettings {
    fn default() -> Self {
        RssSettings {
            show_widget: false,
            processing_enabled: false,
            refresh_interval_min: 30,
            fetch_delay_secs: 2,
            max_articles: 50,
            auto_download: false,
            download_repacks: true,
            smart_filters: DEFAULT_SMART_FILTERS.iter().map(std::string::ToString::to_string).collect(),
        }
    }
}

pub struct RssStore {
    conn: Connection,
}

fn db_error(error: rusqlite::Error) -> BackendError {
    BackendError::new("無法讀寫 RSS 的資料庫", "請確認資料夾可以寫入、磁碟還有空間，再重新啟動 qbt-rs")
        .with_detail(error.to_string())
}

type Result<T> = std::result::Result<T, BackendError>;

fn lines(list: &[String]) -> String {
    list.join("\n")
}

fn split_lines(text: &str) -> Vec<String> {
    text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()
}

impl RssStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                BackendError::new(
                    format!("無法建立資料夾「{}」", parent.display()),
                    "請確認有寫入權限，或用 --data-dir 指定其他資料夾",
                )
                .with_detail(e.to_string())
            })?;
        }
        Self::init(Connection::open(path).map_err(db_error)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db_error)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;").map_err(db_error)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db_error)?;
        if version > SCHEMA_VERSION {
            return Err(BackendError::new(
                "RSS 資料庫是較新版本的 qbt-rs 建立的",
                "請改用新版的 qbt-rs，或用 --data-dir 指定其他資料夾",
            ));
        }
        conn.execute_batch(SCHEMA).map_err(db_error)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(db_error)?;
        Ok(RssStore { conn })
    }

    // ───────────────────────────── 讀取 ─────────────────────────────

    pub fn load_session(&self) -> Result<Session> {
        let mut session = Session::new();
        let mut stmt = self
            .conn
            .prepare("SELECT path, uid, url, title, last_build_date, refresh_interval FROM items ORDER BY path")
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (path, uid, url, title, last_build_date, refresh_interval) = row.map_err(db_error)?;
            let node = match uid {
                None => Node::Folder,
                Some(uid) => {
                    let mut feed = Feed::new(uid, url.unwrap_or_default());
                    feed.title = title;
                    feed.last_build_date = last_build_date;
                    feed.refresh_interval = refresh_interval.max(0) as u64;
                    feed.articles = self.load_articles(&feed.uid)?;
                    Node::Feed(feed)
                }
            };
            session.insert_loaded(path, node);
        }
        Ok(session)
    }

    fn load_articles(&self, uid: &str) -> Result<Vec<Article>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, title, link, torrent_url, description, author, date, read FROM articles
                 WHERE feed_uid = ?1 ORDER BY date DESC",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map(params![uid], |r| {
                Ok(Article {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    link: r.get(2)?,
                    torrent_url: r.get(3)?,
                    description: r.get(4)?,
                    author: r.get(5)?,
                    date: r.get(6)?,
                    read: r.get::<_, i64>(7)? != 0,
                })
            })
            .map_err(db_error)?;
        rows.collect::<std::result::Result<_, _>>().map_err(db_error)
    }

    pub fn load_rules(&self) -> Result<Vec<Rule>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT name, enabled, priority, use_regex, must_contain, must_not_contain, episode_filter,
                        smart_filter, feed_urls, ignore_days, last_match, previously_matched, save_path,
                        category, add_stopped FROM rules ORDER BY priority, name",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(Rule {
                    name: r.get(0)?,
                    enabled: r.get::<_, i64>(1)? != 0,
                    priority: r.get(2)?,
                    use_regex: r.get::<_, i64>(3)? != 0,
                    must_contain: r.get(4)?,
                    must_not_contain: r.get(5)?,
                    episode_filter: r.get(6)?,
                    smart_filter: r.get::<_, i64>(7)? != 0,
                    feed_urls: split_lines(&r.get::<_, String>(8)?),
                    ignore_days: r.get(9)?,
                    last_match: r.get(10)?,
                    previously_matched: split_lines(&r.get::<_, String>(11)?),
                    save_path: r.get(12)?,
                    category: r.get(13)?,
                    add_stopped: r.get::<_, Option<i64>>(14)?.map(|v| v != 0),
                })
            })
            .map_err(db_error)?;
        rows.collect::<std::result::Result<_, _>>().map_err(db_error)
    }

    fn setting<T: FromStr>(&self, key: &str) -> Option<T> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .and_then(|v| v.parse().ok())
    }

    pub fn load_settings(&self) -> RssSettings {
        let d = RssSettings::default();
        RssSettings {
            show_widget: self.setting("show_widget").unwrap_or(d.show_widget),
            processing_enabled: self.setting("processing_enabled").unwrap_or(d.processing_enabled),
            refresh_interval_min: self.setting("refresh_interval_min").unwrap_or(d.refresh_interval_min),
            fetch_delay_secs: self.setting("fetch_delay_secs").unwrap_or(d.fetch_delay_secs),
            max_articles: self.setting("max_articles").unwrap_or(d.max_articles),
            auto_download: self.setting("auto_download").unwrap_or(d.auto_download),
            download_repacks: self.setting("download_repacks").unwrap_or(d.download_repacks),
            smart_filters: self
                .setting::<String>("smart_filters")
                .map(|s| split_lines(&s))
                .filter(|l| !l.is_empty())
                .unwrap_or(d.smart_filters),
        }
    }

    // ───────────────────────────── 寫入 ─────────────────────────────

    /// 重寫資料夾與 feed 的樹（不含文章）。項目數量不多，整個重寫最簡單也不會漏。
    pub fn save_tree(&mut self, session: &Session) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM items", []).map_err(db_error)?;
        for (path, node) in session.items() {
            match node {
                Node::Folder => {
                    tx.execute("INSERT INTO items (path) VALUES (?1)", params![path]).map_err(db_error)?;
                }
                Node::Feed(f) => {
                    tx.execute(
                        "INSERT INTO items (path, uid, url, title, last_build_date, refresh_interval)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![path, f.uid, f.url, f.title, f.last_build_date, f.refresh_interval as i64],
                    )
                    .map_err(db_error)?;
                }
            }
        }
        // 已經不存在的 feed 的文章一起清掉。
        tx.execute("DELETE FROM articles WHERE feed_uid NOT IN (SELECT uid FROM items WHERE uid IS NOT NULL)", [])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    /// 重寫一個 feed 的文章（最多幾十篇）。
    pub fn save_articles(&mut self, feed: &Feed) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM articles WHERE feed_uid = ?1", params![feed.uid]).map_err(db_error)?;
        for a in &feed.articles {
            tx.execute(
                "INSERT OR REPLACE INTO articles (feed_uid, id, title, link, torrent_url, description, author, date, read)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![feed.uid, a.id, a.title, a.link, a.torrent_url, a.description, a.author, a.date, a.read as i64],
            )
            .map_err(db_error)?;
        }
        // 標題與 lastBuildDate 也跟著文章一起變。
        tx.execute(
            "UPDATE items SET title = ?2, last_build_date = ?3 WHERE uid = ?1",
            params![feed.uid, feed.title, feed.last_build_date],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn save_rules(&mut self, rules: &[Rule]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM rules", []).map_err(db_error)?;
        for r in rules {
            tx.execute(
                "INSERT INTO rules (name, enabled, priority, use_regex, must_contain, must_not_contain, episode_filter,
                                    smart_filter, feed_urls, ignore_days, last_match, previously_matched, save_path,
                                    category, add_stopped)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                params![
                    r.name,
                    r.enabled as i64,
                    r.priority,
                    r.use_regex as i64,
                    r.must_contain,
                    r.must_not_contain,
                    r.episode_filter,
                    r.smart_filter as i64,
                    lines(&r.feed_urls),
                    r.ignore_days,
                    r.last_match,
                    lines(&r.previously_matched),
                    r.save_path,
                    r.category,
                    r.add_stopped.map(|v| v as i64),
                ],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    pub fn save_settings(&mut self, s: &RssSettings) -> Result<()> {
        let pairs: [(&str, String); 8] = [
            ("show_widget", s.show_widget.to_string()),
            ("processing_enabled", s.processing_enabled.to_string()),
            ("refresh_interval_min", s.refresh_interval_min.to_string()),
            ("fetch_delay_secs", s.fetch_delay_secs.to_string()),
            ("max_articles", s.max_articles.to_string()),
            ("auto_download", s.auto_download.to_string()),
            ("download_repacks", s.download_repacks.to_string()),
            ("smart_filters", lines(&s.smart_filters)),
        ];
        let tx = self.conn.transaction().map_err(db_error)?;
        for (key, value) in pairs {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_round_trips() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-rss-store-{}", std::process::id()));
        let path = dir.join("rss.sqlite");
        let _ = std::fs::remove_file(&path);

        let mut session = Session::new();
        session.add_folder("影集").unwrap();
        let mut feed = Feed::new("uid-1", "https://example.com/rss");
        feed.title = "範例".into();
        feed.refresh_interval = 600;
        feed.articles = vec![Article {
            id: "a".into(),
            title: "第一集".into(),
            link: "https://example.com/1".into(),
            torrent_url: "magnet:?xt=urn:btih:abc".into(),
            description: "<p>說明</p>".into(),
            author: "某人".into(),
            date: 1234,
            read: true,
        }];
        session.add_feed(feed.clone(), "影集\\範例").unwrap();

        let mut rule = Rule::new("規則");
        rule.feed_urls = vec!["https://example.com/rss".into(), "https://b".into()];
        rule.previously_matched = vec!["1x1".into()];
        rule.last_match = Some(99);
        rule.add_stopped = Some(true);
        let settings = RssSettings { processing_enabled: true, max_articles: 10, ..Default::default() };

        {
            let mut store = RssStore::open(&path).unwrap();
            store.save_tree(&session).unwrap();
            store.save_articles(&feed).unwrap();
            store.save_rules(std::slice::from_ref(&rule)).unwrap();
            store.save_settings(&settings).unwrap();
        }
        let store = RssStore::open(&path).unwrap();
        assert_eq!(store.load_session().unwrap(), session);
        assert_eq!(store.load_rules().unwrap(), vec![rule]);
        assert_eq!(store.load_settings(), settings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removed_feeds_lose_their_articles() {
        let mut store = RssStore::open_in_memory().unwrap();
        let mut session = Session::new();
        let mut feed = Feed::new("u", "https://x");
        feed.articles.push(Article {
            id: "1".into(),
            title: String::new(),
            link: String::new(),
            torrent_url: String::new(),
            description: String::new(),
            author: String::new(),
            date: 0,
            read: false,
        });
        session.add_feed(feed.clone(), "x").unwrap();
        store.save_tree(&session).unwrap();
        store.save_articles(&feed).unwrap();
        session.remove_item("x").unwrap();
        store.save_tree(&session).unwrap();
        let count: i64 = store.conn.query_row("SELECT COUNT(*) FROM articles", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
    }
}
