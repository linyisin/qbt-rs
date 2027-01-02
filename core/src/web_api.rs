// qbt-rs — WebUI API 的資料格式：狀態名稱，以及把 JSON 讀回共用的資料模型（網頁用）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 寫出 JSON 的一邊在 app/src/web/serialize.rs，格式同 qBittorrent WebUI API 2.17.0。讀回來之後，網頁的
// 欄位、排序、篩選和桌面是同一份程式。app/src/web/tests.rs 檢查寫出去再讀回來的內容一樣。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::model::search::SearchResult;
use crate::model::share_limits::{Limit, ShareLimitAction, ShareLimits, ShareLimitsMode};
use crate::model::{
    ConnectionStatus, DownloadPriority, FileEntry, PeerInfo, TorrentId, TorrentSnapshot, TorrentState, TrackerEntry,
    TrackerState, MAX_RATIO,
};

pub type Object = Map<String, Value>;

/// 分享限制的判斷方式（qBittorrent `ShareLimitsMode`）。
pub fn limits_mode(mode: ShareLimitsMode) -> &'static str {
    match mode {
        ShareLimitsMode::Default => "Default",
        ShareLimitsMode::MatchAny => "MatchAny",
        ShareLimitsMode::MatchAll => "MatchAll",
    }
}

pub fn parse_limits_mode(text: &str) -> Option<ShareLimitsMode> {
    use ShareLimitsMode::*;
    [Default, MatchAny, MatchAll].into_iter().find(|m| limits_mode(*m) == text)
}

/// 達到分享限制時做什麼（qBittorrent `ShareLimitAction`）。
pub fn limit_action(action: ShareLimitAction) -> &'static str {
    match action {
        ShareLimitAction::Default => "Default",
        ShareLimitAction::Stop => "Stop",
        ShareLimitAction::Remove => "Remove",
        ShareLimitAction::RemoveWithContent => "RemoveWithContent",
        ShareLimitAction::EnableSuperSeeding => "EnableSuperSeeding",
    }
}

pub fn parse_limit_action(text: &str) -> Option<ShareLimitAction> {
    use ShareLimitAction::*;
    [Default, Stop, Remove, RemoveWithContent, EnableSuperSeeding].into_iter().find(|a| limit_action(*a) == text)
}

/// -2 是預設、-1 是不限制。
pub fn ratio(value: Option<f64>) -> Limit<f64> {
    match value {
        Some(v) if v >= 0.0 && v.is_finite() => Limit::Set(v),
        Some(-1.0) => Limit::Unlimited,
        _ => Limit::Default,
    }
}

pub fn minutes(value: Option<i64>) -> Limit<u32> {
    match value {
        Some(-1) => Limit::Unlimited,
        Some(v) => u32::try_from(v).map_or(Limit::Default, Limit::Set),
        None => Limit::Default,
    }
}

pub fn ratio_limit(limit: Limit<f64>) -> f64 {
    match limit {
        Limit::Default => -2.0,
        Limit::Unlimited => -1.0,
        Limit::Set(value) => value,
    }
}

pub fn minutes_limit(limit: Limit<u32>) -> i64 {
    match limit {
        Limit::Default => -2,
        Limit::Unlimited => -1,
        Limit::Set(value) => value.into(),
    }
}

/// 一個 torrent 或分類自己的分享限制。
pub fn share_limits(fields: &Object) -> ShareLimits {
    let f = Fields(fields);
    let number = |name| fields.get(name).and_then(Value::as_i64);
    ShareLimits {
        ratio: ratio(fields.get("ratio_limit").and_then(Value::as_f64)),
        seeding_minutes: minutes(number("seeding_time_limit")),
        inactive_minutes: minutes(number("inactive_seeding_time_limit")),
        mode: parse_limits_mode(&f.text("share_limits_mode")).unwrap_or_default(),
        action: parse_limit_action(&f.text("share_limit_action")).unwrap_or_default(),
    }
}

/// 狀態在 API 裡的名稱（qBittorrent `torrentStateToString`）。
pub fn state_name(state: TorrentState) -> &'static str {
    use TorrentState::*;
    match state {
        Error => "error",
        MissingFiles => "missingFiles",
        Uploading => "uploading",
        StoppedUploading => "stoppedUP",
        QueuedUploading => "queuedUP",
        StalledUploading => "stalledUP",
        CheckingUploading => "checkingUP",
        ForcedUploading => "forcedUP",
        Downloading => "downloading",
        DownloadingMetadata => "metaDL",
        ForcedDownloadingMetadata => "forcedMetaDL",
        StoppedDownloading => "stoppedDL",
        QueuedDownloading => "queuedDL",
        StalledDownloading => "stalledDL",
        CheckingDownloading => "checkingDL",
        ForcedDownloading => "forcedDL",
        CheckingResumeData => "checkingResumeData",
        Moving => "moving",
        Unknown => "unknown",
    }
}

