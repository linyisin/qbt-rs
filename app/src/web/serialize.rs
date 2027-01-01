// qbt-rs — WebUI API：把 torrent 轉成 qBittorrent 的 JSON
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 欄位與數值的意義對照 qBittorrent（commit d9aae7f）src/webui/api/serialize/serialize_torrent.cpp、
// torrentscontroller.cpp：
//   Copyright (C) 2018-2026  Vladimir Golovnev <glassez@yandex.ru>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::view::Item;
use crate::backend::{category_paths::CategoryDownloadPath, category_paths::CategoryPaths, ShareLimits};
use crate::model::share_limits::{Limit, ShareLimitAction, ShareLimitsMode};
use crate::model::{DownloadPriority, TorrentSnapshot, TorrentState, TrackerEntry, TrackerState, MAX_RATIO};

pub type Object = Map<String, Value>;

/// `json!({…})` 的內容。
pub fn object(value: Value) -> Object {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn state(state: TorrentState) -> &'static str {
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

fn ratio(value: f64) -> f64 {
    if value >= MAX_RATIO {
        -1.0
    } else {
        value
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

pub fn limits_mode(mode: ShareLimitsMode) -> &'static str {
    match mode {
        ShareLimitsMode::Default => "Default",
        ShareLimitsMode::MatchAny => "MatchAny",
        ShareLimitsMode::MatchAll => "MatchAll",
    }
}

pub fn limit_action(action: ShareLimitAction) -> &'static str {
    match action {
        ShareLimitAction::Default => "Default",
        ShareLimitAction::Stop => "Stop",
        ShareLimitAction::Remove => "Remove",
        ShareLimitAction::RemoveWithContent => "RemoveWithContent",
        ShareLimitAction::EnableSuperSeeding => "EnableSuperSeeding",
    }
}

/// 磁力連結（qBittorrent `Torrent::createMagnetURI`）。
fn magnet(t: &TorrentSnapshot) -> String {
    let encode = |text: &str| url_encode(text);
    let mut topics = Vec::new();
    if let Some(v1) = &t.info_hash_v1 {
        topics.push(format!("xt=urn:btih:{v1}"));
    }
    if let Some(v2) = &t.info_hash_v2 {
        topics.push(format!("xt=urn:btmh:1220{v2}"));
    }
    if topics.is_empty() {
        topics.push(format!("xt=urn:btih:{}", t.id.as_str()));
    }
    topics.push(format!("dn={}", encode(&t.name)));
    topics.extend(t.trackers.iter().map(|tracker| format!("tr={}", encode(&tracker.url))));
    format!("magnet:?{}", topics.join("&"))
}

pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `torrents/info` 的一筆；`sync/maindata` 也用這些欄位，只是沒有 `hash`。
pub fn torrent(item: &Item) -> Object {
    let (t, d) = (&item.torrent, &item.details);
    let status = t.announce_status();
    use crate::model::torrent::AnnounceStatus as S;
    let mut fields = object(json!({
        "infohash_v1": t.info_hash_v1.as_deref().unwrap_or_default(),
        "infohash_v2": t.info_hash_v2.as_deref().unwrap_or_default(),
        "name": t.name,
        "has_metadata": t.has_metadata,
        "created_by": d.created_by,
        "creation_date": t.created_on.unwrap_or(-1),
        "private": t.has_metadata.then_some(t.is_private),
        "total_size": t.total_size,
        "pieces_num": d.piece_count,
        "piece_size": d.piece_length,
        "magnet_uri": magnet(t),
        "size": t.wanted_size,
        "progress": t.progress,
        "total_wasted": d.wasted,
        "pieces_have": d.pieces_have,
        "dlspeed": t.download_rate,
        "upspeed": t.upload_rate,
        "priority": t.queue_position.map_or(0, |p| p + 1),
        "num_seeds": t.seeds_connected,
        "num_complete": t.seeds_total.map_or(-1, i64::from),
        "num_leechs": t.leechers_connected,
        "num_incomplete": t.leechers_total.map_or(-1, i64::from),
        "state": state(t.state),
        "error": t.error_message,
        "eta": t.eta_secs,
        "seq_dl": t.sequential,
        "f_l_piece_prio": t.first_last_piece,
        "category": t.category,
        "tags": t.tags.iter().cloned().collect::<Vec<_>>().join(", "),
        "super_seeding": t.super_seeding,
        "force_start": is_forced(t.state),
        "save_path": t.save_path,
        "download_path": t.download_path,
        "content_path": item.content_path(),
        "root_path": item.root_path(),
        "added_on": t.added_on.unwrap_or(-1),
        "completion_on": t.completed_on.unwrap_or(-1),
        "tracker": t.current_tracker,
        "trackers_count": t.trackers.len(),
        "dl_limit": t.download_limit,
        "up_limit": t.upload_limit,
    }));
    // 分兩段：`json!` 一次放太多欄位會超過巨集的遞迴上限。
    fields.extend(object(json!({
        "downloaded": t.total_downloaded,
        "uploaded": t.total_uploaded,
        "downloaded_session": t.session_downloaded,
        "uploaded_session": t.session_uploaded,
        "amount_left": t.remaining_size,
        "completed": t.completed_size,
        "connections_count": d.connections,
        "connections_limit": d.connections_limit.map_or(-1, i64::from),
        "max_ratio": ratio_limit(item.limits.ratio),
        "max_seeding_time": minutes_limit(item.limits.seeding_minutes),
        "max_inactive_seeding_time": minutes_limit(item.limits.inactive_minutes),
        "ratio": ratio(t.ratio),
        "ratio_limit": ratio_limit(t.share_limits.ratio),
        "popularity": t.popularity,
        "seeding_time_limit": minutes_limit(t.share_limits.seeding_minutes),
        "inactive_seeding_time_limit": minutes_limit(t.share_limits.inactive_minutes),
        "share_limits_mode": limits_mode(t.share_limits.mode),
        "share_limit_action": limit_action(t.share_limits.action),
        "seen_complete": t.last_seen_complete.unwrap_or(-1),
        "auto_tmm": t.auto_managed,
        "time_active": t.active_time_secs,
        "seeding_time": t.seeding_time_secs,
        "last_activity": last_activity(t),
        "availability": t.availability.unwrap_or(-1.0),
        "reannounce": t.next_announce_secs,
        "comment": d.comment,
        "has_tracker_warning": status.contains(S::HAS_WARNING),
        "has_tracker_error": status.contains(S::HAS_TRACKER_ERROR),
        "has_other_announce_error": status.contains(S::HAS_OTHER_ERROR),
    })));
    fields
}

pub fn is_forced(state: TorrentState) -> bool {
    use TorrentState::*;
    matches!(state, ForcedDownloading | ForcedUploading | ForcedDownloadingMetadata)
}

fn last_activity(t: &TorrentSnapshot) -> i64 {
    match t.time_since_activity_secs {
        Some(secs) => now() - secs as i64,
        None => t.added_on.unwrap_or(-1),
    }
}

/// `torrents/properties`。
pub fn properties(item: &Item) -> Object {
    let (t, d) = (&item.torrent, &item.details);
    let average = |bytes: u64, secs: u64| bytes.checked_div(secs).map_or(-1, |rate| rate as i64);
    let limit = |limit: u64| if limit > 0 { limit as i64 } else { -1 };
    let downloading = t.active_time_secs.saturating_sub(t.seeding_time_secs);
    let mut fields = object(json!({
        "infohash_v1": t.info_hash_v1.as_deref().unwrap_or_default(),
        "infohash_v2": t.info_hash_v2.as_deref().unwrap_or_default(),
        "name": t.name,
        "hash": t.id.as_str(),
        "time_elapsed": t.active_time_secs,
        "seeding_time": t.seeding_time_secs,
        "eta": t.eta_secs,
        "nb_connections": d.connections,
        "nb_connections_limit": d.connections_limit.map_or(-1, i64::from),
        "total_downloaded": t.total_downloaded,
        "total_downloaded_session": t.session_downloaded,
        "total_uploaded": t.total_uploaded,
        "total_uploaded_session": t.session_uploaded,
        "dl_speed": t.download_rate,
        "dl_speed_avg": average(t.total_downloaded, downloading),
        "up_speed": t.upload_rate,
        "up_speed_avg": average(t.total_uploaded, t.active_time_secs),
        "dl_limit": limit(t.download_limit),
        "up_limit": limit(t.upload_limit),
        "total_wasted": d.wasted,
        "seeds": t.seeds_connected,
        "seeds_total": t.seeds_total.map_or(-1, i64::from),
        "peers": t.leechers_connected,
        "peers_total": t.leechers_total.map_or(-1, i64::from),
    }));
    fields.extend(object(json!({
        "share_ratio": ratio(t.ratio),
        "popularity": ratio(t.popularity),
        "availability": t.availability.unwrap_or(-1.0),
        "reannounce": t.next_announce_secs,
        "total_size": t.total_size,
        "pieces_num": d.piece_count,
        "piece_size": d.piece_length,
        "pieces_have": d.pieces_have,
        "created_by": d.created_by,
        "is_private": t.is_private,
        "private": t.has_metadata.then_some(t.is_private),
        "addition_date": t.added_on.unwrap_or(-1),
        "last_seen": t.last_seen_complete.unwrap_or(-1),
        "completion_date": t.completed_on.unwrap_or(-1),
        "creation_date": t.created_on.unwrap_or(-1),
        "save_path": t.save_path,
        "download_path": t.download_path,
        "comment": d.comment,
        "has_metadata": t.has_metadata,
        "progress": t.progress,
    })));
    fields
}

/// 數值同 qBittorrent `TrackerEndpointState`。
fn tracker_state(state: TrackerState) -> u8 {
    match state {
        TrackerState::NotContacted => 1,
        TrackerState::Working => 2,
        TrackerState::NotWorking => 4,
        TrackerState::TrackerError => 5,
        TrackerState::Unreachable => 6,
    }
}

pub fn tracker(entry: &TrackerEntry) -> Value {
    let count = |n: Option<u32>| n.map_or(-1, i64::from);
    let time = |secs: Option<u64>| secs.map_or(0, |s| now() + s as i64);
    json!({
        "url": entry.url,
        "tier": entry.tier,
        "updating": entry.updating,
        "status": tracker_state(entry.state),
        "msg": entry.message,
        "num_peers": count(entry.num_peers),
        "num_seeds": count(entry.num_seeds),
        "num_leeches": count(entry.num_leeches),
        "num_downloaded": count(entry.num_downloaded),
        "next_announce": time(entry.next_announce_secs),
        "min_announce": time(entry.min_announce_secs),
        "endpoints": entry.endpoints.iter().map(|e| json!({
            "name": e.name,
            "updating": entry.updating,
            "status": tracker_state(e.state),
            "msg": e.message,
            "bt_version": e.bt_version,
        })).collect::<Vec<_>>(),
    })
}

pub fn priority(priority: DownloadPriority) -> i8 {
    match priority {
        DownloadPriority::Ignored => 0,
        DownloadPriority::Normal => 1,
        DownloadPriority::High => 6,
        DownloadPriority::Maximum => 7,
        DownloadPriority::Mixed => -1,
    }
}

/// `torrents/categories` 的一筆（qBittorrent `CategoryOptions::toJSON`）。
pub fn category(name: &str, paths: &CategoryPaths, limits: &ShareLimits) -> Value {
    json!({
        "name": name,
        "savePath": paths.save_path,
        "download_path": match &paths.download_path {
            CategoryDownloadPath::Default => Value::Null,
            CategoryDownloadPath::Yes(path) => path.as_str().into(),
            CategoryDownloadPath::No => false.into(),
        },
        "ratio_limit": ratio_limit(limits.ratio),
        "seeding_time_limit": minutes_limit(limits.seeding_minutes),
        "inactive_seeding_time_limit": minutes_limit(limits.inactive_minutes),
        "share_limits_mode": limits_mode(limits.mode),
        "share_limit_action": limit_action(limits.action),
    })
}
