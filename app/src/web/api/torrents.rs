// qbt-rs — WebUI API：torrent、分類、標籤
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）src/webui/api/torrentscontroller.cpp、synccontroller.cpp：
//   Copyright (C) 2018-2026  Vladimir Golovnev <glassez@yandex.ru>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};

use super::super::serialize::{self, Object};
use super::super::sync;
use super::super::view::{Item, View};
use super::{app, done, split, transfer, Answer, ApiError, Call, Params, Reply};
use crate::backend::category_paths::{self, CategoryDownloadPath, CategoryPaths};
use crate::backend::*;
use crate::model::share_limits::Limit;
use crate::model::{DownloadPriority, StatusFilter, TorrentId};

fn view(call: &Call) -> Arc<View> {
    call.context.view.view().0
}

/// `hash` 指定的那一個。
fn one(call: &Call) -> Result<Arc<Item>, ApiError> {
    let hash = call.params.need("hash")?.trim().to_ascii_lowercase();
    view(call).get(&hash).cloned().ok_or_else(|| ApiError::not_found(""))
}

fn named(view: &View, hashes: &str) -> Vec<Arc<Item>> {
    if hashes.trim() == "all" {
        return view.items.clone();
    }
    split(hashes, '|').into_iter().filter_map(|h| view.get(&h.to_ascii_lowercase()).cloned()).collect()
}

/// 參數 `name`（通常是 `hashes`）指定的；不在清單裡的跳過。
fn several(call: &Call, name: &str) -> Result<Vec<Arc<Item>>, ApiError> {
    let hashes = call.params.need(name)?;
    Ok(named(&view(call), hashes))
}

fn ids<'a>(items: impl IntoIterator<Item = &'a Arc<Item>>) -> Vec<TorrentId> {
    items.into_iter().map(|i| i.torrent.id.clone()).collect()
}

/// 有對象才執行。
fn apply(call: &Call, name: &str, command: impl FnOnce(Vec<TorrentId>) -> Command) -> Answer {
    let ids = ids(&several(call, name)?);
    if !ids.is_empty() {
        call.context.backend.execute(command(ids))?;
    }
    done()
}

// ───────────────────────────── 讀取 ─────────────────────────────

fn category_list(call: &Call) -> Object {
    let b = &call.context.backend;
    let (paths, limits) = (b.category_paths(), b.category_share_limits().unwrap_or_default());
    let one = |name: String| {
        let (path, limit) = (paths.get(&name).cloned().unwrap_or_default(), limits.get(&name).copied());
        let value = serialize::category(&name, &path, &limit.unwrap_or_default());
        (name, value)
    };
    b.categories().into_iter().map(one).collect()
}

pub fn maindata(call: &Call) -> Answer {
    let (view, stats) = call.context.view.view();
    let now = sync::Main {
        view,
        categories: category_list(call),
        tags: call.context.backend.tags(),
        server: transfer::server_state(&*call.context.backend, &stats),
    };
    let mut state = call.sync.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Reply::Json(state.maindata(call.params.number("rid").unwrap_or(0), now).into()))
}

pub fn peers(call: &Call) -> Answer {
    let item = one(call)?;
    let id = &item.torrent.id;
    let total = item.torrent.total_size as f64;
    let peers = call.context.backend.peers(id).into_iter().map(|p| {
        let progress = p.progress.unwrap_or(0.0);
        // 我們上傳的占對方已經有的幾成（同 qBittorrent 的算法）。
        let has = if progress * total > 0.0 { progress * total } else { total };
        let contribution = if p.total_uploaded > 0 && has > 0.0 { p.total_uploaded as f64 / has } else { 0.0 };
        let fields = json!({
            "client": p.client,
            "peer_id_client": p.peer_id_client,
            "progress": progress,
            "dl_speed": p.download_rate,
            "up_speed": p.upload_rate,
            "downloaded": p.total_downloaded,
            "uploaded": p.total_uploaded,
            "connection": p.connection,
            "flags": p.flags,
            "flags_desc": p.flags_description,
            "relevance": p.relevance.unwrap_or(0.0),
            "contribution": contribution,
            "ip": p.ip,
            "port": p.port,
            "host_name": "",
            "country_code": p.country.to_lowercase(),
            "country": p.country,
        });
        (p.address(), fields)
    });
    let peers: Object = peers.collect();
    let flags = peers.values().any(|p| p["country_code"] != "");
    let mut state = call.sync.lock().unwrap_or_else(|e| e.into_inner());
    Ok(Reply::Json(state.peers(call.params.number("rid").unwrap_or(0), id.as_str(), peers, flags).into()))
}