pub fn parse_state(name: &str) -> TorrentState {
    TorrentState::ALL.into_iter().find(|s| state_name(*s) == name).unwrap_or(TorrentState::Unknown)
}

/// 讀一個物件的欄位；沒有或型別不對的是空的、0。
struct Fields<'a>(&'a Object);

impl Fields<'_> {
    fn text(&self, name: &str) -> String {
        self.0.get(name).and_then(Value::as_str).unwrap_or_default().to_string()
    }
    fn bool(&self, name: &str) -> bool {
        self.0.get(name).and_then(Value::as_bool).unwrap_or(false)
    }
    fn float(&self, name: &str) -> f64 {
        self.0.get(name).and_then(Value::as_f64).unwrap_or(0.0)
    }
    fn int(&self, name: &str) -> i64 {
        self.0.get(name).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0)
    }
    /// 負數是 0。
    fn size(&self, name: &str) -> u64 {
        self.int(name).max(0) as u64
    }
    fn small(&self, name: &str) -> u32 {
        u32::try_from(self.size(name)).unwrap_or(u32::MAX)
    }
    /// 負數代表不知道。
    fn count(&self, name: &str) -> Option<u32> {
        u32::try_from(self.0.get(name)?.as_i64()?).ok()
    }
    fn time(&self, name: &str) -> Option<i64> {
        self.0.get(name)?.as_i64().filter(|t| *t > 0)
    }
}

/// `sync/maindata` 或 `torrents/info` 的一筆。tracker 清單不在裡面；`now` 是現在的 Unix 秒。
pub fn torrent(hash: &str, fields: &Object, now: i64) -> TorrentSnapshot {
    let f = Fields(fields);
    let state = parse_state(f.0.get("state").and_then(Value::as_str).unwrap_or_default());
    let text = |name| Some(f.text(name)).filter(|t| !t.is_empty());
    TorrentSnapshot {
        stopped: matches!(state, TorrentState::StoppedDownloading | TorrentState::StoppedUploading),
        error_message: f.text("error"),
        has_metadata: f.bool("has_metadata"),
        is_private: f.bool("private"),
        queue_position: f.count("priority").and_then(|p| p.checked_sub(1)),
        wanted_size: f.size("size"),
        total_size: f.size("total_size"),
        completed_size: f.size("completed"),
        remaining_size: f.size("amount_left"),
        progress: f.float("progress"),
        seeds_connected: f.small("num_seeds"),
        seeds_total: f.count("num_complete"),
        leechers_connected: f.small("num_leechs"),
        leechers_total: f.count("num_incomplete"),
        download_rate: f.size("dlspeed"),
        upload_rate: f.size("upspeed"),
        eta_secs: f.size("eta"),
        ratio: if f.float("ratio") < 0.0 { MAX_RATIO } else { f.float("ratio") },
        ratio_limit: Some(f.float("max_ratio")).filter(|r| *r >= 0.0),
        popularity: f.float("popularity"),
        availability: Some(f.float("availability")).filter(|a| *a >= 0.0),
        category: f.text("category"),
        tags: f.text("tags").split(',').map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect(),
        added_on: f.time("added_on"),
        completed_on: f.time("completion_on"),
        created_on: f.time("creation_date"),
        last_seen_complete: f.time("seen_complete"),
        current_tracker: f.text("tracker"),
        download_limit: f.size("dl_limit"),
        upload_limit: f.size("up_limit"),
        sequential: f.bool("seq_dl"),
        first_last_piece: f.bool("f_l_piece_prio"),
        super_seeding: f.bool("super_seeding"),
        total_downloaded: f.size("downloaded"),
        total_uploaded: f.size("uploaded"),
        session_downloaded: f.size("downloaded_session"),
        session_uploaded: f.size("uploaded_session"),
        active_time_secs: f.size("time_active"),
        seeding_time_secs: f.size("seeding_time"),
        time_since_activity_secs: f.time("last_activity").map(|t| (now - t).max(0) as u64),
        next_announce_secs: f.size("reannounce"),
        save_path: f.text("save_path"),
        download_path: f.text("download_path"),
        auto_managed: f.bool("auto_tmm"),
        share_limits: share_limits(fields),
        dht_disabled: f.bool("dht_disabled"),
        pex_disabled: f.bool("pex_disabled"),
        lsd_disabled: f.bool("lsd_disabled"),
        info_hash_v1: text("infohash_v1"),
        info_hash_v2: text("infohash_v2"),
        ..TorrentSnapshot::new(TorrentId::from(hash), f.text("name"), state)
    }
}

