// qbt-rs — librqbit 後端：librqbit 的狀態 → 介面用的資料
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 「一般」分頁的分塊圖最多送幾格給 GUI（再多畫面也分不出來）。
pub(super) const MAX_PIECE_CELLS: usize = 4096;

/// 介面上的優先度 → libtorrent／qBittorrent 的數值（0 不下載、1 一般、6 高、7 最高）。
pub(super) fn priority_level(priority: DownloadPriority) -> Option<u8> {
    match priority {
        DownloadPriority::Ignored => Some(0),
        DownloadPriority::Normal => Some(1),
        DownloadPriority::High => Some(6),
        DownloadPriority::Maximum => Some(7),
        DownloadPriority::Mixed => None,
    }
}

/// 數值 → 介面上的優先度（2–5 在 libtorrent 也存在，qBittorrent 顯示成「一般」）。
pub(super) fn priority_from_level(level: u8) -> DownloadPriority {
    match level {
        0 => DownloadPriority::Ignored,
        6 => DownloadPriority::High,
        7.. => DownloadPriority::Maximum,
        _ => DownloadPriority::Normal,
    }
}

/// qBittorrent 的分享率（`TorrentImpl::realRatio`）：下載量不到已完成量的 1% 時改用已完成量當分母
/// （例如直接做種現成的檔案），兩者都是 0 時為 0，只有上傳時是「無限」。
pub(super) fn real_ratio(uploaded: u64, downloaded: u64, completed: u64) -> f64 {
    let download = if (downloaded as f64) < completed as f64 * 0.01 { completed } else { downloaded };
    if download == 0 {
        return if uploaded == 0 { 0.0 } else { MAX_RATIO };
    }
    (uploaded as f64 / download as f64).min(MAX_RATIO)
}

/// 把分塊壓縮成最多 `max` 格：每格只有「全部都有」才算有。
pub(super) fn downsample_pieces(have: &[bool], max: usize) -> Vec<bool> {
    if have.len() <= max || max == 0 {
        return have.to_vec();
    }
    (0..max)
        .map(|i| {
            let start = i * have.len() / max;
            let end = ((i + 1) * have.len() / max).max(start + 1);
            have[start..end].iter().all(|b| *b)
        })
        .collect()
}

/// qBittorrent 的 peer 旗標（`PeerInfo::determineFlags`，src/base/bittorrent/peerinfo.cpp）：
/// 回傳（以空白分隔的旗標, 每行一個「旗標 = 說明」）。choke 狀態來自 fork 的 choker（上傳 slot 與
/// optimistic unchoke，照 libtorrent）；沒有 S（snubbed）與 NAT 打洞（h）。
pub(super) fn peer_flags(f: &librqbit::PeerFlags, utp: bool) -> (String, String) {
    let mut flags: Vec<(char, &str)> = Vec::new();
    if f.interesting {
        flags.push(if f.remote_choked {
            ('d', "想下載，但對方不傳（我方感興趣、對方 choke）")
        } else {
            ('D', "正在下載（我方感興趣、對方 unchoke）")
        });
    }
    if f.remote_interested {
        flags.push(if f.choked {
            ('u', "對方想下載，但我方不傳（對方感興趣、我方 choke）")
        } else {
            ('U', "正在上傳（對方感興趣、我方 unchoke）")
        });
    }
    if !f.remote_choked && !f.interesting {
        flags.push(('K', "對方 unchoke，但我方不感興趣"));
    }
    if !f.choked && !f.remote_interested {
        flags.push(('?', "我方 unchoke，但對方不感興趣"));
    }
    if f.optimistic {
        flags.push(('O', "optimistic unchoke（輪流給沒有上傳 slot 的 peer 機會）"));
    }
    if f.incoming {
        flags.push(('I', "對方連進來的連線"));
    }
    if f.from_dht {
        flags.push(('H', "從 DHT 找到的 peer"));
    }
    if f.from_pex {
        flags.push(('X', "從 peer 交換（PEX）找到的 peer"));
    }
    if f.from_lsd {
        flags.push(('L', "從區域網路（LSD）找到的 peer"));
    }
    if f.rc4_encrypted {
        flags.push(('E', "整條連線都加密"));
    }
    if f.plaintext_encrypted {
        flags.push(('e', "只有握手加密"));
    }
    if utp {
        flags.push(('P', "μTP"));
    }
    let text = flags.iter().map(|(c, _)| c.to_string()).collect::<Vec<_>>().join(" ");
    let description = flags.iter().map(|(c, d)| format!("{c} = {d}")).collect::<Vec<_>>().join("\n");
    (text, description)
}