pub fn count(call: &Call) -> Answer {
    Ok(Reply::Text(view(call).items.len().to_string()))
}

/// 不認得的當作全部，同 qBittorrent。
fn status_filter(name: &str) -> StatusFilter {
    use StatusFilter::*;
    match name {
        "downloading" => Downloading,
        "seeding" => Seeding,
        "completed" => Completed,
        "stopped" => Stopped,
        "running" => Running,
        "active" => Active,
        "inactive" => Inactive,
        "stalled" => Stalled,
        "stalled_uploading" => StalledUploading,
        "stalled_downloading" => StalledDownloading,
        "checking" => Checking,
        "moving" => Moving,
        "errored" => Errored,
        _ => All,
    }
}

fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => a.as_f64().unwrap_or(0.0).total_cmp(&b.as_f64().unwrap_or(0.0)),
        (Value::String(a), Value::String(b)) => a.cmp(b),
        (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
        _ => std::cmp::Ordering::Equal,
    }
}

pub fn info(call: &Call) -> Answer {
    let p = call.params;
    let view = view(call);
    let hashes = p.list("hashes");
    let items = if hashes.is_empty() { view.items.clone() } else { named(&view, p.text("hashes")) };
    let (status, category, tag, private) =
        (status_filter(p.text("filter")), p.get("category"), p.get("tag"), p.bool("private"));
    let (with_files, with_trackers) =
        (p.bool("includeFiles").unwrap_or(false), p.bool("includeTrackers").unwrap_or(false));

    let mut list = Vec::new();
    for item in items {
        let t = &item.torrent;
        let wanted = status.matches(t)
            && category.is_none_or(|c| if c.is_empty() { t.category.is_empty() } else { t.belongs_to_category(c) })
            && tag.is_none_or(|tag| if tag.is_empty() { t.tags.is_empty() } else { t.tags.contains(tag) })
            && private.is_none_or(|p| t.is_private == p);
        if !wanted {
            continue;
        }
        let mut fields = serialize::torrent(&item);
        fields.insert("hash".into(), t.id.as_str().into());
        if with_files && t.has_metadata {
            fields.insert("files".into(), file_list(call, &item, None)?.into());
        }
        if with_trackers {
            fields.insert("trackers".into(), t.trackers.iter().map(serialize::tracker).collect::<Vec<_>>().into());
        }
        list.push(fields);
    }
    if let Some(column) = p.get("sort").filter(|c| !c.is_empty()) {
        if list.first().is_some_and(|first| !first.contains_key(column)) {
            return Err(ApiError::bad_params("不能照這個欄位排序"));
        }
        list.sort_by(|a, b| compare(&a[column], &b[column]));
        if p.bool("reverse").unwrap_or(false) {
            list.reverse();
        }
    }
    let size = list.len();
    let offset: i64 = p.number("offset").unwrap_or(0);
    // 負數是從最後面數。
    let offset = if offset < 0 { size.saturating_sub(offset.unsigned_abs() as usize) } else { offset as usize };
    let limit = p.number::<i64>("limit").filter(|l| *l > 0).map_or(size, |l| l as usize);
    let list: Vec<Value> = list.into_iter().skip(offset).take(limit).map(Value::from).collect();
    Ok(Reply::Json(list.into()))
}

pub fn properties(call: &Call) -> Answer {
    Ok(Reply::Json(serialize::properties(&*one(call)?).into()))
}

pub fn trackers(call: &Call) -> Answer {
    let item = one(call)?;
    let t = &item.torrent;
    let settings = call.context.backend.connection_settings().unwrap_or_default();
    // 前三列不是 tracker，是找 peer 的其他方法。
    let sources = [
        ("** [DHT] **", settings.dht, t.dht_disabled),
        ("** [PeX] **", settings.pex, t.pex_disabled),
        ("** [LSD] **", settings.lsd, t.lsd_disabled),
    ];
    let mut list: Vec<Value> = Vec::new();
    for (name, enabled, off) in sources {
        let off = off || t.is_private;
        list.push(json!({
            "url": name,
            "tier": -1,
            "msg": if t.is_private { "這是私人 torrent" } else { "" },
            "status": if enabled && !off { 2 } else { 0 },
            "disabled_for_torrent": enabled && off,
            "num_peers": 0, "num_downloaded": 0, "num_seeds": 0, "num_leeches": 0,
        }));
    }
    list.extend(t.trackers.iter().map(serialize::tracker));
    Ok(Reply::Json(list.into()))
}

