// qbt-rs — librqbit 後端：每秒輪詢：讀取引擎的狀態、排程、分享限制、完成後的動作
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 累計時間與傳輸量多久寫回資料庫一次。執行中的 torrent 每秒都在變，寫太勤會一直用到硬碟（qBittorrent
/// 的統計是 15 分鐘、續傳資料是 60 分鐘）；正常結束時另外會存，只有當掉才會少算這段時間。
pub(super) const TIMES_FLUSH_EVERY: Duration = Duration::from_secs(5 * 60);
/// 兩次輪詢間隔超過這麼久就不算進啟用時間（例如電腦休眠）。
pub(super) const MAX_TICK: Duration = Duration::from_secs(5);

/// 讓 torrent 的 HTTP 來源和 `list` 一樣：少的加上、多的移除。
pub(super) fn apply_web_seed_list(handle: &Handle, list: &[String]) {
    let wanted: Vec<reqwest::Url> = list.iter().filter_map(|u| reqwest::Url::parse(u).ok()).collect();
    for url in handle.shared().web_seeds.urls() {
        if !wanted.contains(&url) {
            handle.remove_web_seed(&url);
        }
    }
    for url in wanted {
        handle.add_web_seed(url);
    }
}

/// 這次輪詢讀到的一個 torrent。
pub(super) struct Item {
    pub(super) hash: String,
    pub(super) handle: Handle,
    pub(super) stats: librqbit::TorrentStats,
}

impl Item {
    fn name(&self) -> String {
        self.handle.name().unwrap_or_else(|| self.hash.clone())
    }
}

fn log_torrent(what: &str, item: &Item) {
    crate::log::log_msg(format!("{what}「{}」", item.name()), crate::log::MsgType::Normal);
}

/// IP 過濾擋下的使用者寫進執行紀錄的「封鎖的 IP」（qBittorrent handlePeerBlockedAlert）。
fn log_blocked_peers(engine: &Engine) {
    for blocked in engine.session.take_blocked_peers() {
        let reason = match blocked.kind {
            librqbit::BlockedPeerKind::Incoming => "IP 過濾（連入）",
            librqbit::BlockedPeerKind::Outgoing => "IP 過濾（連出）",
            librqbit::BlockedPeerKind::Disconnected => "IP 過濾（已中斷連線）",
        };
        crate::log::add_peer(blocked.addr.ip().to_canonical().to_string(), true, reason);
    }
}

/// 把資料庫裡的設定交給引擎：librqbit 不保存這些，以資料庫為準。清單類的啟動後設定一次，其他的
/// 不一樣才設定。
fn apply_stored_settings(engine: &Engine, state: &mut State, hash: &str, handle: &Handle) {
    let Some(meta) = state.meta.get(hash) else { return };
    let runtime = state.runtime.entry(hash.to_string()).or_default();
    if runtime.engine_id != Some(handle.id()) {
        *runtime = Runtime { engine_id: Some(handle.id()), ..Runtime::default() };
    }
    if runtime.info.is_none() {
        runtime.info = static_info(handle);
    }
    if !runtime.lists_applied {
        runtime.lists_applied = true;
        if let Some(list) = &meta.web_seeds {
            apply_web_seed_list(handle, list);
        }
        if let Some(list) = &meta.trackers {
            engine.session.set_trackers(handle, list.iter().filter_map(|u| reqwest::Url::parse(u).ok()));
        }
        if meta.dht_disabled || meta.pex_disabled || meta.lsd_disabled {
            let (dht, pex, lsd) = (!meta.dht_disabled, !meta.pex_disabled, !meta.lsd_disabled);
            engine.session.set_peer_discovery(handle, dht, pex, lsd);
        }
    }
    if !runtime.priorities_applied {
        // 長度不符（例如 metadata 還沒到）時 fork 會拒絕；下一次輪詢再試。
        runtime.priorities_applied =
            meta.file_priorities.is_none() || handle.set_file_priorities(meta.file_priorities.clone()).is_ok();
    }
    let limits = librqbit::limits::LimitsConfig {
        download_bps: limit_to_nonzero(meta.download_limit),
        upload_bps: limit_to_nonzero(meta.upload_limit),
    };
    if handle.ratelimits() != limits {
        handle.set_ratelimits(limits);
    }
    if handle.sequential_download() != meta.sequential {
        handle.set_sequential_download(meta.sequential);
    }
    if handle.first_last_piece_priority() != meta.first_last_piece {
        handle.set_first_last_piece_priority(meta.first_last_piece);
    }
    if handle.super_seeding() != meta.super_seeding {
        handle.set_super_seeding(meta.super_seeding);
    }
}