/// 這個 torrent 達到分享限制時，回傳要做的動作與紀錄文字。
pub(super) fn share_limit_reached(
    global: &ShareLimits,
    meta: &TorrentMeta,
    stats: &librqbit::TorrentStats,
    t: &TorrentSnapshot,
) -> Option<(ShareLimitAction, &'static str)> {
    let limits = meta.share_limits.resolve(global);
    let status = ShareStatus {
        finished: stats.finished,
        forced: meta.forced,
        ratio: t.ratio,
        seeding_secs: meta.seeding_secs,
        inactive_secs: t.time_since_activity_secs,
    };
    share_limits::check(&limits, &status).map(|reached| (limits.action, reached.describe()))
}

/// 外部程式的變數（qBittorrent `runExternalProgram` 用的 torrent 資料）。
pub(super) fn run_info(handle: &Handle, t: &TorrentSnapshot, info: Option<&StaticInfo>) -> crate::autorun::RunInfo {
    let output = handle.output_folder();
    let (file_count, single) =
        handle.with_metadata(|m| (m.file_infos.len(), !m.info.info().is_multi_file())).unwrap_or((0, true));
    let first_file = handle.with_metadata(|m| m.file_infos.first().map(|f| f.relative_filename.clone())).ok().flatten();
    // 單一檔案：內容路徑是那個檔案、沒有根目錄；多檔案：兩者都是 torrent 的資料夾。
    let (content_path, root_path) = match (single, first_file) {
        (true, Some(file)) => (output.join(file).display().to_string(), String::new()),
        _ => (output.display().to_string(), output.display().to_string()),
    };
    crate::autorun::RunInfo {
        name: t.name.clone(),
        category: t.category.clone(),
        tags: t.tags.iter().cloned().collect(),
        content_path,
        root_path,
        save_path: handle.save_path().display().to_string(),
        file_count,
        total_size: t.total_size,
        current_tracker: t.current_tracker.clone(),
        info_hash_v1: t.info_hash_v1.clone(),
        info_hash_v2: t.info_hash_v2.clone(),
        id: t.id.0.clone(),
        comment: info.map(|i| i.comment.clone()).unwrap_or_default(),
    }
}

/// torrent 檔裡不會變的資訊。還沒有 metadata 時回傳 `None`。
pub(super) fn static_info(handle: &Handle) -> Option<StaticInfo> {
    handle
        .with_metadata(|m| {
            let lengths = m.info.lengths();
            let mut info = StaticInfo {
                total_size: lengths.total_length(),
                piece_count: lengths.total_pieces(),
                piece_length: lengths.default_piece_length() as u64,
                is_private: m.info.info().private,
                v2_only: m.info.is_v2_only(),
                info_hash_v2: m.info_hash_v2.map(|h| h.as_string()),
                ..StaticInfo::default()
            };
            if let Ok(torrent) = librqbit::torrent_from_bytes(&m.torrent_bytes) {
                let text = |b: &Option<librqbit::ByteBuf<'_>>| {
                    b.as_ref().map(|b| String::from_utf8_lossy(b.as_ref()).into_owned()).unwrap_or_default()
                };
                info.comment = text(&torrent.comment);
                info.created_by = text(&torrent.created_by);
                info.created_on = torrent.creation_date.map(|d| d as i64);
            }
            info
        })
        .ok()
}