pub fn web_seeds(call: &Call) -> Answer {
    let seeds = call.context.backend.web_seeds(&one(call)?.torrent.id);
    Ok(Reply::Json(seeds.into_iter().map(|s| json!({ "url": s.url })).collect::<Vec<_>>().into()))
}

fn file_list(call: &Call, item: &Item, only: Option<Vec<usize>>) -> Result<Vec<Value>, ApiError> {
    let files = call.context.backend.files(&item.torrent.id);
    if let Some(bad) = only.iter().flatten().find(|i| !files.iter().any(|f| f.index == **i)) {
        return Err(ApiError::conflict(format!("沒有編號 {bad} 的檔案")));
    }
    let piece = item.details.piece_length.max(1);
    let mut start = 0u64;
    let mut list = Vec::new();
    for file in &files {
        // 補齊用的檔案不在清單裡，所以有的話後面的範圍是近似值。
        let (first, last) = (start / piece, (start + file.size.max(1) - 1) / piece);
        start += file.size;
        if only.as_ref().is_some_and(|only| !only.contains(&file.index)) {
            continue;
        }
        list.push(json!({
            "index": file.index,
            "name": file.path,
            "size": file.size,
            "progress": file.progress,
            "priority": serialize::priority(file.priority),
            "availability": file.availability.unwrap_or(0.0),
            "piece_range": [first, last],
        }));
    }
    Ok(list)
}

pub fn files(call: &Call) -> Answer {
    let item = one(call)?;
    if !item.torrent.has_metadata {
        return Ok(Reply::Json(json!([])));
    }
    let only = match call.params.get("indexes") {
        Some(text) => {
            let parse = |i: &str| i.parse::<usize>().map_err(|_| ApiError::conflict(format!("「{i}」不是檔案編號")));
            Some(split(text, '|').into_iter().map(parse).collect::<Result<Vec<_>, _>>()?)
        }
        None => None,
    };
    let mut list = file_list(call, &item, only)?;
    if let Some(Value::Object(first)) = list.first_mut() {
        first.insert("is_seed".into(), (item.torrent.progress >= 1.0).into());
    }
    Ok(Reply::Json(list.into()))
}

/// 0 還沒下載、2 已經下載（引擎不說正在下載哪些，所以沒有 1）。
pub fn piece_states(call: &Call) -> Answer {
    let pieces = call.context.backend.pieces(&one(call)?.torrent.id);
    Ok(Reply::Json(pieces.into_iter().map(|have| u8::from(have) * 2).collect::<Vec<_>>().into()))
}

pub fn export(call: &Call) -> Answer {
    let (name, data) = call.context.backend.torrent_file(&one(call)?.torrent.id)?;
    Ok(Reply::File { name, kind: "application/x-bittorrent", data })
}

pub fn categories(call: &Call) -> Answer {
    Ok(Reply::Json(category_list(call).into()))
}

pub fn tags(call: &Call) -> Answer {
    Ok(Reply::Json(call.context.backend.tags().into()))
}

fn limits(call: &Call, read: impl Fn(&Item) -> u64) -> Answer {
    call.params.need("hashes")?;
    let view = view(call);
    let one =
        |hash: &str| (hash.to_string(), view.get(&hash.to_ascii_lowercase()).map_or(json!(-1), |i| json!(read(i))));
    Ok(Reply::Json(call.params.list("hashes").into_iter().map(one).collect::<Object>().into()))
}

pub fn download_limit(call: &Call) -> Answer {
    limits(call, |i| i.torrent.download_limit)
}

pub fn upload_limit(call: &Call) -> Answer {
    limits(call, |i| i.torrent.upload_limit)
}

// ───────────────────────────── 新增 ─────────────────────────────

/// 新增時的分享限制：沒有或看不懂的是預設。
fn ratio(value: Option<f64>) -> Limit<f64> {
    match value {
        Some(v) if v >= 0.0 && v.is_finite() => Limit::Set(v),
        Some(-1.0) => Limit::Unlimited,
        _ => Limit::Default,
    }
}

fn minutes(value: Option<i64>) -> Limit<u32> {
    match value {
        Some(-1) => Limit::Unlimited,
        Some(v) => u32::try_from(v).map_or(Limit::Default, Limit::Set),
        None => Limit::Default,
    }
}

/// 磁力連結的 torrent 編號（網址要下載了才知道）。
fn magnet_id(link: &str) -> Option<String> {
    librqbit::Magnet::parse(link).ok()?.as_id20().map(|id| id.as_string())
}