/// 累計傳輸量與平滑速率：每秒取一次累計位元組數（libtorrent 的算法，見 rate.rs）。
fn count_transfer(state: &mut State, item: &Item, now: Instant) {
    let (Some(meta), Some(runtime)) = (state.meta.get_mut(&item.hash), state.runtime.get_mut(&item.hash)) else {
        return;
    };
    let live = item.stats.live.as_ref();
    let (fetched, uploaded) = live.map_or((0, 0), |l| (l.snapshot.fetched_bytes, l.snapshot.uploaded_bytes));
    let (seen_fetched, seen_uploaded) = std::mem::replace(&mut runtime.transfer_seen, (fetched, uploaded));
    let delta = |now: u64, seen: u64| if now >= seen { now - seen } else { now };
    let (df, du) = (delta(fetched, seen_fetched), delta(uploaded, seen_uploaded));
    if df > 0 || du > 0 {
        meta.total_downloaded += df;
        meta.total_uploaded += du;
        meta.last_activity = Some(now_unix());
        runtime.session_transfer.0 += df;
        runtime.session_transfer.1 += du;
    }
    if live.is_some() && matches!(item.stats.state, TorrentStatsState::Live) {
        runtime.rates.sample(fetched, uploaded, now);
    } else {
        runtime.rates.reset();
    }
}

/// 更新快照（只有內容真的改變的才換新的版本號）。回傳達到分享限制的 torrent（同 qBittorrent
/// `processTorrentShareLimits`）。
fn update_snapshots<'a>(
    state: &mut State,
    items: &'a [Item],
    should_run: &HashSet<String>,
) -> Vec<(&'a Item, ShareLimitAction, &'static str)> {
    let default_meta = TorrentMeta::default();
    let mut reached = Vec::new();
    for item in items {
        let Item { hash, handle, stats } = item;
        let meta = state.meta.get(hash).unwrap_or(&default_meta);
        let queued = !should_run.contains(hash)
            && !meta.user_stopped.unwrap_or(false)
            && !matches!(stats.state, TorrentStatsState::Error);
        let runtime = state.runtime.get(hash);
        let rates = runtime.map(|r| r.rates.get()).unwrap_or_default();
        let session = runtime.map(|r| r.session_transfer).unwrap_or_default();
        let info = runtime.and_then(|r| r.info.as_ref());
        // torrent 的「預設」用分類的設定，分類的「預設」再往上找（qBittorrent `effectiveShareLimits`）。
        let limits = share_limits::category_limits(&meta.category, &state.category_limits, &state.share_limits);
        let snapshot = build_snapshot(handle, stats, meta, info, queued, rates, session, &limits);
        if let Some((action, why)) = share_limit_reached(&limits, meta, stats, &snapshot) {
            reached.push((item, action, why));
        }
        if state.snapshots.get(hash).is_none_or(|(old, _)| *old != snapshot) {
            let revision = state.bump();
            state.snapshots.insert(hash.clone(), (snapshot, revision));
        }
    }
    reached
}

/// 清掉已經移除的 torrent 的資料，並記下來讓 GUI 下次輪詢時知道。
fn forget_removed(state: &mut State, items: &[Item]) {
    /// 移除紀錄只需要保留到 GUI 下次輪詢；留最近的一些就夠了。
    const KEEP_REMOVED: usize = 4096;
    let seen: HashSet<&str> = items.iter().map(|i| i.hash.as_str()).collect();
    let gone: Vec<String> = state.snapshots.keys().filter(|h| !seen.contains(h.as_str())).cloned().collect();
    for hash in gone {
        state.snapshots.remove(&hash);
        state.runtime.remove(&hash);
        state.peer_counters.retain(|(h, _), _| h != &hash);
        let revision = state.bump();
        state.removed.push((revision, TorrentId(hash)));
    }
    let excess = state.removed.len().saturating_sub(KEEP_REMOVED);
    state.removed.drain(..excess);
}