/// `torrents/trackers` 的一列。
#[derive(Clone, Debug, PartialEq)]
pub enum TrackerRow {
    /// 不是 tracker，是找 peer 的其他方法（DHT、PeX、LSD）。
    Source {
        name: String,
        enabled: bool,
        message: String,
    },
    Tracker(TrackerEntry),
}

pub fn trackers(list: &Value, now: i64) -> Vec<TrackerRow> {
    let one = |fields: &Object| {
        let f = Fields(fields);
        if f.int("tier") < 0 {
            let name = f.text("url").trim_matches(['*', ' ', '[', ']']).to_string();
            return TrackerRow::Source { name, enabled: f.int("status") != 0, message: f.text("msg") };
        }
        let left = |name| f.time(name).map(|t| (t - now).max(0) as u64);
        TrackerRow::Tracker(TrackerEntry {
            url: f.text("url"),
            tier: f.small("tier"),
            updating: f.bool("updating"),
            state: match f.int("status") {
                2 => TrackerState::Working,
                4 => TrackerState::NotWorking,
                5 => TrackerState::TrackerError,
                6 => TrackerState::Unreachable,
                _ => TrackerState::NotContacted,
            },
            message: f.text("msg"),
            num_peers: f.count("num_peers"),
            num_seeds: f.count("num_seeds"),
            num_leeches: f.count("num_leeches"),
            num_downloaded: f.count("num_downloaded"),
            next_announce_secs: left("next_announce"),
            min_announce_secs: left("min_announce"),
            endpoints: Vec::new(),
        })
    };
    objects(list).map(one).collect()
}

fn objects(list: &Value) -> impl Iterator<Item = &Object> {
    list.as_array().into_iter().flatten().filter_map(Value::as_object)
}

/// 檔案優先度在 API 裡的數值。
pub fn priority_code(priority: DownloadPriority) -> i8 {
    match priority {
        DownloadPriority::Ignored => 0,
        DownloadPriority::Normal => 1,
        DownloadPriority::High => 6,
        DownloadPriority::Maximum => 7,
        DownloadPriority::Mixed => -1,
    }
}

/// `torrents/files`。
pub fn files(list: &Value) -> Vec<FileEntry> {
    let one = |fields: &Object| {
        let f = Fields(fields);
        let (size, progress) = (f.size("size"), f.float("progress"));
        let code = f.int("priority");
        let known = DownloadPriority::SELECTABLE.into_iter().find(|p| i64::from(priority_code(*p)) == code);
        let priority = known.unwrap_or(DownloadPriority::Normal);
        let left = size - ((size as f64 * progress) as u64).min(size);
        FileEntry {
            index: f.size("index") as usize,
            path: f.text("name"),
            size,
            progress,
            priority,
            remaining: if priority == DownloadPriority::Ignored { 0 } else { left },
            availability: Some(f.float("availability")),
        }
    };
    objects(list).map(one).collect()
}

/// `sync/torrentPeers` 的一個 peer。
pub fn peer(fields: &Object) -> PeerInfo {
    let f = Fields(fields);
    PeerInfo {
        country: f.text("country_code").to_uppercase(),
        ip: f.text("ip"),
        port: f.int("port").try_into().unwrap_or(0),
        connection: f.text("connection"),
        flags: f.text("flags"),
        flags_description: f.text("flags_desc"),
        client: f.text("client"),
        peer_id_client: f.text("peer_id_client"),
        progress: Some(f.float("progress")),
        download_rate: f.size("dl_speed"),
        upload_rate: f.size("up_speed"),
        total_downloaded: f.size("downloaded"),
        total_uploaded: f.size("uploaded"),
        relevance: Some(f.float("relevance")),
    }
}

/// 狀態列的資料（`server_state`）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Server {
    pub download_rate: u64,
    pub upload_rate: u64,
    pub session_downloaded: u64,
    pub session_uploaded: u64,
    pub download_limit: u64,
    pub upload_limit: u64,
    pub alt_speed: bool,
    pub dht_nodes: u32,
    pub connection: ConnectionStatus,
    pub free_space: u64,
    pub queueing: bool,
}