pub fn add(call: &Call) -> Answer {
    let p = call.params;
    let text = |name| Some(p.text(name).trim()).filter(|t| !t.is_empty());
    let limit = |name| p.number::<i64>(name).unwrap_or(0).max(0) as u64;
    if text("filePriorities").is_some() {
        return Err(ApiError::bad_params("還不支援在新增時指定檔案的優先度；可以加入之後再改"));
    }
    let request = |source| AddRequest {
        source,
        save_path: p.text("savepath").trim().to_string(),
        auto_managed: p.bool("autoTMM"),
        category: p.text("category").to_string(),
        tags: split(p.text("tags"), ',').into_iter().map(str::to_string).collect(),
        stopped: p
            .bool("stopped")
            .unwrap_or_else(|| call.context.backend.download_settings().is_some_and(|d| d.add_stopped)),
        only_files: None,
        share_limits: ShareLimits {
            ratio: ratio(p.number("ratioLimit")),
            seeding_minutes: minutes(p.number("seedingTimeLimit")),
            inactive_minutes: minutes(p.number("inactiveSeedingTimeLimit")),
            mode: app::parse_mode(p.text("shareLimitsMode")).unwrap_or_default(),
            action: app::parse_action(p.text("shareLimitAction")).unwrap_or_default(),
        },
        content_layout: text("contentLayout").and_then(app::parse_layout),
        stop_condition: text("stopCondition").and_then(app::parse_stop),
        merge_trackers: MergeTrackers::Auto,
    };
    let extras = AddExtras {
        name: text("rename").map(str::to_string),
        sequential: p.bool("sequentialDownload").unwrap_or(false),
        first_last_piece: p.bool("firstLastPiecePrio").unwrap_or(false),
        forced: p.bool("forced").unwrap_or(false),
        download_limit: limit("dlLimit"),
        upload_limit: limit("upLimit"),
    };

    // 檔案先全部檢查過，有一個不對就都不加（同 qBittorrent 回 415）。
    let mut sources = Vec::new();
    for (name, data) in &p.files {
        let id = librqbit::torrent_from_bytes(data).map(|t| t.info_hash.as_string());
        let id = id.map_err(|_| {
            ApiError::new(hyper::StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("「{name}」不是 .torrent 檔"))
        })?;
        sources.push((Some(id), AddSource::Bytes { name: name.clone(), data: data.to_vec() }));
    }
    let mut failed = 0;
    for link in split(p.text("urls"), '\n') {
        let lower = link.to_ascii_lowercase();
        // 只接受連結：這台電腦上的檔案路徑不行。
        if lower.starts_with("magnet:") {
            match magnet_id(link) {
                Some(id) => sources.push((Some(id), AddSource::Url(link.into()))),
                None => failed += 1,
            }
        } else if lower.starts_with("http://") || lower.starts_with("https://") {
            sources.push((None, AddSource::Url(link.into())));
        } else {
            failed += 1;
        }
    }
    let view = view(call);
    let (mut added, mut pending) = (Vec::new(), 0);
    for (id, source) in sources {
        // 已經在清單裡的照樣交給後端（可能要合併 tracker），但不算新增成功。
        let known = id.as_ref().is_some_and(|id| view.get(id).is_some());
        let result = call.context.backend.execute(Command::AddWith(request(source), extras.clone()));
        match (result, id) {
            (Ok(()), Some(id)) if !known => added.push(id),
            (Ok(()), None) => pending += 1,
            _ => failed += 1,
        }
    }
    if added.is_empty() && pending == 0 {
        return Err(ApiError::conflict(""));
    }
    let result = json!({
        "success_count": added.len(),
        "failure_count": failed,
        "pending_count": pending,
        "added_torrent_ids": added,
    });
    Ok(if pending > 0 { Reply::Accepted(result) } else { Reply::Json(result) })
}

// ───────────────────────────── 操作 ─────────────────────────────

pub fn start(call: &Call) -> Answer {
    apply(call, "hashes", Command::Start)
}

pub fn stop(call: &Call) -> Answer {
    apply(call, "hashes", Command::Stop)
}

pub fn set_force_start(call: &Call) -> Answer {
    call.params.need("value")?;
    let forced = call.params.bool("value").unwrap_or(false);
    apply(call, "hashes", if forced { Command::ForceStart } else { Command::Start })
}