/// 一個 tracker 的狀態（fork 的 TrackerStatus）→ Tracker 分頁的一列。
pub(super) fn tracker_entry(
    tracker: librqbit::Tracker,
    status: &librqbit::TrackerStatus,
    now: Instant,
) -> TrackerEntry {
    use librqbit::TrackerStatusState as S;
    TrackerEntry {
        url: tracker.url.into(),
        tier: tracker.tier,
        updating: status.state == S::Updating,
        state: match status.state {
            S::NotContacted | S::Updating => TrackerState::NotContacted,
            S::Working => TrackerState::Working,
            S::TrackerError => TrackerState::TrackerError,
            S::NotWorking => TrackerState::NotWorking,
        },
        // tracker 自己回覆的訊息（拒絕原因、警告）照原文顯示，同 qBittorrent；連不上時的錯誤是
        // 程式內部的英文字串，改成「發生什麼事＋怎麼處理」（CLAUDE.md §8）。
        message: match status.state {
            S::NotWorking => {
                "連不上這個 tracker，稍後會自動重試；如果一直這樣，請確認網路連線或改用其他 tracker".into()
            }
            _ => status.message.clone().unwrap_or_default(),
        },
        num_peers: status.peers,
        num_seeds: status.seeders,
        num_leeches: status.leechers,
        num_downloaded: status.downloaded,
        next_announce_secs: status.next_announce.map(|t| t.saturating_duration_since(now).as_secs()),
        min_announce_secs: status.min_interval.map(|d| d.as_secs()),
        endpoints: Vec::new(),
    }
}

