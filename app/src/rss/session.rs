// qbt-rs — RSS 的資料夾、feed 與文章
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent src/base/rss 的 rss_session.cpp、rss_feed.cpp、rss_folder.cpp、rss_item.cpp、
// rss_article.cpp（2026-11-17 版）：
//   Copyright (C) 2015-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2010  Christophe Dumez <chris@qbittorrent.org>
//   Copyright (C) 2010  Arnaud Demaiziere <arnaud@qbittorrent.org>
//   GNU General Public License version 2 or later.
//
// 項目用路徑識別，路徑以反斜線分隔（`Item::PathSeparator`），根資料夾是空字串。
// feed 的名稱就是路徑的最後一段；新增時名稱是網址，第一次抓到標題後自動改名
// （`Session::handleFeedTitleChanged`）。文章依日期由新到舊排列，每個 feed 最多保留 N 篇。

use std::collections::BTreeMap;

use super::parser::{ParsedArticle, ParsingResult};

pub const SEPARATOR: char = '\\';

/// 一篇文章。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Article {
    pub id: String,
    pub title: String,
    pub link: String,
    pub torrent_url: String,
    pub description: String,
    pub author: String,
    /// Unix 毫秒。
    pub date: i64,
    pub read: bool,
}

impl Article {
    fn from_parsed(a: ParsedArticle, date: i64) -> Self {
        Article {
            id: a.id,
            title: a.title,
            link: a.link,
            torrent_url: a.torrent_url,
            description: a.description,
            author: a.author,
            date,
            read: false,
        }
    }
}

/// 一個訂閱。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feed {
    pub uid: String,
    pub url: String,
    pub title: String,
    pub last_build_date: String,
    /// 個別的更新間隔（秒）；0 表示用全域設定。
    pub refresh_interval: u64,
    /// 由新到舊。
    pub articles: Vec<Article>,
    /// 正在下載或解析。
    pub loading: bool,
    /// 上次更新失敗的原因。
    pub error: Option<String>,
}

impl Feed {
    pub fn new(uid: impl Into<String>, url: impl Into<String>) -> Self {
        Feed {
            uid: uid.into(),
            url: url.into(),
            title: String::new(),
            last_build_date: String::new(),
            refresh_interval: 0,
            articles: Vec::new(),
            loading: false,
            error: None,
        }
    }

    pub fn unread_count(&self) -> usize {
        self.articles.iter().filter(|a| !a.read).count()
    }

    pub fn article(&self, id: &str) -> Option<&Article> {
        self.articles.iter().find(|a| a.id == id)
    }

    /// 加入一篇新文章，放在依日期排序的位置（`Feed::addArticle`）。超過上限時移除最舊的。
    fn add_article(&mut self, article: Article, max_articles: usize) -> bool {
        // 第一個「日期不比它新」的位置。
        let pos = self.articles.partition_point(|a| a.date > article.date);
        if pos >= max_articles {
            return false;
        }
        self.articles.insert(pos, article);
        self.articles.truncate(max_articles);
        true
    }

    /// 合併新抓到的文章（`Feed::updateArticles`），回傳真的加進來的文章識別碼。
    /// `loaded` 的順序同解析器的輸出（文件順序反過來）。
    pub fn update_articles(&mut self, loaded: Vec<ParsedArticle>, max_articles: usize, now: i64) -> Vec<String> {
        if loaded.is_empty() {
            return Vec::new();
        }
        // 沒有日期的文章：用前一篇已知文章的時間減 1 毫秒，一開始用目前時間。
        let mut dummy_date = now;
        let mut fresh = Vec::new();
        for article in loaded {
            if let Some(existing) = self.article(&article.id) {
                dummy_date = existing.date - 1;
                continue;
            }
            let date = article.date.unwrap_or(dummy_date);
            fresh.push(Article::from_parsed(article, date));
        }
        if fresh.is_empty() {
            return Vec::new();
        }

        // 和既有文章一起依日期由新到舊排序，只留前 N 篇，再從舊的開始加入。
        let mut order: Vec<(i64, Option<usize>)> = self.articles.iter().map(|a| (a.date, None)).collect();
        order.extend(fresh.iter().enumerate().map(|(i, a)| (a.date, Some(i))));
        order.sort_by_key(|(date, _)| std::cmp::Reverse(*date));
        order.truncate(max_articles);

        let mut slots: Vec<Option<Article>> = fresh.into_iter().map(Some).collect();
        let mut added = Vec::new();
        for (_, index) in order.into_iter().rev() {
            if let Some(article) = index.and_then(|i| slots[i].take()) {
                let id = article.id.clone();
                if self.add_article(article, max_articles) {
                    added.push(id);
                }
            }
        }
        added
    }
}