impl LibrqbitBackend {
    /// 讀取 librqbit 的狀態，更新快取的快照（只有內容真的改變的才會換新的版本號）。
    pub(super) fn refresh(&self, engine: &Engine, state: &mut State) {
        // 結束中：session 正在暫停所有 torrent，這時排程會以為有空位又把它們開始。
        if self.shared.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        log_blocked_peers(engine);
        self.follow_speed_schedule(state);
        let now = Instant::now();
        let tick = state.last_tick.map(|t| now.saturating_duration_since(t)).filter(|d| *d <= MAX_TICK);
        state.last_tick = Some(now);

        let handles: Vec<Handle> =
            engine.session.with_torrents(|iter| iter.map(|(_, handle)| Arc::clone(handle)).collect());
        let handles: Vec<Handle> =
            handles.into_iter().filter(|h| !state.is_arriving(&h.info_hash().as_string())).collect();
        let mut finished = Vec::new();
        let items: Vec<Item> =
            handles.into_iter().map(|handle| self.read_torrent(engine, state, handle, tick, &mut finished)).collect();

        let should_run = self.run_queue(engine, state, &items);
        for item in &items {
            count_transfer(state, item, now);
        }
        let counters = engine.session.stats_snapshot().counters;
        state.session_rates.sample(counters.fetched_bytes, counters.uploaded_bytes, now);

        for (item, action, why) in update_snapshots(state, &items, &should_run) {
            self.apply_share_limit_action(engine, state, &item.hash, &item.handle, action, why);
        }
        self.handle_finished(engine, state, &items, finished);
        self.handle_added(state, &items);
        forget_removed(state, &items);

        if now.saturating_duration_since(state.last_flush) >= TIMES_FLUSH_EVERY {
            state.last_flush = now;
            state.save_times();
            // 歷來的上傳、下載量（同 qBittorrent 定期存 Stats/AllStats）。
            save_all_time(state, &counters);
        }
    }

    /// 替代速率的排程（qBittorrent `BandwidthScheduler`：只在進出時段時切換）。
    fn follow_speed_schedule(&self, state: &mut State) {
        if !state.scheduler {
            return;
        }
        let local = chrono::Local::now().naive_local();
        let schedule = state.schedule;
        let Some(alt) = schedule.transition(&mut state.scheduled_alt, local.date(), local.time()) else { return };
        if state.limits.alt_enabled != alt {
            state.limits.alt_enabled = alt;
            state.persist(|store| store.set_setting("alt_speed_enabled", u8::from(alt)));
            self.shared.apply_limits(state.limits);
        }
    }

    /// 讀一個 torrent 的狀態，並補齊 App 層的資料。剛下載完成的加進 `finished`。
    fn read_torrent(
        &self,
        engine: &Engine,
        state: &mut State,
        handle: Handle,
        tick: Option<Duration>,
        finished: &mut Vec<String>,
    ) -> Item {
        let hash = handle.info_hash().as_string();
        // librqbit 從上次的續傳狀態恢復、但資料庫裡沒有的 torrent：補一筆。從舊版資料升上來、還不知道
        // 是不是使用者停止的：依引擎目前的暫停意圖決定一次。
        let known = state.meta.contains_key(&hash);
        let meta = state
            .meta
            .entry(hash.clone())
            .or_insert_with(|| TorrentMeta { added_on: Some(now_unix()), ..TorrentMeta::default() });
        if !known || meta.user_stopped.is_none() {
            meta.user_stopped.get_or_insert_with(|| handle.is_paused());
            state.save_meta(&hash);
        }
        apply_stored_settings(engine, state, &hash, &handle);

        let stats = handle.stats();
        let item = Item { hash, handle, stats };
        let (Some(meta), Some(runtime)) = (state.meta.get_mut(&item.hash), state.runtime.get_mut(&item.hash)) else {
            return item;
        };
        let stats = &item.stats;
        // 「完成時重新檢查」：記下上次檢查後有沒有下載過（同 qBittorrent 的 m_unchecked）。
        match stats.state {
            TorrentStatsState::Initializing { .. } => runtime.unchecked = false,
            TorrentStatsState::Live if !stats.finished => runtime.unchecked = true,
            _ => {}
        }
        if let Some(raw) = stats.error.as_ref().filter(|e| !is_transient_engine_error(e)) {
            if runtime.logged_error.as_ref() != Some(raw) {
                eprintln!("torrent {} 的引擎錯誤：{raw}", item.hash);
                runtime.logged_error = Some(raw.clone());
            }
        }
        // 累計啟用與做種時間（只在引擎真的在跑的時候算）。
        if let (Some(tick), TorrentStatsState::Live) = (tick, &stats.state) {
            let secs = tick.as_secs_f64().round() as u64;
            meta.active_secs += secs;
            if stats.finished {
                meta.seeding_secs += secs;
            }
        }
        // 停止條件「檔案檢查完成時」：第一次檢查完（不再是 Initializing）就停止（qBittorrent
        // `handleTorrentChecked`）。
        let checked = runtime.stop_after_check && !matches!(stats.state, TorrentStatsState::Initializing { .. });
        if checked {
            runtime.stop_after_check = false;
            meta.user_stopped = Some(true);
            meta.forced = false;
            log_torrent("檔案檢查完成，依停止條件停止 torrent", &item);
        }
        // 第一次完成。「完成時重新檢查」（qBittorrent `TorrentImpl::handleTorrentFinished`）：檢查完、還是
        // 完成的才算完成；檢查期間不記完成時間，也不執行「完成時」的動作。
        let mut done = stats.finished && meta.completed_on.is_none();
        if done && state.downloads.recheck_on_completion && std::mem::take(&mut runtime.unchecked) {
            log_torrent("torrent 下載完成，依設定重新檢查", &item);
            self.recheck_finished(engine, &item);
            done = false;
        }
        // 記下完成時間；未完成時放在另一個路徑的要搬到儲存路徑，再執行「完成時」的外部程式（同
        // qBittorrent：搬移完成後才算完成，見 `handle_finished`）。
        if done {
            meta.completed_on = Some(now_unix());
            log_torrent("torrent 下載完成", &item);
            finished.push(item.hash.clone());
        }
        if checked || done {
            state.save_meta(&item.hash);
        }
        item
    }