fn server(fields: &Object) -> Server {
    let f = Fields(fields);
    Server {
        download_rate: f.size("dl_info_speed"),
        upload_rate: f.size("up_info_speed"),
        session_downloaded: f.size("dl_info_data"),
        session_uploaded: f.size("up_info_data"),
        download_limit: f.size("dl_rate_limit"),
        upload_limit: f.size("up_rate_limit"),
        alt_speed: f.bool("use_alt_speed_limits"),
        dht_nodes: f.small("dht_nodes"),
        connection: match f.text("connection_status").as_str() {
            "connected" => ConnectionStatus::Connected,
            "disconnected" => ConnectionStatus::Disconnected,
            _ => ConnectionStatus::Firewalled,
        },
        free_space: f.size("free_space_on_disk"),
        queueing: f.bool("queueing"),
    }
}

/// 統計（`server_state` 裡桌面「統計」顯示的部分）。時間是微秒、超載是百分比。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Statistics {
    pub all_time_upload: u64,
    pub all_time_download: u64,
    pub session_waste: u64,
    pub connected_peers: u32,
    pub write_overload: f64,
    pub read_overload: f64,
    pub buffered: u64,
    pub queued: u64,
    pub queued_jobs: u32,
    pub average_job_micros: u64,
    pub request_latency_micros: u64,
    pub queued_announces: u32,
}

fn statistics(fields: &Object) -> Statistics {
    let f = Fields(fields);
    let percent = |name| f.text(name).parse().unwrap_or(0.0);
    Statistics {
        all_time_upload: f.size("alltime_ul"),
        all_time_download: f.size("alltime_dl"),
        session_waste: f.size("total_wasted_session"),
        connected_peers: f.small("total_peer_connections"),
        write_overload: percent("write_cache_overload"),
        read_overload: percent("read_cache_overload"),
        buffered: f.size("total_buffers_size"),
        queued: f.size("total_queued_size"),
        queued_jobs: f.small("queued_io_jobs"),
        average_job_micros: f.size("average_time_queue"),
        request_latency_micros: f.size("request_latency"),
        queued_announces: f.small("queued_tracker_announces"),
    }
}

/// `search/results` 的一筆。
pub fn search_result(fields: &Object) -> SearchResult {
    let f = Fields(fields);
    SearchResult {
        file_url: f.text("fileUrl"),
        name: f.text("fileName"),
        size: f.int("fileSize"),
        seeders: f.int("nbSeeders"),
        leechers: f.int("nbLeechers"),
        engine: f.text("engineFullName"),
        source: f.text("engineName"),
        site_url: f.text("siteUrl"),
        desc_link: f.text("descrLink"),
        pub_date: f.time("pubDate"),
    }
}

/// 把 `sync/…` 的差異套用到手上的資料：物件逐欄合併。
pub fn merge(into: &mut Object, changes: &Object) {
    for (name, value) in changes {
        match (into.get_mut(name), value) {
            (Some(Value::Object(old)), Value::Object(new)) => merge(old, new),
            _ => {
                into.insert(name.clone(), value.clone());
            }
        }
    }
}

fn names(answer: &Object, name: &str) -> impl Iterator<Item = String> {
    let list = answer.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
    list.into_iter().filter_map(|v| v.as_str().map(str::to_string))
}

/// 網頁手上的全部資料，用 `sync/maindata` 的差異更新。
#[derive(Clone, Debug, Default)]
pub struct Mirror {
    /// 下次要求時帶的編號；0 是要完整的資料。
    pub rid: u32,
    torrents: BTreeMap<String, Object>,
    categories: Object,
    pub tags: BTreeSet<String>,
    /// 網址 → torrent 編號。
    pub trackers: BTreeMap<String, Vec<String>>,
    server: Object,
}

/// 這次更新了什麼。
#[derive(Debug, Default, PartialEq)]
pub struct Update {
    pub changed: Vec<TorrentSnapshot>,
    pub removed: Vec<String>,
    /// 整份重來：沒有出現在 `changed` 的都不在了。
    pub full: bool,
}