/// 樹裡的一個項目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Folder,
    Feed(Feed),
}

/// 一次更新的結果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateOutcome {
    /// 新加入的文章識別碼。
    pub new_articles: Vec<String>,
    /// feed 依新標題改名後的路徑。
    pub renamed_to: Option<String>,
}

/// 所有資料夾與 feed。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// 路徑 → 項目（不含根資料夾）。BTreeMap 讓同一層的項目依名稱排序。
    items: BTreeMap<String, Node>,
}

// ───────────────────────────── 路徑 ─────────────────────────────

/// `Item::isValidPath`：不是空字串，每一段都不是空的。
pub fn is_valid_path(path: &str) -> bool {
    !path.is_empty() && path.split(SEPARATOR).all(|part| !part.is_empty())
}

pub fn parent_path(path: &str) -> &str {
    path.rfind(SEPARATOR).map_or("", |i| &path[..i])
}

pub fn relative_name(path: &str) -> &str {
    path.rfind(SEPARATOR).map_or(path, |i| &path[i + 1..])
}

pub fn join_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}{SEPARATOR}{name}")
    }
}

/// `child` 是 `ancestor` 本身或在它底下嗎（根資料夾包含一切）。
pub fn is_within(child: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || child == ancestor
        || child.strip_prefix(ancestor).is_some_and(|rest| rest.starts_with(SEPARATOR))
}

impl Session {
    pub fn new() -> Self {
        Session::default()
    }

    pub fn node(&self, path: &str) -> Option<&Node> {
        self.items.get(path)
    }

    pub fn is_folder(&self, path: &str) -> bool {
        path.is_empty() || matches!(self.items.get(path), Some(Node::Folder))
    }

    /// 所有項目（依路徑排序）。
    pub fn items(&self) -> impl Iterator<Item = (&str, &Node)> {
        self.items.iter().map(|(p, n)| (p.as_str(), n))
    }

    /// 直接在 `folder` 底下的項目，依名稱排序。
    pub fn children(&self, folder: &str) -> Vec<(&str, &Node)> {
        let mut list: Vec<(&str, &Node)> = self.items().filter(|(path, _)| parent_path(path) == folder).collect();
        // 同 qBittorrent 的列表：依顯示的名稱排序（不分大小寫比較，名稱相同時再比原字串）。
        list.sort_by(|a, b| {
            let (na, nb) = (relative_name(a.0), relative_name(b.0));
            na.to_lowercase().cmp(&nb.to_lowercase()).then(na.cmp(nb))
        });
        list
    }