    fn recheck_finished(&self, engine: &Engine, item: &Item) {
        let session = Arc::clone(&engine.session);
        let target = Arc::clone(&item.handle);
        let name = item.name();
        self.shared.spawn(async move {
            session.recheck(&target).await.map_err(|e| {
                BackendError::new(format!("完成時無法重新檢查「{name}」"), "可以在右鍵選單手動「強制重新檢查」")
                    .with_detail(format!("{e:#}"))
            })
        });
    }

    /// 佇列：重新編號、決定哪些該執行，並讓引擎的狀態符合。回傳該執行的 torrent。
    fn run_queue(&self, engine: &Engine, state: &mut State, items: &[Item]) -> HashSet<String> {
        let entries: Vec<QueueEntry> = items
            .iter()
            .map(|Item { hash, stats, .. }| {
                let meta = state.meta.get(hash);
                QueueEntry {
                    id: hash.clone(),
                    user_stopped: meta.and_then(|m| m.user_stopped).unwrap_or(false),
                    forced: meta.is_some_and(|m| m.forced),
                    finished: stats.finished,
                    errored: matches!(stats.state, TorrentStatsState::Error),
                    queue_position: meta.map(|m| m.queue_position).unwrap_or_default(),
                    added_on: meta.and_then(|m| m.added_on).unwrap_or(0),
                }
            })
            .collect();
        let mut moved = Vec::new();
        for (entry, position) in entries.iter().zip(queue::renumber(&entries)) {
            if let Some(meta) = state.meta.get_mut(&entry.id) {
                if meta.queue_position != position {
                    meta.queue_position = position;
                    moved.push((entry.id.clone(), position));
                }
            }
        }
        if !moved.is_empty() {
            state.persist(|store| store.save_queue_positions(&moved));
        }
        let should_run = queue::schedule(&state.queue, &entries);

        for Item { hash, handle, stats } in items {
            // 檢查中的不動：librqbit 在檢查時暫停會中斷檢查。
            let start = match stats.state {
                TorrentStatsState::Live if !should_run.contains(hash) => false,
                TorrentStatsState::Paused if should_run.contains(hash) => true,
                _ => continue,
            };
            if !state.pending_ops.insert(hash.clone()) {
                continue;
            }
            let session = Arc::clone(&engine.session);
            let shared = Arc::clone(&self.shared);
            let (hash, handle) = (hash.clone(), Arc::clone(handle));
            self.shared.spawn(async move {
                let result = if start { session.unpause(&handle).await } else { session.pause(&handle).await };
                shared.lock().pending_ops.remove(&hash);
                result.map_err(|e| {
                    let what = if start { "無法開始這個 torrent" } else { "無法停止這個 torrent" };
                    BackendError::new(what, "請稍後再試一次").with_detail(format!("{e:#}"))
                })
            });
        }
        should_run
    }