pub fn delete(call: &Call) -> Answer {
    call.params.need("deleteFiles")?;
    let delete_files = call.params.bool("deleteFiles").unwrap_or(false);
    apply(call, "hashes", |ids| Command::Remove { ids, delete_files })
}

pub fn recheck(call: &Call) -> Answer {
    apply(call, "hashes", Command::Recheck)
}

pub fn reannounce(call: &Call) -> Answer {
    let urls = call.params.list("urls");
    if urls.is_empty() {
        return apply(call, "hashes", Command::Reannounce);
    }
    for item in several(call, "hashes")? {
        let known = item.torrent.trackers.iter().map(|t| t.url.clone()).filter(|u| urls.contains(&u.as_str()));
        let urls: Vec<String> = known.collect();
        if !urls.is_empty() {
            call.context.backend.execute(Command::ReannounceTrackers { id: item.torrent.id.clone(), urls })?;
        }
    }
    done()
}

pub fn rename(call: &Call) -> Answer {
    let name = call.params.need("name")?.replace(['\r', '\n'], " ").trim().to_string();
    if name.is_empty() {
        return Err(ApiError::conflict("名稱不能是空白"));
    }
    call.context.backend.execute(Command::Rename { id: one(call)?.torrent.id.clone(), name })?;
    done()
}

/// 完整的路徑；資料夾不存在就建立。
fn folder(path: &str) -> Result<String, ApiError> {
    let path = path.trim();
    if path.is_empty() {
        return Err(ApiError::bad_params("儲存路徑不能是空白"));
    }
    if !std::path::Path::new(path).is_absolute() {
        return Err(ApiError::bad_params("儲存路徑要是完整的路徑"));
    }
    std::fs::create_dir_all(path).map_err(|_| ApiError::conflict("無法建立這個資料夾"))?;
    Ok(path.to_string())
}

pub fn set_location(call: &Call) -> Answer {
    let save_path = folder(call.params.need("location")?)?;
    apply(call, "hashes", |ids| Command::Move { ids, save_path })
}

/// 改路徑：自動管理的不動（同 qBittorrent）。
fn change_paths(call: &Call, paths: impl Fn(&Item) -> (String, Option<String>)) -> Answer {
    for item in several(call, "id")?.iter().filter(|i| !i.torrent.auto_managed) {
        let (save_path, download_path) = paths(item);
        let ids = vec![item.torrent.id.clone()];
        call.context.backend.execute(Command::SetLocation { ids, save_path, download_path })?;
    }
    done()
}

pub fn set_save_path(call: &Call) -> Answer {
    let path = folder(call.params.need("path")?)?;
    change_paths(call, |i| (path.clone(), Some(i.torrent.download_path.clone()).filter(|p| !p.is_empty())))
}

pub fn set_download_path(call: &Call) -> Answer {
    let path = match call.params.need("path")?.trim() {
        "" => None,
        path => Some(folder(path)?),
    };
    change_paths(call, |i| (i.torrent.save_path.clone(), path.clone()))
}

pub fn set_auto_management(call: &Call) -> Answer {
    call.params.need("enable")?;
    let enabled = call.params.bool("enable").unwrap_or(false);
    apply(call, "hashes", |ids| Command::SetAutoManaged { ids, enabled })
}

pub fn toggle_sequential(call: &Call) -> Answer {
    toggle(call, |i| i.torrent.sequential, |ids, enabled| Command::SetSequential { ids, enabled })
}

pub fn toggle_first_last(call: &Call) -> Answer {
    toggle(call, |i| i.torrent.first_last_piece, |ids, enabled| Command::SetFirstLastPiece { ids, enabled })
}

/// 每一個各自切換：開著的關掉，關著的打開。
fn toggle(call: &Call, is_on: fn(&Item) -> bool, command: fn(Vec<TorrentId>, bool) -> Command) -> Answer {
    let items = several(call, "hashes")?;
    let (on, off): (Vec<_>, Vec<_>) = items.iter().partition(|i| is_on(i));
    for (group, enable) in [(on, false), (off, true)] {
        if !group.is_empty() {
            call.context.backend.execute(command(ids(group), enable))?;
        }
    }
    done()
}

pub fn set_super_seeding(call: &Call) -> Answer {
    call.params.need("value")?;
    let enabled = call.params.bool("value").unwrap_or(false);
    apply(call, "hashes", |ids| Command::SetSuperSeeding { ids, enabled })
}

fn limit(call: &Call) -> Result<u64, ApiError> {
    call.params.need("limit")?;
    Ok(call.params.number::<i64>("limit").unwrap_or(0).max(0) as u64)
}