impl Mirror {
    pub fn apply(&mut self, answer: &Object, now: i64) -> Update {
        let full = answer.get("full_update").and_then(Value::as_bool).unwrap_or(false);
        if full {
            *self = Mirror::default();
        }
        self.rid = Fields(answer).small("rid");
        let mut update = Update { full, ..Update::default() };
        for (hash, fields) in answer.get("torrents").and_then(Value::as_object).into_iter().flatten() {
            let Some(fields) = fields.as_object() else {
                continue;
            };
            let known = self.torrents.entry(hash.clone()).or_default();
            merge(known, fields);
            update.changed.push(torrent(hash, known, now));
        }
        update.removed = names(answer, "torrents_removed").collect();
        for hash in &update.removed {
            self.torrents.remove(hash);
        }
        if let Some(Value::Object(changes)) = answer.get("categories") {
            merge(&mut self.categories, changes);
        }
        for name in names(answer, "categories_removed") {
            self.categories.remove(&name);
        }
        self.tags.extend(names(answer, "tags"));
        for name in names(answer, "tags_removed") {
            self.tags.remove(&name);
        }
        for (url, hashes) in answer.get("trackers").and_then(Value::as_object).into_iter().flatten() {
            let hashes = hashes.as_array().into_iter().flatten();
            let hashes = hashes.filter_map(|h| h.as_str().map(str::to_string)).collect();
            self.trackers.insert(url.clone(), hashes);
        }
        for url in names(answer, "trackers_removed") {
            self.trackers.remove(&url);
        }
        if let Some(Value::Object(changes)) = answer.get("server_state") {
            merge(&mut self.server, changes);
        }
        update
    }

    /// 全部重新讀一次：和現在時間有關的欄位會跟著變。
    pub fn all(&self, now: i64) -> Vec<TorrentSnapshot> {
        self.torrents.iter().map(|(hash, fields)| torrent(hash, fields, now)).collect()
    }

    /// 共用的資料模型裡沒有的文字欄位（例如 `magnet_uri`）。
    pub fn field(&self, hash: &str, name: &str) -> String {
        self.torrents.get(hash).map(|fields| Fields(fields).text(name)).unwrap_or_default()
    }

    pub fn categories(&self) -> Vec<String> {
        self.categories.keys().cloned().collect()
    }

    pub fn statistics(&self) -> Statistics {
        statistics(&self.server)
    }

    /// 一個分類的設定（路徑與分享限制）。
    pub fn category(&self, name: &str) -> Object {
        self.categories.get(name).and_then(Value::as_object).cloned().unwrap_or_default()
    }

    pub fn server(&self) -> Server {
        server(&self.server)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Object {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn every_state_has_its_own_name() {
        for state in TorrentState::ALL {
            assert_eq!(parse_state(state_name(state)), state);
        }
        assert_eq!(parse_state("以後才有的"), TorrentState::Unknown);
    }

    #[test]
    fn applies_changes_to_what_it_has() {
        let mut m = Mirror::default();
        let first = object(json!({
            "rid": 1, "full_update": true,
            "torrents": { "aa": { "name": "甲", "state": "downloading", "dlspeed": 5 }, "bb": { "name": "乙" } },
            "categories": { "影片": { "name": "影片", "savePath": "" } },
            "tags": ["x", "y"],
            "trackers": { "http://t/a": ["aa"] },
            "server_state": { "dl_info_speed": 5, "queueing": true },
        }));
        let update = m.apply(&first, 100);
        assert!(update.full && update.changed.len() == 2);

        let next = object(json!({
            "rid": 2,
            "torrents": { "aa": { "dlspeed": 9 } }, "torrents_removed": ["bb"],
            "categories_removed": ["影片"], "tags_removed": ["x"], "trackers_removed": ["http://t/a"],
            "server_state": { "dl_info_speed": 9 },
        }));
        let update = m.apply(&next, 100);
        let aa = &update.changed[0];
        assert_eq!((aa.name.as_str(), aa.download_rate, aa.state), ("甲", 9, TorrentState::Downloading));
        assert_eq!((update.removed, update.full, m.rid), (vec!["bb".to_string()], false, 2));
        assert!(m.categories().is_empty() && m.tags.len() == 1 && m.trackers.is_empty());
        assert_eq!((m.server().download_rate, m.server().queueing), (9, true));

        // 伺服器重新開始：整份重來。
        let update = m.apply(&object(json!({ "rid": 1, "full_update": true })), 100);
        assert!(update.full && update.changed.is_empty() && m.tags.is_empty());
    }

    #[test]
    fn strange_values_are_harmless() {
        let t = torrent("aa", &object(json!({ "name": 5, "size": -1, "ratio": "x", "priority": 0, "tags": ", ," })), 0);
        assert_eq!((t.name.as_str(), t.wanted_size, t.queue_position, t.tags.len()), ("", 0, None, 0));
        assert!(files(&json!({ "a": 1 })).is_empty() && trackers(&json!([1, "a"]), 0).is_empty());
    }
}