    /// 剛下載完成的 torrent：要搬到儲存路徑的先搬，再執行「完成時」的外部程式。
    pub(super) fn handle_finished(&self, engine: &Engine, state: &mut State, items: &[Item], finished: Vec<String>) {
        for hash in finished {
            let Some(Item { handle, .. }) = items.iter().find(|i| i.hash == hash) else { continue };
            let program = state.downloads.run_on_finished_enabled.then(|| state.downloads.run_on_finished.clone());
            let target = state.meta.get_mut(&hash).and_then(|m| m.move_on_finish.take());
            self.send_finished_mail(state, &hash, handle, target.as_deref());
            let mut info = state.snapshots.get(&hash).map(|(t, _)| run_info(handle, t, state.info(&hash)));
            match target {
                None => {
                    if let (Some(program), Some(info)) = (program, info) {
                        self.run_program(state, &program, &info);
                    }
                }
                Some(target) => {
                    state.save_meta(&hash);
                    if let Some(info) = info.as_mut() {
                        info.retarget(&target);
                    }
                    let session = Arc::clone(&engine.session);
                    let handle = Arc::clone(handle);
                    let shared = Arc::clone(&self.shared);
                    self.shared.runtime.spawn(async move {
                        let moved = session.move_storage(&handle, PathBuf::from(&target)).await;
                        let mut state = shared.lock();
                        match moved {
                            Ok(()) => {
                                crate::log::log_msg(
                                    format!(
                                        "已把下載完成的 torrent「{}」搬到儲存路徑「{target}」",
                                        handle.name().unwrap_or_default()
                                    ),
                                    crate::log::MsgType::Normal,
                                );
                                if let (Some(program), Some(info)) = (program, info) {
                                    if let Err(e) = crate::autorun::run(&program, &info) {
                                        state.push_error(external_program_error(e));
                                    }
                                }
                            }
                            Err(e) => state.push_error(
                                BackendError::new(
                                    "下載完成了，但無法搬到儲存路徑，檔案還在未完成的資料夾",
                                    "請確認儲存路徑可以寫入、空間足夠，再用「搬移儲存位置」手動搬移",
                                )
                                .with_detail(format!("{e:#}")),
                            ),
                        }
                    });
                }
            }
        }
    }

    /// 下載完成時寄電子郵件通知（qBittorrent `Application::torrentFinished` 的 sendNotificationEmail）。
    /// 在背景寄，結果寫進執行紀錄。
    pub(super) fn send_finished_mail(&self, state: &State, hash: &str, handle: &Handle, target: Option<&str>) {
        let mail = &state.downloads.mail;
        if !mail.enabled {
            return;
        }
        let Some((t, _)) = state.snapshots.get(hash) else { return };
        let save_path = target.map(str::to_string).unwrap_or_else(|| handle.save_path().display().to_string());
        let (subject, body) = crate::mail::finished_mail(
            &t.name,
            &crate::format::format_size(Some(t.wanted_size), crate::format::UnitSystem::Binary),
            &save_path,
            &crate::format::format_duration(t.active_time_secs),
        );
        crate::log::log_msg(format!("Torrent「{}」下載完成，寄出電子郵件通知", t.name), crate::log::MsgType::Normal);
        let settings = mail.clone();
        self.shared.runtime.spawn(async move {
            let results = crate::mail::send(&settings, &subject, &body).await;
            crate::mail::log_results("電子郵件通知", &results);
        });
    }