pub fn set_download_limit(call: &Call) -> Answer {
    let limit = limit(call)?;
    apply(call, "hashes", |ids| Command::SetDownloadLimit { ids, limit })
}

pub fn set_upload_limit(call: &Call) -> Answer {
    let limit = limit(call)?;
    apply(call, "hashes", |ids| Command::SetUploadLimit { ids, limit })
}

/// 有給的才改；數值不對是錯誤，不能默默變成「預設」（qBittorrent `applyShareLimitsParams`）。
fn share_limits(p: &Params, mut limits: ShareLimits) -> Result<ShareLimits, ApiError> {
    let bad = |name: &str| ApiError::bad_params(format!("參數 {name} 的值不正確"));
    if p.get("ratioLimit").is_some() {
        let value = p.number::<f64>("ratioLimit").filter(|v| v.is_finite() && (*v >= 0.0 || *v == -1.0 || *v == -2.0));
        limits.ratio = ratio(Some(value.ok_or_else(|| bad("ratioLimit"))?));
    }
    for (name, to) in
        [("seedingTimeLimit", &mut limits.seeding_minutes), ("inactiveSeedingTimeLimit", &mut limits.inactive_minutes)]
    {
        if p.get(name).is_some() {
            let value = p.number::<i64>(name).filter(|v| *v >= -2 && *v <= u32::MAX.into());
            *to = minutes(Some(value.ok_or_else(|| bad(name))?));
        }
    }
    if let Some(mode) = p.get("shareLimitsMode") {
        limits.mode = app::parse_mode(mode).ok_or_else(|| bad("shareLimitsMode"))?;
    }
    if let Some(action) = p.get("shareLimitAction") {
        limits.action = app::parse_action(action).ok_or_else(|| bad("shareLimitAction"))?;
    }
    Ok(limits)
}

/// 舊的工具不會給後面兩個（2.12 以前沒有）：只改有給的。
pub fn set_share_limits(call: &Call) -> Answer {
    for name in ["ratioLimit", "seedingTimeLimit", "inactiveSeedingTimeLimit"] {
        call.params.need(name)?;
    }
    for item in several(call, "hashes")? {
        let limits = share_limits(call.params, item.torrent.share_limits)?;
        let ids = vec![item.torrent.id.clone()];
        call.context.backend.execute(Command::SetShareLimits { ids, limits })?;
    }
    done()
}

fn queue(call: &Call, command: fn(Vec<TorrentId>) -> Command) -> Answer {
    call.params.need("hashes")?;
    if !call.context.backend.queue_settings().is_some_and(|q| q.enabled) {
        return Err(ApiError::conflict("要先啟用 torrent 佇列"));
    }
    apply(call, "hashes", command)
}

pub fn queue_top(call: &Call) -> Answer {
    queue(call, Command::QueueTop)
}

pub fn queue_up(call: &Call) -> Answer {
    queue(call, Command::QueueUp)
}

pub fn queue_down(call: &Call) -> Answer {
    queue(call, Command::QueueDown)
}

pub fn queue_bottom(call: &Call) -> Answer {
    queue(call, Command::QueueBottom)
}

pub fn file_priority(call: &Call) -> Answer {
    let priority = match call.params.need("priority")?.trim() {
        "0" => DownloadPriority::Ignored,
        "1" => DownloadPriority::Normal,
        "6" => DownloadPriority::High,
        "7" => DownloadPriority::Maximum,
        _ => return Err(ApiError::bad_params("優先度要是 0、1、6 或 7")),
    };
    call.params.need("id")?;
    let item = one(call)?;
    if !item.torrent.has_metadata {
        return Err(ApiError::conflict("還沒有收到 metadata"));
    }
    let parse = |i: &str| i.parse::<usize>().map_err(|_| ApiError::bad_params("檔案編號要是整數"));
    let files = call.params.list("id").into_iter().map(parse).collect::<Result<Vec<_>, _>>()?;
    let known: BTreeSet<usize> = call.context.backend.files(&item.torrent.id).iter().map(|f| f.index).collect();
    if files.iter().any(|f| !known.contains(f)) {
        return Err(ApiError::conflict("沒有這個編號的檔案"));
    }
    if !files.is_empty() {
        let id = item.torrent.id.clone();
        call.context.backend.execute(Command::SetFilePriority { id, files, priority })?;
    }
    done()
}

// ───────────────────────────── 分類與標籤 ─────────────────────────────

