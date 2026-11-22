// qbt-rs — App 層的 metadata（SQLite）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// librqbit 只管下載本身；qBittorrent 有、librqbit 沒有的「使用者資料」由這裡保存：
//   - 每個 torrent：顯示名稱（重新命名）、分類、標籤、新增／完成時間、累計啟用／做種時間
//   - 分類與標籤清單（含沒有任何 torrent 的）
//   - 設定（監聽埠、全域與替代速率限制等），用 key-value 存
// 以 info hash（40 字元小寫十六進位）當鍵，和引擎內部的編號無關，重新啟動後仍對得上。
//
// 寫入都是即時的小交易（使用者操作才寫），只有啟用時間是由後端定期批次寫回。

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::str::FromStr;

use rusqlite::{params, Connection, OptionalExtension};

use super::BackendError;

/// 目前的資料庫結構版本（`PRAGMA user_version`）。
const SCHEMA_VERSION: i64 = 4;

/// 第 1 版的結構。新資料庫也先建這一版，再依序套用 `MIGRATIONS`，兩條路徑結果一樣。
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS torrents (
    info_hash     TEXT PRIMARY KEY,
    name_override TEXT,
    category      TEXT NOT NULL DEFAULT '',
    added_on      INTEGER,
    completed_on  INTEGER,
    active_secs   INTEGER NOT NULL DEFAULT 0,
    seeding_secs  INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS torrent_tags (
    info_hash TEXT NOT NULL REFERENCES torrents(info_hash) ON DELETE CASCADE,
    tag       TEXT NOT NULL,
    PRIMARY KEY (info_hash, tag)
);
CREATE TABLE IF NOT EXISTS categories (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS tags (name TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

/// 升級步驟：`MIGRATIONS[i]` 把第 i+1 版升到第 i+2 版。
const MIGRATIONS: &[&str] = &[
    // 第 2 版：佇列（佇列位置、使用者停止、強制開始）。user_stopped 是 NULL 表示還不知道，
    // 第一次看到這個 torrent 時依引擎目前是否暫停來決定（從第 1 版升上來的資料）。
    "ALTER TABLE torrents ADD COLUMN queue_position INTEGER;
     ALTER TABLE torrents ADD COLUMN user_stopped INTEGER;
     ALTER TABLE torrents ADD COLUMN forced INTEGER NOT NULL DEFAULT 0;",
    // 第 3 版：檔案下載優先度（librqbit 不保存，由這裡記住、重新啟動後再設定一次）。
    // 以逗號分隔的數字，索引是檔案編號；NULL 表示全部「一般」。
    "ALTER TABLE torrents ADD COLUMN file_priorities TEXT;",
    // 第 4 版：個別速率限制（bytes/s，0 不限）與跨重新啟動的累計下載／上傳量。
    "ALTER TABLE torrents ADD COLUMN download_limit INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE torrents ADD COLUMN upload_limit INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE torrents ADD COLUMN total_downloaded INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE torrents ADD COLUMN total_uploaded INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE torrents ADD COLUMN web_seeds TEXT;",
];

/// 一個 torrent 的 App 層資料。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TorrentMeta {
    /// 使用者重新命名後的顯示名稱；`None` 表示用 torrent 本身的名稱。
    pub name_override: Option<String>,
    /// 分類；空字串表示未分類。
    pub category: String,
    pub tags: BTreeSet<String>,
    /// 新增時間（Unix 秒）。
    pub added_on: Option<i64>,
    /// 第一次下載完成的時間（Unix 秒）。
    pub completed_on: Option<i64>,
    /// 累計啟用（未停止）秒數，跨重新啟動累加。
    pub active_secs: u64,
    /// 累計做種秒數。
    pub seeding_secs: u64,
    /// 佇列位置（還沒下載完的才有）。
    pub queue_position: Option<u32>,
    /// 使用者按了「停止」；`None` 表示還不知道（從舊版資料升上來）。
    pub user_stopped: Option<bool>,
    /// 使用者按了「強制開始」。
    pub forced: bool,
    /// 每個檔案的下載優先度（0 不下載、1 一般、6 高、7 最高，同 libtorrent）；`None` 表示全部一般。
    pub file_priorities: Option<Vec<u8>>,
    /// 個別下載限速（bytes/s）；0 表示不限。
    pub download_limit: u64,
    /// 個別上傳限速（bytes/s）；0 表示不限。
    pub upload_limit: u64,
    /// 跨重新啟動的累計下載量（從 peer 和 web seed 收到的位元組）。
    pub total_downloaded: u64,
    /// 跨重新啟動的累計上傳量。
    pub total_uploaded: u64,
    /// 使用者改過的 HTTP 來源清單（一行一個網址）；`None` 表示用 torrent 檔裡的。
    pub web_seeds: Option<Vec<String>>,
}

/// 優先度存成「1,7,6」；格式不對的整筆當作沒有設定。
fn encode_priorities(priorities: &Option<Vec<u8>>) -> Option<String> {
    priorities.as_ref().map(|p| p.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
}

fn decode_priorities(text: Option<String>) -> Option<Vec<u8>> {
    let text = text?;
    if text.is_empty() {
        return Some(Vec::new());
    }
    text.split(',').map(|p| p.trim().parse::<u8>().ok()).collect()
}

/// [`MetadataStore::save_times`] 的一列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimesRow {
    pub hash: String,
    pub active_secs: u64,
    pub seeding_secs: u64,
    pub total_downloaded: u64,
    pub total_uploaded: u64,
}

impl TimesRow {
    pub fn of(hash: &str, meta: &TorrentMeta) -> TimesRow {
        TimesRow {
            hash: hash.to_string(),
            active_secs: meta.active_secs,
            seeding_secs: meta.seeding_secs,
            total_downloaded: meta.total_downloaded,
            total_uploaded: meta.total_uploaded,
        }
    }
}

/// SQLite 檔。
pub struct MetadataStore {
    conn: Connection,
}

fn db_error(error: rusqlite::Error) -> BackendError {
    BackendError::new("無法讀寫 qbt-rs 的資料庫", "請確認資料夾可以寫入、磁碟還有空間，再重新啟動 qbt-rs")
        .with_detail(error.to_string())
}

type Result<T> = std::result::Result<T, BackendError>;

impl MetadataStore {
    /// 開啟（或建立）資料庫檔。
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
        let conn = Connection::open(path).map_err(db_error)?;
        Self::init(conn)
    }

    /// 只在記憶體裡的資料庫（測試用）。
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory().map_err(db_error)?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;").map_err(db_error)?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(db_error)?;
        if version > SCHEMA_VERSION {
            return Err(BackendError::new(
                "資料庫是較新版本的 qbt-rs 建立的",
                "請改用新版的 qbt-rs，或用 --data-dir 指定其他資料夾",
            ));
        }
        conn.execute_batch(SCHEMA).map_err(db_error)?;
        for (index, migration) in MIGRATIONS.iter().enumerate() {
            let target = index as i64 + 2;
            if version.max(1) < target {
                let tx = conn.unchecked_transaction().map_err(db_error)?;
                tx.execute_batch(migration).map_err(db_error)?;
                tx.pragma_update(None, "user_version", target).map_err(db_error)?;
                tx.commit().map_err(db_error)?;
            }
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION).map_err(db_error)?;
        Ok(MetadataStore { conn })
    }

    // ───────────────────────────── torrent ─────────────────────────────

    /// 讀出所有 torrent 的資料。
    pub fn load_all(&self) -> Result<HashMap<String, TorrentMeta>> {
        let mut out: HashMap<String, TorrentMeta> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare(
                "SELECT info_hash, name_override, category, added_on, completed_on, active_secs, seeding_secs,
                        queue_position, user_stopped, forced, file_priorities,
                        download_limit, upload_limit, total_downloaded, total_uploaded, web_seeds
                 FROM torrents",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    TorrentMeta {
                        name_override: r.get(1)?,
                        category: r.get(2)?,
                        tags: BTreeSet::new(),
                        added_on: r.get(3)?,
                        completed_on: r.get(4)?,
                        active_secs: r.get::<_, i64>(5)?.max(0) as u64,
                        seeding_secs: r.get::<_, i64>(6)?.max(0) as u64,
                        queue_position: r.get::<_, Option<i64>>(7)?.map(|p| p.max(0) as u32),
                        user_stopped: r.get::<_, Option<bool>>(8)?,
                        forced: r.get(9)?,
                        file_priorities: decode_priorities(r.get(10)?),
                        download_limit: r.get::<_, i64>(11)?.max(0) as u64,
                        upload_limit: r.get::<_, i64>(12)?.max(0) as u64,
                        total_downloaded: r.get::<_, i64>(13)?.max(0) as u64,
                        total_uploaded: r.get::<_, i64>(14)?.max(0) as u64,
                        web_seeds: r
                            .get::<_, Option<String>>(15)?
                            .map(|text| text.lines().filter(|l| !l.is_empty()).map(str::to_string).collect()),
                    },
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (hash, meta) = row.map_err(db_error)?;
            out.insert(hash, meta);
        }
        let mut stmt = self.conn.prepare("SELECT info_hash, tag FROM torrent_tags").map_err(db_error)?;
        let tags = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(db_error)?;
        for row in tags {
            let (hash, tag) = row.map_err(db_error)?;
            if let Some(meta) = out.get_mut(&hash) {
                meta.tags.insert(tag);
            }
        }
        Ok(out)
    }

    /// 寫入（新增或覆蓋）一個 torrent 的全部資料。分類與標籤會順便加進清單。
    pub fn save(&mut self, info_hash: &str, meta: &TorrentMeta) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute(
            "INSERT INTO torrents (info_hash, name_override, category, added_on, completed_on, active_secs, seeding_secs,
                                   queue_position, user_stopped, forced, file_priorities,
                                   download_limit, upload_limit, total_downloaded, total_uploaded, web_seeds)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(info_hash) DO UPDATE SET
                name_override = excluded.name_override, category = excluded.category,
                added_on = excluded.added_on, completed_on = excluded.completed_on,
                active_secs = excluded.active_secs, seeding_secs = excluded.seeding_secs,
                queue_position = excluded.queue_position, user_stopped = excluded.user_stopped,
                forced = excluded.forced, file_priorities = excluded.file_priorities,
                download_limit = excluded.download_limit, upload_limit = excluded.upload_limit,
                total_downloaded = excluded.total_downloaded, total_uploaded = excluded.total_uploaded,
                web_seeds = excluded.web_seeds",
            params![
                info_hash,
                meta.name_override,
                meta.category,
                meta.added_on,
                meta.completed_on,
                meta.active_secs as i64,
                meta.seeding_secs as i64,
                meta.queue_position.map(i64::from),
                meta.user_stopped,
                meta.forced,
                encode_priorities(&meta.file_priorities),
                meta.download_limit.min(i64::MAX as u64) as i64,
                meta.upload_limit.min(i64::MAX as u64) as i64,
                meta.total_downloaded.min(i64::MAX as u64) as i64,
                meta.total_uploaded.min(i64::MAX as u64) as i64,
                meta.web_seeds.as_ref().map(|list| list.join("\n"))
            ],
        )
        .map_err(db_error)?;
        tx.execute("DELETE FROM torrent_tags WHERE info_hash = ?1", params![info_hash]).map_err(db_error)?;
        for tag in &meta.tags {
            tx.execute("INSERT INTO torrent_tags (info_hash, tag) VALUES (?1, ?2)", params![info_hash, tag])
                .map_err(db_error)?;
            tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", params![tag]).map_err(db_error)?;
        }
        if !meta.category.is_empty() {
            for category in with_parents(&meta.category) {
                tx.execute("INSERT OR IGNORE INTO categories (name) VALUES (?1)", params![category])
                    .map_err(db_error)?;
            }
        }
        tx.commit().map_err(db_error)
    }

    /// 只更新累計時間與累計傳輸量（後端定期批次寫回用，不動其他欄位）。
    pub fn save_times(&mut self, times: &[TimesRow]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        for row in times {
            tx.execute(
                "UPDATE torrents SET active_secs = ?2, seeding_secs = ?3, total_downloaded = ?4, total_uploaded = ?5
                 WHERE info_hash = ?1",
                params![
                    row.hash,
                    row.active_secs as i64,
                    row.seeding_secs as i64,
                    row.total_downloaded.min(i64::MAX as u64) as i64,
                    row.total_uploaded.min(i64::MAX as u64) as i64
                ],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    /// 只更新佇列位置（重新編號時一次寫入）。
    pub fn save_queue_positions(&mut self, positions: &[(String, Option<u32>)]) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        for (hash, position) in positions {
            tx.execute(
                "UPDATE torrents SET queue_position = ?2 WHERE info_hash = ?1",
                params![hash, position.map(i64::from)],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)
    }

    pub fn remove(&mut self, info_hash: &str) -> Result<()> {
        self.conn.execute("DELETE FROM torrents WHERE info_hash = ?1", params![info_hash]).map_err(db_error)?;
        Ok(())
    }

    // ───────────────────────────── 分類與標籤 ─────────────────────────────

    pub fn categories(&self) -> Result<Vec<String>> {
        self.names("SELECT name FROM categories ORDER BY name")
    }

    pub fn tags(&self) -> Result<Vec<String>> {
        self.names("SELECT name FROM tags ORDER BY name")
    }

    fn names(&self, sql: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(sql).map_err(db_error)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(db_error)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(db_error)
    }

    /// 新增分類（「父/子」會一併建立父分類，同 qBittorrent）。
    pub fn create_category(&mut self, name: &str) -> Result<()> {
        for category in with_parents(name) {
            self.conn.execute("INSERT OR IGNORE INTO categories (name) VALUES (?1)", params![category]).map_err(db_error)?;
        }
        Ok(())
    }

    /// 移除分類與它的子分類；屬於這些分類的 torrent 改成未分類（同 qBittorrent 的 removeCategory）。
    pub fn remove_category(&mut self, name: &str) -> Result<()> {
        let prefix = format!("{name}/%");
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM categories WHERE name = ?1 OR name LIKE ?2", params![name, prefix]).map_err(db_error)?;
        tx.execute("UPDATE torrents SET category = '' WHERE category = ?1 OR category LIKE ?2", params![name, prefix])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn create_tag(&mut self, name: &str) -> Result<()> {
        self.conn.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", params![name]).map_err(db_error)?;
        Ok(())
    }

    /// 移除標籤，並從所有 torrent 上拿掉。
    pub fn remove_tag(&mut self, name: &str) -> Result<()> {
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute("DELETE FROM tags WHERE name = ?1", params![name]).map_err(db_error)?;
        tx.execute("DELETE FROM torrent_tags WHERE tag = ?1", params![name]).map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    // ───────────────────────────── 設定 ─────────────────────────────

    /// 讀一個設定值；沒有或格式不對時回傳 `None`。
    pub fn setting<T: FromStr>(&self, key: &str) -> Option<T> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |r| r.get::<_, String>(0))
            .optional()
            .ok()
            .flatten()
            .and_then(|v| v.parse().ok())
    }

    pub fn set_setting(&mut self, key: &str, value: impl ToString) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value.to_string()],
            )
            .map_err(db_error)?;
        Ok(())
    }
}