    /// 剛加入的 torrent：執行「加入時」的外部程式（磁力連結等到有 metadata 才執行，同 qBittorrent
    /// 的 torrentAdded 在 metadata 之後才有完整資料）。
    pub(super) fn handle_added(&self, state: &mut State, items: &[Item]) {
        if state.run_on_added.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut state.run_on_added);
        for hash in pending {
            let ready = items.iter().find(|i| i.hash == hash).and_then(|Item { handle, .. }| {
                let (t, _) = state.snapshots.get(&hash)?;
                t.has_metadata.then(|| run_info(handle, t, state.info(&hash)))
            });
            match ready {
                Some(info) => {
                    let program = state.downloads.run_on_added.clone();
                    if state.downloads.run_on_added_enabled {
                        self.run_program(state, &program, &info);
                    }
                }
                // 已經移除的就不執行；還沒有 metadata 的等下一次。
                None if items.iter().any(|i| i.hash == hash) => state.run_on_added.push(hash),
                None => {}
            }
        }
    }

    pub(super) fn run_program(&self, state: &mut State, program: &str, info: &crate::autorun::RunInfo) {
        if let Err(e) = crate::autorun::run(program, info) {
            state.push_error(external_program_error(e));
        }
    }

    /// 分享限制達到後的動作（qBittorrent `SessionImpl::processTorrentShareLimits` 的後半）。
    pub(super) fn apply_share_limit_action(
        &self,
        engine: &Engine,
        state: &mut State,
        hash: &str,
        handle: &Handle,
        action: ShareLimitAction,
        why: &str,
    ) {
        let name = state.snapshots.get(hash).map(|(t, _)| t.name.clone()).unwrap_or_default();
        let Some(meta) = state.meta.get_mut(hash) else { return };
        let stopped = meta.user_stopped.unwrap_or(false);
        match action {
            ShareLimitAction::Remove | ShareLimitAction::RemoveWithContent => {
                // 已經在移除（或正在開始／停止，下一次輪詢再處理）。
                if !state.pending_ops.insert(hash.to_string()) {
                    return;
                }
                let delete_files = action == ShareLimitAction::RemoveWithContent;
                let what =
                    if delete_files { "正在移除 torrent 並刪除其內容。" } else { "正在移除 torrent。" };
                crate::log::log_msg(format!("{why}{what}torrent：「{name}」"), crate::log::MsgType::Normal);
                let Ok(id) = hash_of(&TorrentId(hash.to_string())) else { return };
                let session = Arc::clone(&engine.session);
                let shared = Arc::clone(&self.shared);
                let key = hash.to_string();
                let removing = super::add::Removing::start(&self.shared);
                self.shared.spawn(async move {
                    let _removing = removing;
                    let result = session.delete(TorrentIdOrHash::Hash(id), delete_files).await;
                    let mut state = shared.lock();
                    state.pending_ops.remove(&key);
                    result.map_err(|e| {
                        BackendError::new(
                            "達到分享限制，但無法移除 torrent",
                            "請手動移除；若要刪除檔案，請確認檔案沒有被其他程式開啟",
                        )
                        .with_detail(format!("{e:#}"))
                    })?;
                    state.meta.remove(&key);
                    state.persist(|store| store.remove(&key));
                    Ok(())
                });
            }
            ShareLimitAction::Stop if !stopped => {
                meta.user_stopped = Some(true);
                meta.forced = false;
                state.save_meta(hash);
                crate::log::log_msg(format!("{why}已停止 torrent。torrent：「{name}」"), crate::log::MsgType::Normal);
            }
            ShareLimitAction::EnableSuperSeeding if !stopped && !meta.super_seeding => {
                meta.super_seeding = true;
                state.save_meta(hash);
                handle.set_super_seeding(true);
                crate::log::log_msg(format!("{why}已啟用超級做種。torrent：「{name}」"), crate::log::MsgType::Normal);
            }
            _ => {}
        }
    }

    pub(super) fn session_stats(&self, state: &State) -> SessionStats {
        let (download_limit, upload_limit) = state.limits.active();
        let mut stats = SessionStats {
            download_limit,
            upload_limit,
            alt_speed_enabled: state.limits.alt_enabled,
            connection_status: ConnectionStatus::Disconnected,
            ..SessionStats::default()
        };
        if let Some(engine) = self.shared.engine.get() {
            let snapshot = engine.session.stats_snapshot();
            (stats.download_rate, stats.upload_rate) = state.session_rates.get();
            stats.session_downloaded = snapshot.counters.fetched_bytes;
            stats.session_uploaded = snapshot.counters.uploaded_bytes;
            // 同 qBittorrent：預設儲存路徑所在磁碟的可用空間。
            stats.free_space = crate::backend::disk::free_space(std::path::Path::new(&state.downloads.save_path));
            // 外部 IP：peer 在擴充握手裡告訴我們的位址（BEP 10 的 yourip，fork 的 Session::external_ip）。
            // qBittorrent 從 libtorrent 的 external_ip_alert 取得，來源也包括這個。
            stats.external_ip = match engine.session.external_ip.get() {
                (Some(v4), Some(v6)) => Some(format!("{v4}, {v6}")),
                (Some(ip), None) | (None, Some(ip)) => Some(ip.to_string()),
                (None, None) => None,
            };
            stats.dht_nodes = engine.session.get_dht().map(|dht| {
                let s = dht.stats();
                (s.routing_table_size + s.routing_table_size_v6) as u32
            });
            // librqbit 沒有「外面連得進來嗎」的資訊：有在監聽就當作連線正常。
            stats.connection_status = if engine.session.listen_addr().is_some() {
                ConnectionStatus::Connected
            } else {
                ConnectionStatus::Firewalled
            };
        }
        stats
    }
}