pub fn set_category(call: &Call) -> Answer {
    let category = call.params.need("category")?.to_string();
    // 空白是取消分類；不存在的不會自動建立（同 qBittorrent）。
    if !category.is_empty() && !call.context.backend.categories().contains(&category) {
        return Err(ApiError::conflict("沒有這個分類"));
    }
    apply(call, "hashes", |ids| Command::SetCategory { ids, category })
}

fn save_category(call: &Call, category: String, mut paths: CategoryPaths, limits: ShareLimits) -> Answer {
    let p = call.params;
    if let Some(path) = p.get("savePath") {
        paths.save_path = path.trim().to_string();
    }
    if let Some(enabled) = p.get("downloadPathEnabled") {
        paths.download_path = match (enabled.is_empty(), p.bool("downloadPathEnabled")) {
            (true, _) => CategoryDownloadPath::Default,
            (_, Some(true)) => CategoryDownloadPath::Yes(p.text("downloadPath").trim().to_string()),
            (_, Some(false)) => CategoryDownloadPath::No,
            _ => return Err(ApiError::bad_params("參數 downloadPathEnabled 的值不正確")),
        };
    }
    let paths = category_paths::checked(paths)?;
    let limits = share_limits(p, limits)?;
    let b = &call.context.backend;
    b.execute(Command::SetCategoryShareLimits { category: category.clone(), limits })?;
    b.execute(Command::SetCategoryPaths { category, paths })?;
    done()
}

fn category_name(call: &Call) -> Result<String, ApiError> {
    match call.params.need("category")? {
        "" => Err(ApiError::bad_params("分類名稱不能是空白")),
        name => Ok(name.to_string()),
    }
}

pub fn create_category(call: &Call) -> Answer {
    let name = category_name(call)?;
    if !valid_category_name(&name) {
        return Err(ApiError::conflict("分類名稱不正確"));
    }
    if call.context.backend.categories().contains(&name) {
        return Err(ApiError::conflict("已經有這個分類了"));
    }
    save_category(call, name, CategoryPaths::default(), ShareLimits::default())
}

pub fn edit_category(call: &Call) -> Answer {
    let name = category_name(call)?;
    let b = &call.context.backend;
    if !b.categories().contains(&name) {
        return Err(ApiError::not_found("沒有這個分類"));
    }
    let paths = b.category_paths().remove(&name).unwrap_or_default();
    let limits = b.category_share_limits().and_then(|mut l| l.remove(&name)).unwrap_or_default();
    save_category(call, name, paths, limits)
}

pub fn remove_categories(call: &Call) -> Answer {
    let known = call.context.backend.categories();
    for name in split(call.params.need("categories")?, '\n') {
        // 移除上層時子分類一起移除，所以後面的可能已經不在了。
        if known.iter().any(|c| c == name) {
            call.context.backend.execute(Command::RemoveCategory(name.to_string()))?;
        }
    }
    done()
}

fn tag_list(call: &Call) -> Vec<String> {
    split(call.params.text("tags"), ',').into_iter().map(str::to_string).collect()
}

pub fn add_tags(call: &Call) -> Answer {
    call.params.need("tags")?;
    let tags = tag_list(call);
    if tags.is_empty() {
        return done();
    }
    apply(call, "hashes", |ids| Command::AddTags { ids, tags })
}

/// 沒有給標籤是全部拿掉。
pub fn remove_tags(call: &Call) -> Answer {
    let mut tags = tag_list(call);
    if tags.is_empty() {
        let used: BTreeSet<String> = several(call, "hashes")?.iter().flat_map(|i| i.torrent.tags.clone()).collect();
        tags = used.into_iter().collect();
    }
    apply(call, "hashes", |ids| Command::RemoveTags { ids, tags })
}

pub fn set_tags(call: &Call) -> Answer {
    call.params.need("tags")?;
    let wanted = tag_list(call);
    let extra: BTreeSet<String> = several(call, "hashes")?
        .iter()
        .flat_map(|i| i.torrent.tags.iter().filter(|t| !wanted.contains(t)).cloned().collect::<Vec<_>>())
        .collect();
    if !extra.is_empty() {
        apply(call, "hashes", |ids| Command::RemoveTags { ids, tags: extra.into_iter().collect() })?;
    }
    if wanted.is_empty() {
        return done();
    }
    apply(call, "hashes", |ids| Command::AddTags { ids, tags: wanted })
}

pub fn create_tags(call: &Call) -> Answer {
    call.params.need("tags")?;
    for tag in tag_list(call) {
        call.context.backend.execute(Command::CreateTag(tag))?;
    }
    done()
}