    /// 整棵樹依顯示順序攤平：（路徑, 深度）。每一層依名稱排序，資料夾的內容接在資料夾後面。
    pub fn tree_order(&self) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        let mut stack: Vec<(String, usize)> =
            self.children("").into_iter().rev().map(|(p, _)| (p.to_string(), 0)).collect();
        while let Some((path, depth)) = stack.pop() {
            if self.is_folder(&path) {
                for (child, _) in self.children(&path).into_iter().rev() {
                    stack.push((child.to_string(), depth + 1));
                }
            }
            out.push((path, depth));
        }
        out
    }

    pub fn feeds(&self) -> impl Iterator<Item = (&str, &Feed)> {
        self.items().filter_map(|(path, node)| match node {
            Node::Feed(feed) => Some((path, feed)),
            Node::Folder => None,
        })
    }

    /// `path` 本身或底下的所有 feed。
    pub fn feeds_under<'a>(&'a self, path: &'a str) -> impl Iterator<Item = (&'a str, &'a Feed)> + 'a {
        self.feeds().filter(move |(p, _)| is_within(p, path))
    }

    pub fn feed(&self, uid: &str) -> Option<&Feed> {
        self.feeds().map(|(_, f)| f).find(|f| f.uid == uid)
    }

    pub fn feed_mut(&mut self, uid: &str) -> Option<&mut Feed> {
        self.items.values_mut().find_map(|node| match node {
            Node::Feed(feed) if feed.uid == uid => Some(feed),
            _ => None,
        })
    }

    pub fn path_of(&self, uid: &str) -> Option<&str> {
        self.feeds().find(|(_, f)| f.uid == uid).map(|(p, _)| p)
    }

    pub fn feed_by_url(&self, url: &str) -> Option<&Feed> {
        self.feeds().map(|(_, f)| f).find(|f| f.url == url)
    }

    pub fn unread_count(&self, path: &str) -> usize {
        self.feeds_under(path).map(|(_, f)| f.unread_count()).sum()
    }

    /// `path` 底下的文章：依資料夾裡的順序把各 feed 的文章接起來（`Folder::articles`，不重新排序）。
    pub fn articles_under<'a>(&'a self, path: &'a str) -> Vec<(&'a Feed, &'a Article)> {
        self.feeds_under(path).flat_map(|(_, f)| f.articles.iter().map(move |a| (f, a))).collect()
    }

    // ───────────────────────────── 修改 ─────────────────────────────

    /// `Session::prepareItemDest`：路徑有效、還沒被用掉、上一層資料夾存在。
    fn check_destination(&self, path: &str) -> Result<(), String> {
        if !is_valid_path(path) {
            return Err(format!("名稱「{path}」不能是空的，也不能有空的資料夾層級"));
        }
        if self.items.contains_key(path) {
            return Err(format!("已經有同名的項目：「{}」", relative_name(path)));
        }
        if !self.is_folder(parent_path(path)) {
            return Err(format!("找不到資料夾「{}」", parent_path(path)));
        }
        Ok(())
    }

    pub fn add_folder(&mut self, path: &str) -> Result<(), String> {
        self.check_destination(path)?;
        self.items.insert(path.to_string(), Node::Folder);
        Ok(())
    }

    pub fn add_feed(&mut self, feed: Feed, path: &str) -> Result<(), String> {
        if self.feed_by_url(&feed.url).is_some() {
            return Err(format!("已經訂閱過這個網址：{}", feed.url));
        }
        self.check_destination(path)?;
        self.items.insert(path.to_string(), Node::Feed(feed));
        Ok(())
    }

    /// 移除項目；資料夾連同底下的項目一起移除。回傳移除的 feed。
    pub fn remove_item(&mut self, path: &str) -> Result<Vec<Feed>, String> {
        if path.is_empty() {
            return Err("不能刪除根資料夾".into());
        }
        if !self.items.contains_key(path) {
            return Err(format!("找不到「{path}」"));
        }
        let doomed: Vec<String> = self.items.keys().filter(|p| is_within(p, path)).cloned().collect();
        let mut removed = Vec::new();
        for p in doomed {
            if let Some(Node::Feed(feed)) = self.items.remove(&p) {
                removed.push(feed);
            }
        }
        Ok(removed)
    }

    /// 搬移或改名（`Session::moveItem`）；資料夾底下的項目跟著搬。
    pub fn move_item(&mut self, path: &str, dest: &str) -> Result<(), String> {
        if path.is_empty() {
            return Err("不能搬移根資料夾".into());
        }
        if path == dest {
            return Ok(());
        }
        let Some(node) = self.items.get(path) else {
            return Err(format!("找不到「{path}」"));
        };
        if matches!(node, Node::Folder) && is_within(dest, path) {
            return Err("不能把資料夾搬到它自己或它的子資料夾裡".into());
        }
        self.check_destination(dest)?;
        let moving: Vec<String> = self.items.keys().filter(|p| is_within(p, path)).cloned().collect();
        for old in moving {
            if let Some(node) = self.items.remove(&old) {
                let new = format!("{dest}{}", &old[path.len()..]);
                self.items.insert(new, node);
            }
        }
        Ok(())
    }

    /// 改 feed 的網址（`Session::setFeedURL`）。名稱還是舊網址時，跟著改成新網址。
    pub fn set_feed_url(&mut self, uid: &str, url: &str) -> Result<(), String> {
        let Some(path) = self.path_of(uid).map(str::to_string) else {
            return Err("找不到這個 feed".into());
        };
        let old_url = self.feed(uid).map(|f| f.url.clone()).unwrap_or_default();
        if old_url == url {
            return Ok(());
        }
        if self.feed_by_url(url).is_some() {
            return Err(format!("已經訂閱過這個網址：{url}"));
        }
        if let Some(feed) = self.feed_mut(uid) {
            feed.url = url.to_string();
            feed.last_build_date.clear();
        }
        if relative_name(&path) == old_url {
            let _ = self.move_item(&path, &join_path(parent_path(&path), url));
        }
        Ok(())
    }

    /// 把 `path` 底下的文章全部標為已讀。回傳是否有變動。
    pub fn mark_read(&mut self, path: &str) -> bool {
        let mut changed = false;
        for (p, node) in self.items.iter_mut() {
            if let Node::Feed(feed) = node {
                if is_within(p, path) {
                    for article in feed.articles.iter_mut().filter(|a| !a.read) {
                        article.read = true;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn mark_article_read(&mut self, uid: &str, id: &str) -> bool {
        let Some(article) = self.feed_mut(uid).and_then(|f| f.articles.iter_mut().find(|a| a.id == id)) else {
            return false;
        };
        let changed = !article.read;
        article.read = true;
        changed
    }

    /// 每個 feed 最多保留的文章數改變了（`Feed::handleMaxArticlesPerFeedChanged`）。
    pub fn trim_articles(&mut self, max_articles: usize) {
        for node in self.items.values_mut() {
            if let Node::Feed(feed) = node {
                feed.articles.truncate(max_articles);
            }
        }
    }

    /// 套用一次解析結果（`Feed::handleParsingFinished`）。
    pub fn apply_result(&mut self, uid: &str, result: ParsingResult, max_articles: usize, now: i64) -> UpdateOutcome {
        let mut outcome = UpdateOutcome::default();
        let Some(path) = self.path_of(uid).map(str::to_string) else {
            return outcome;
        };
        let mut new_title = None;
        if let Some(feed) = self.feed_mut(uid) {
            feed.error = result.error.clone();
            if !result.title.is_empty() && feed.title != result.title {
                feed.title = result.title.clone();
                new_title = Some((feed.url.clone(), result.title.clone()));
            }
            if !result.last_build_date.is_empty() {
                feed.last_build_date = result.last_build_date.clone();
            }
            outcome.new_articles = feed.update_articles(result.articles, max_articles, now);
            feed.loading = false;
        }
        // 名稱還是網址時，換成剛抓到的標題（`Session::handleFeedTitleChanged`）。改不了就維持原名。
        if let Some((url, title)) = new_title {
            if relative_name(&path) == url {
                let dest = join_path(parent_path(&path), &title);
                if self.move_item(&path, &dest).is_ok() {
                    outcome.renamed_to = Some(dest);
                }
            }
        }
        outcome
    }

    /// 下載失敗（`Feed::handleDownloadFinished` 的失敗分支）。
    pub fn fail(&mut self, uid: &str, error: String) {
        if let Some(feed) = self.feed_mut(uid) {
            feed.loading = false;
            feed.error = Some(error);
        }
    }

    /// 載入時直接放進去，不檢查（資料來自自己的資料庫）。
    pub fn insert_loaded(&mut self, path: String, node: Node) {
        self.items.insert(path, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;

    fn parsed(id: &str, date: Option<i64>) -> ParsedArticle {
        ParsedArticle { id: id.into(), title: id.into(), date, ..Default::default() }
    }

    fn ids(feed: &Feed) -> Vec<&str> {
        feed.articles.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn paths() {
        assert!(is_valid_path("a\\b"));
        assert!(!is_valid_path(""));
        assert!(!is_valid_path("a\\\\b"));
        assert!(!is_valid_path("a\\"));
        assert_eq!(parent_path("a\\b\\c"), "a\\b");
        assert_eq!(parent_path("a"), "");
        assert_eq!(relative_name("a\\b"), "b");
        assert_eq!(join_path("", "x"), "x");
        assert!(is_within("a\\b", "a"));
        assert!(!is_within("ab", "a"));
        assert!(is_within("anything", ""));
    }

    #[test]
    fn articles_are_kept_newest_first_up_to_the_limit() {
        let mut feed = Feed::new("u", "https://f");
        // 解析器的順序是文件順序反過來：最舊的在前面。
        let added =
            feed.update_articles(vec![parsed("a", Some(10)), parsed("c", Some(30)), parsed("b", Some(20))], 2, NOW);
        assert_eq!(ids(&feed), ["c", "b"], "只留最新的 2 篇");
        assert_eq!(added.len(), 2);

        let added = feed.update_articles(vec![parsed("c", Some(30)), parsed("d", Some(40))], 2, NOW);
        assert_eq!(added, ["d"]);
        assert_eq!(ids(&feed), ["d", "c"]);
        assert!(feed.update_articles(vec![parsed("old", Some(1))], 2, NOW).is_empty(), "比保留的都舊");
    }

    #[test]
    fn articles_without_dates_follow_their_neighbours() {
        let mut feed = Feed::new("u", "https://f");
        feed.update_articles(vec![parsed("known", Some(500))], 50, NOW);
        // 「known」之後（文件裡更新的位置）沒有日期的文章，用 known 的時間減 1 毫秒。
        feed.update_articles(vec![parsed("known", Some(500)), parsed("x", None)], 50, NOW);
        assert_eq!(feed.article("x").unwrap().date, 499);
        feed.update_articles(vec![parsed("y", None)], 50, NOW);
        assert_eq!(feed.article("y").unwrap().date, NOW, "前面沒有已知文章時用目前時間");
    }

    #[test]
    fn tree_operations() {
        let mut s = Session::new();
        s.add_folder("影集").unwrap();
        s.add_feed(Feed::new("1", "https://a"), "影集\\https://a").unwrap();
        s.add_feed(Feed::new("2", "https://b"), "https://b").unwrap();
        assert!(s.add_feed(Feed::new("3", "https://a"), "x").is_err(), "同一個網址");
        assert!(s.add_folder("沒有\\上層").is_err());
        assert!(s.add_folder("影集").is_err());

        let names: Vec<_> = s.children("").into_iter().map(|(p, _)| p).collect();
        assert_eq!(names, ["https://b", "影集"]);
        let order = s.tree_order();
        assert_eq!(order, [("https://b".to_string(), 0), ("影集".to_string(), 0), ("影集\\https://a".to_string(), 1)]);

        assert!(s.move_item("影集", "影集\\子").is_err(), "不能搬進自己");
        s.move_item("影集", "動畫").unwrap();
        assert_eq!(s.path_of("1"), Some("動畫\\https://a"), "底下的 feed 跟著搬");

        // 抓到標題後，名稱還是網址的 feed 會自動改名。
        let result =
            ParsingResult { title: "動畫新番".into(), articles: vec![parsed("e1", Some(5))], ..Default::default() };
        let outcome = s.apply_result("1", result, 50, NOW);
        assert_eq!(outcome.renamed_to.as_deref(), Some("動畫\\動畫新番"));
        assert_eq!(outcome.new_articles, ["e1"]);
        assert_eq!(s.unread_count(""), 1);
        assert_eq!(s.unread_count("動畫"), 1);
        assert_eq!(s.unread_count("https://b"), 0);

        assert!(s.mark_article_read("1", "e1"));
        assert!(!s.mark_article_read("1", "e1"));
        assert_eq!(s.unread_count(""), 0);

        let removed = s.remove_item("動畫").unwrap();
        assert_eq!(removed.len(), 1);
        assert!(s.feed("1").is_none());
        assert!(s.remove_item("").is_err());
    }

    #[test]
    fn changing_the_url_renames_feeds_still_named_after_it() {
        let mut s = Session::new();
        s.add_feed(Feed::new("1", "https://old"), "https://old").unwrap();
        s.set_feed_url("1", "https://new").unwrap();
        assert_eq!(s.path_of("1"), Some("https://new"));
        s.add_feed(Feed::new("2", "https://x"), "我的名稱").unwrap();
        s.set_feed_url("2", "https://y").unwrap();
        assert_eq!(s.path_of("2"), Some("我的名稱"), "自己取的名稱不改");
        assert!(s.set_feed_url("2", "https://new").is_err());
    }
}