/// 把 librqbit 的狀態翻成列表上的一列。
// 參數都是同一個 torrent 的不同來源（引擎、資料庫、速率、全域設定），合成一個 struct 只是換個地方列。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_snapshot(
    handle: &Handle,
    stats: &librqbit::TorrentStats,
    meta: &TorrentMeta,
    info: Option<&StaticInfo>,
    queued: bool,
    // 平滑過的 (下載, 上傳) bytes/s。
    rates: (u64, u64),
    // 這次執行期間的 (下載, 上傳) 位元組。
    session: (u64, u64),
    global_limits: &ShareLimits,
) -> TorrentSnapshot {
    let hash = handle.info_hash().as_string();
    let has_metadata = handle.metadata.load().is_some();
    let name = meta
        .name_override
        .clone()
        .filter(|n| !n.trim().is_empty())
        .or_else(|| handle.name())
        .unwrap_or_else(|| hash.clone());

    let (download_rate, upload_rate) = rates;
    let (live_peers, live_seeders, fetched) = match &stats.live {
        Some(live) => {
            (live.snapshot.peer_stats.live, live.snapshot.peer_stats.live_seeders, live.snapshot.fetched_bytes)
        }
        None => (0, 0, 0),
    };
    // 「停止」看使用者的意圖；引擎因為佇列而暫停的不算停止，而是「佇列中」。
    let engine_paused =
        matches!(stats.state, TorrentStatsState::Paused | TorrentStatsState::Initializing { paused: true });
    let stopped = meta.user_stopped.unwrap_or(engine_paused);
    let running = matches!(stats.state, TorrentStatsState::Live);
    let (download_rate, upload_rate) = if running { (download_rate, upload_rate) } else { (0, 0) };

    let state = derive_state(&StateInputs {
        // 搬移中 librqbit 的狀態是暫時的錯誤狀態，要先判斷搬移（derive_state 裡搬移優先於錯誤）。
        moving: handle.is_moving(),
        has_error: matches!(stats.state, TorrentStatsState::Error)
            && !stats.error.as_deref().is_some_and(is_transient_engine_error),
        has_metadata,
        stopped,
        queued,
        forced: meta.forced && !stopped,
        checking_files: matches!(stats.state, TorrentStatsState::Initializing { .. }),
        finished: stats.finished,
        was_finished: meta.completed_on.is_some(),
        download_rate,
        upload_rate,
        ..StateInputs::default()
    });

    let mut t = TorrentSnapshot::new(TorrentId(hash.clone()), name, state);
    t.stopped = stopped;
    t.error_message = if handle.is_moving() || stats.error.as_deref().is_some_and(is_transient_engine_error) {
        String::new()
    } else {
        stats.error.as_deref().map(friendly_engine_error).unwrap_or_default()
    };
    t.has_metadata = has_metadata;
    t.is_private = info.is_some_and(|i| i.is_private);
    t.queue_position = meta.queue_position;

    t.wanted_size = stats.total_bytes;
    t.total_size = info.map(|i| i.total_size).unwrap_or(stats.total_bytes);
    t.completed_size = stats.progress_bytes;
    t.remaining_size = stats.total_bytes.saturating_sub(stats.progress_bytes);
    t.progress = if stats.total_bytes > 0 {
        (stats.progress_bytes as f64 / stats.total_bytes as f64).min(1.0)
    } else if stats.finished {
        1.0
    } else {
        0.0
    };

    t.seeds_connected = live_seeders;
    t.leechers_connected = live_peers.saturating_sub(live_seeders);
    t.download_rate = download_rate;
    t.upload_rate = upload_rate;
    t.eta_secs = if !stats.finished && download_rate > 0 { t.remaining_size / download_rate } else { MAX_ETA_SECS };
    t.ratio = real_ratio(stats.uploaded_bytes, fetched, stats.progress_bytes);
    let months = meta.active_secs as f64 / (30.0 * 86_400.0);
    t.popularity = if months > 0.0 { t.ratio / months } else { 0.0 };

    t.category = meta.category.clone();
    t.tags = meta.tags.clone();
    t.added_on = meta.added_on;
    t.completed_on = meta.completed_on;
    t.created_on = info.and_then(|i| i.created_on);

    // Tracker 狀態（fork 補上的）：每次宣告與 scrape 的結果。從來沒有執行過的 torrent 還沒有紀錄，
    // 這時只列出網址、狀態是「尚未聯絡」。
    // 狀態照網址排序，清單照層級。
    let statuses = handle.tracker_statuses();
    let now = Instant::now();
    t.trackers = handle
        .trackers()
        .into_iter()
        .map(|t| match statuses.binary_search_by(|(u, _)| u.as_str().cmp(t.url.as_str())) {
            Ok(i) => tracker_entry(t, &statuses[i].1, now),
            Err(_) => TrackerEntry { url: t.url.into(), tier: t.tier, ..TrackerEntry::default() },
        })
        .collect();
    // 同 qBittorrent：括號裡的整個 swarm 數量取各 tracker 回報的最大值。
    t.seeds_total = t.trackers.iter().filter_map(|e| e.num_seeds).max();
    t.leechers_total = t.trackers.iter().filter_map(|e| e.num_leeches).max();
    t.current_tracker =
        t.trackers.iter().find(|e| e.state == TrackerState::Working).map(|e| e.url.clone()).unwrap_or_default();
    t.next_announce_secs = t.trackers.iter().filter_map(|e| e.next_announce_secs).min().unwrap_or(0);

    // librqbit 的計數每次開始都歸零；累計量由 App 層加總（見 State::transfer_seen）。
    t.total_downloaded = meta.total_downloaded;
    t.total_uploaded = meta.total_uploaded;
    (t.session_downloaded, t.session_uploaded) = session;
    t.download_limit = meta.download_limit;
    t.upload_limit = meta.upload_limit;
    t.sequential = meta.sequential;
    t.first_last_piece = meta.first_last_piece;
    t.super_seeding = meta.super_seeding;
    t.share_limits = meta.share_limits;
    // 同 qBittorrent 的「分享率上限」欄：生效的值（個別設定是「預設」時用全域的）。
    t.ratio_limit = meta.share_limits.resolve(global_limits).ratio.value();
    t.time_since_activity_secs = meta.last_activity.map(|at| (now_unix() - at).max(0) as u64);
    // 可得性：libtorrent 的 distributed copies（連線中的 peer 加上自己）；沒在執行時沒有資料。
    t.availability = handle.distributed_copies();
    t.active_time_secs = meta.active_secs;
    t.seeding_time_secs = meta.seeding_secs;

    // qBittorrent 的「儲存路徑」不含多檔案 torrent 的內容資料夾。
    // 未完成時放在另一個路徑的：儲存路徑是完成後要搬去的地方，「未完成的路徑」是目前的位置。
    match &meta.move_on_finish {
        Some(target) => {
            t.save_path = target.clone();
            t.download_path = handle.save_path().display().to_string();
        }
        None => t.save_path = handle.save_path().display().to_string(),
    }
    t.auto_managed = meta.auto_managed;
    t.dht_disabled = meta.dht_disabled;
    t.pex_disabled = meta.pex_disabled;
    t.lsd_disabled = meta.lsd_disabled;
    t.info_hash_v1 = (!info.is_some_and(|i| i.v2_only)).then_some(hash);
    t.info_hash_v2 = info.and_then(|i| i.info_hash_v2.clone());
    t
}