pub fn delete_tags(call: &Call) -> Answer {
    call.params.need("tags")?;
    for tag in tag_list(call) {
        call.context.backend.execute(Command::RemoveTag(tag))?;
    }
    done()
}

// ───────────────────────────── tracker、peer、HTTP 來源 ─────────────────────────────

pub fn add_trackers(call: &Call) -> Answer {
    let list = trackers::parse(call.params.need("urls")?);
    for item in several(call, "hash")? {
        let id = item.torrent.id.clone();
        call.context.backend.execute(Command::AddTrackers { id, trackers: list.clone() })?;
    }
    done()
}

pub fn edit_tracker(call: &Call) -> Answer {
    let p = call.params;
    let old = p.need("url")?;
    let item = one(call)?;
    if p.get("tier").is_some() {
        return Err(ApiError::bad_params("還不支援直接指定層級"));
    }
    let new = p.need("newUrl")?;
    let new = parse_tracker_url(new).map_err(|e| ApiError::bad_params(e.message()))?.to_string();
    let known = |url: &str| item.torrent.trackers.iter().any(|t| t.url == url);
    if !known(old) {
        return Err(ApiError::conflict("沒有這個 tracker"));
    }
    if new == old {
        return done();
    }
    if known(&new) {
        return Err(ApiError::conflict("已經有這個 tracker 了"));
    }
    call.context.backend.execute(Command::EditTracker { id: item.torrent.id.clone(), old: old.into(), new })?;
    done()
}

pub fn remove_trackers(call: &Call) -> Answer {
    let p = call.params;
    p.need("urls")?;
    let view = view(call);
    // `*` 是所有的 torrent。
    let hash = p.need("hash")?;
    let items = named(&view, if hash == "*" { "all" } else { hash });
    let wanted = p.list("urls");
    for item in items {
        let known = item.torrent.trackers.iter().map(|t| t.url.clone()).filter(|u| wanted.contains(&u.as_str()));
        let urls: Vec<String> = known.collect();
        if !urls.is_empty() {
            call.context.backend.execute(Command::RemoveTrackers { id: item.torrent.id.clone(), urls })?;
        }
    }
    done()
}

pub fn add_peers(call: &Call) -> Answer {
    call.params.need("peers")?;
    let given = call.params.list("peers");
    let peers: Vec<_> = given.iter().filter_map(|p| parse_peer_address(p)).collect();
    if peers.is_empty() {
        return Err(ApiError::bad_params("沒有正確的位址"));
    }
    let mut results = Object::new();
    for item in several(call, "hashes")? {
        let id = item.torrent.id.clone();
        let ok = call.context.backend.execute(Command::AddPeers { id, peers: peers.clone() }).is_ok();
        let added = if ok { peers.len() } else { 0 };
        let result = json!({ "added": added, "failed": given.len() - added });
        results.insert(item.torrent.id.0.clone(), result);
    }
    Ok(Reply::Json(results.into()))
}

fn web_seed(url: &str) -> Result<String, ApiError> {
    parse_web_seed_url(url).map_err(|e| ApiError::bad_params(e.message()))
}

pub fn add_web_seeds(call: &Call) -> Answer {
    call.params.need("urls")?;
    let urls = call.params.list("urls").into_iter().map(web_seed).collect::<Result<Vec<_>, _>>()?;
    call.context.backend.execute(Command::AddWebSeeds { id: one(call)?.torrent.id.clone(), urls })?;
    done()
}

pub fn remove_web_seeds(call: &Call) -> Answer {
    call.params.need("urls")?;
    let urls = call.params.list("urls").into_iter().map(web_seed).collect::<Result<Vec<_>, _>>()?;
    call.context.backend.execute(Command::RemoveWebSeeds { id: one(call)?.torrent.id.clone(), urls })?;
    done()
}

pub fn edit_web_seed(call: &Call) -> Answer {
    let (old, new) = (web_seed(call.params.need("origUrl")?)?, web_seed(call.params.need("newUrl")?)?);
    let id = one(call)?.torrent.id.clone();
    if old == new {
        return done();
    }
    let b = &call.context.backend;
    if !b.web_seeds(&id).iter().any(|s| s.url == old) {
        return Err(ApiError::conflict("沒有這個 HTTP 來源"));
    }
    b.execute(Command::RemoveWebSeeds { id: id.clone(), urls: vec![old] })?;
    b.execute(Command::AddWebSeeds { id, urls: vec![new] })?;
    done()
}