/// 「影片/電影/經典」→ ["影片", "影片/電影", "影片/電影/經典"]。空的段落略過。
pub fn with_parents(category: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for part in category.split('/').map(str::trim).filter(|p| !p.is_empty()) {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(part);
        out.push(current.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    fn meta() -> TorrentMeta {
        TorrentMeta {
            name_override: Some("改過的名字".into()),
            category: "影片/電影".into(),
            tags: ["甲".to_string(), "乙".to_string()].into(),
            added_on: Some(1_763_000_000),
            completed_on: None,
            active_secs: 42,
            seeding_secs: 0,
            queue_position: Some(3),
            user_stopped: Some(false),
            forced: true,
            file_priorities: Some(vec![1, 7, 0, 6]),
            download_limit: 100 * 1024,
            upload_limit: 0,
            total_downloaded: 123_456_789,
            total_uploaded: 42,
            web_seeds: Some(vec!["https://example.org/a/".into(), "http://mirror.example.org/".into()]),
        }
    }

    #[test]
    fn save_and_load_round_trip() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        store.save(HASH, &meta()).unwrap();
        let all = store.load_all().unwrap();
        assert_eq!(all.get(HASH), Some(&meta()));
        // 分類（含父分類）與標籤自動加進清單。
        assert_eq!(store.categories().unwrap(), vec!["影片", "影片/電影"]);
        assert_eq!(store.tags().unwrap(), vec!["乙", "甲"]);

        // 覆蓋寫入：標籤要整組換掉，不是累加。
        let mut changed = meta();
        changed.tags = ["丙".to_string()].into();
        changed.category.clear();
        store.save(HASH, &changed).unwrap();
        assert_eq!(store.load_all().unwrap()[HASH], changed);
    }

    #[test]
    fn times_and_removal() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        store.save(HASH, &meta()).unwrap();
        let mut row = TimesRow::of(HASH, &meta());
        (row.active_secs, row.seeding_secs, row.total_downloaded, row.total_uploaded) = (100, 30, 5000, 7000);
        store.save_times(&[row]).unwrap();
        let loaded = &store.load_all().unwrap()[HASH];
        assert_eq!((loaded.active_secs, loaded.seeding_secs), (100, 30));
        assert_eq!((loaded.total_downloaded, loaded.total_uploaded), (5000, 7000));
        assert_eq!(loaded.category, "影片/電影", "只更新時間，不動其他欄位");

        store.remove(HASH).unwrap();
        assert!(store.load_all().unwrap().is_empty());
        // 標籤清單保留（qBittorrent 移除 torrent 不會刪掉標籤）。
        assert_eq!(store.tags().unwrap().len(), 2);
    }

    #[test]
    fn removing_a_category_uncategorizes_its_torrents_and_children() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        store.save(HASH, &meta()).unwrap();
        store.create_category("影片短片").unwrap();
        store.remove_category("影片").unwrap();
        assert_eq!(store.categories().unwrap(), vec!["影片短片"], "只刪「影片」與「影片/…」，不刪名稱開頭相同的其他分類");
        assert_eq!(store.load_all().unwrap()[HASH].category, "");
    }

    #[test]
    fn removing_a_tag_strips_it_from_torrents() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        store.save(HASH, &meta()).unwrap();
        store.remove_tag("甲").unwrap();
        assert_eq!(store.tags().unwrap(), vec!["乙"]);
        assert_eq!(store.load_all().unwrap()[HASH].tags, ["乙".to_string()].into());
    }

    #[test]
    fn settings_are_typed() {
        let mut store = MetadataStore::open_in_memory().unwrap();
        assert_eq!(store.setting::<u16>("listen_port"), None);
        store.set_setting("listen_port", 51413).unwrap();
        assert_eq!(store.setting::<u16>("listen_port"), Some(51413));
        store.set_setting("listen_port", "不是數字").unwrap();
        assert_eq!(store.setting::<u16>("listen_port"), None, "格式不對就當作沒有設定");
    }

    #[test]
    fn data_survives_reopening_the_file() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-store-test-{}", std::process::id()));
        let path = dir.join("nested").join("qbt-rs.sqlite");
        {
            let mut store = MetadataStore::open(&path).unwrap();
            store.save(HASH, &meta()).unwrap();
        }
        let store = MetadataStore::open(&path).unwrap();
        assert_eq!(store.load_all().unwrap()[HASH], meta());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_1_databases_are_upgraded_in_place() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-store-migrate-{}", std::process::id()));
        let path = dir.join("qbt-rs.sqlite");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            // 手動建一個第 1 版的資料庫，放一筆資料。
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(SCHEMA).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute(
                "INSERT INTO torrents (info_hash, category, added_on) VALUES (?1, '舊分類', 123)",
                params![HASH],
            )
            .unwrap();
        }
        let mut store = MetadataStore::open(&path).unwrap();
        let old = store.load_all().unwrap()[HASH].clone();
        assert_eq!(old.category, "舊分類", "升級不能弄丟原本的資料");
        assert_eq!(old.user_stopped, None, "舊資料還不知道是不是使用者停止的");
        assert_eq!((old.queue_position, old.forced, old.file_priorities.clone()), (None, false, None));
        store.save_queue_positions(&[(HASH.to_string(), Some(7))]).unwrap();
        assert_eq!(store.load_all().unwrap()[HASH].queue_position, Some(7));
        let version: i64 = store.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        drop(store);
        // 再開一次：已經是新版，不能重複執行 ALTER TABLE。
        assert!(MetadataStore::open(&path).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn priorities_encoding() {
        assert_eq!(encode_priorities(&Some(vec![1, 7, 0])), Some("1,7,0".into()));
        assert_eq!(decode_priorities(Some("1,7,0".into())), Some(vec![1, 7, 0]));
        assert_eq!(decode_priorities(None), None);
        assert_eq!(decode_priorities(Some("1,x".into())), None, "格式不對就當作沒有設定");
    }

    #[test]
    fn parent_categories() {
        assert_eq!(with_parents("a/b/c"), vec!["a", "a/b", "a/b/c"]);
        assert_eq!(with_parents(" a // b "), vec!["a", "a/b"]);
        assert!(with_parents("").is_empty());
    }
}
