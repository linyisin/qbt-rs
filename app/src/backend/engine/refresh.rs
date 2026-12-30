// qbt-rs — librqbit 後端：每秒輪詢：讀取引擎的狀態、排程、分享限制、完成後的動作
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 累計時間與傳輸量多久寫回資料庫一次。執行中的 torrent 每秒都在變，寫太勤會一直用到硬碟（qBittorrent
/// 的統計是 15 分鐘、續傳資料是 60 分鐘）；正常結束時另外會存，只有當掉才會少算這段時間。
pub(super) const TIMES_FLUSH_EVERY: Duration = Duration::from_secs(5 * 60);
/// 兩次輪詢間隔超過這麼久就不算進啟用時間（例如電腦休眠）。
pub(super) const MAX_TICK: Duration = Duration::from_secs(10);
/// 沒有動靜的 torrent 多久重讀一次，更新會隨時間變的欄位（啟用時間、下次宣告、分享限制的做種時間）；
/// 有人連著的另外算，因為可得性會變。有動靜的、詳細面板顯示中的每次都讀。qBittorrent 只更新有變動的
/// torrent（libtorrent 的 `post_torrent_updates`），沒有變動的這些欄位也不會每秒更新。
const QUIET_FOR: Duration = Duration::from_secs(30);
const QUIET_WITH_PEERS_FOR: Duration = Duration::from_secs(5);
/// 使用者動過之後，這段時間每次都讀：有些操作在背景做，晚一點才看得到結果。
const FRESH_FOR: Duration = Duration::from_secs(5);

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

/// 上次讀到的一個 torrent。
pub(super) struct Item {
    pub(super) hash: String,
    pub(super) handle: Handle,
    /// 沒有每個檔案的進度。
    pub(super) stats: librqbit::TorrentStats,
    /// 讀的時候引擎的動靜；一樣就不必重讀。
    activity: librqbit::TorrentActivity,
    read_at: Instant,
    /// 到這個時間就算沒有動靜也要重讀。
    next_read: Instant,
    /// 在這之前每次都讀。
    fresh_until: Option<Instant>,
    /// 啟用時間算到哪裡（`State::clock`）。
    counted: f64,
    queue: Option<QueueInput>,
}

/// 上次讀到的所有 torrent，以引擎的編號為鍵。
pub(super) type Items = HashMap<usize, Item>;

/// 會影響佇列排程的資料：都沒有變就不必重排。
#[derive(Clone, Debug, PartialEq)]
struct QueueInput {
    user_stopped: bool,
    forced: bool,
    finished: bool,
    state: std::mem::Discriminant<TorrentStatsState>,
    position: Option<u32>,
    added_on: Option<i64>,
}

impl Item {
    fn name(&self) -> String {
        self.handle.name().unwrap_or_else(|| self.hash.clone())
    }

    /// 有 peer 的可能正在傳輸，引擎不會另外說：每次都要看。其他的等到該重讀的時候。
    fn next_check(&self, now: Instant) -> Instant {
        let connected = self.stats.live.as_ref().is_some_and(|live| live.snapshot.peer_stats.live > 0);
        if connected || self.fresh_until.is_some_and(|until| now < until) {
            now
        } else {
            self.next_read
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next_read <= now
            || self.fresh_until.is_some_and(|until| now < until)
            || self.activity != self.handle.activity()
    }

    /// 上次讀了之後的啟用時間（整數秒），沒算到的零頭留給下次。
    fn take_active_secs(&mut self, clock: f64) -> u64 {
        if !matches!(self.stats.state, TorrentStatsState::Live) {
            self.counted = clock;
            return 0;
        }
        let secs = (clock - self.counted).max(0.0).floor();
        self.counted += secs;
        secs as u64
    }
}

/// 把還沒算進去的啟用與做種時間加進資料庫的資料（沒有動靜的 torrent 不是每次都讀）。
pub(super) fn settle_times(state: &mut State) {
    for item in state.items.values_mut() {
        let secs = item.take_active_secs(state.clock);
        if let Some(meta) = state.meta.get_mut(&item.hash).filter(|_| secs > 0) {
            add_active_secs(meta, secs, item.stats.finished);
        }
    }
}

fn add_active_secs(meta: &mut TorrentMeta, secs: u64, finished: bool) {
    meta.active_secs += secs;
    if finished {
        meta.seeding_secs += secs;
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
            engine.session.set_trackers(handle, list.clone());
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
/// `skipped_until`：上次讀了之後，到這個時間為止都沒有動靜，所以沒有讀。
fn count_transfer(state: &mut State, item: &Item, now: Instant, skipped_until: Option<Instant>) {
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
        if let Some(at) = skipped_until {
            runtime.rates.idle_until(at);
        }
        runtime.rates.sample(fetched, uploaded, now);
    } else {
        runtime.rates.reset();
    }
}

/// 更新快照（只有內容真的改變的才換新的版本號）。回傳達到分享限制的 torrent（同 qBittorrent
/// `processTorrentShareLimits`）。
fn update_snapshots<'a>(
    state: &mut State,
    items: impl Iterator<Item = &'a Item>,
) -> Vec<(&'a Item, ShareLimitAction, &'static str)> {
    let default_meta = TorrentMeta::default();
    let mut reached = Vec::new();
    for item in items {
        let Item { hash, handle, stats, .. } = item;
        let meta = state.meta.get(hash).unwrap_or(&default_meta);
        let queued = !state.should_run.contains(hash)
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
            state.changes.insert(revision, hash.clone());
            if let Some((_, old)) = state.snapshots.insert(hash.clone(), (snapshot, revision)) {
                state.changes.remove(&old);
            }
        }
    }
    reached
}

/// 清掉已經移除的 torrent 的資料，並記下來讓 GUI 下次輪詢時知道。
fn forget_removed(state: &mut State, items: &Items) {
    /// 移除紀錄只需要保留到 GUI 下次輪詢；留最近的一些就夠了。
    const KEEP_REMOVED: usize = 4096;
    let seen: HashSet<&str> = items.values().map(|i| i.hash.as_str()).collect();
    let gone: Vec<String> = state.snapshots.keys().filter(|h| !seen.contains(h.as_str())).cloned().collect();
    for hash in gone {
        if let Some((_, old)) = state.snapshots.remove(&hash) {
            state.changes.remove(&old);
        }
        state.runtime.remove(&hash);
        state.peer_counters.retain(|(h, _), _| h != &hash);
        let revision = state.bump();
        state.removed.push((revision, TorrentId(hash)));
    }
    let excess = state.removed.len().saturating_sub(KEEP_REMOVED);
    state.removed.drain(..excess);
}

/// 佇列把它當作下載完的。檢查完才知道還缺不缺；在那之前，完成過的不要排進下載的佇列又馬上移出來，
/// 每次啟動都會把所有做種的位置寫進資料庫兩次。
fn is_finished(stats: &librqbit::TorrentStats, meta: &TorrentMeta) -> bool {
    let checking = matches!(stats.state, TorrentStatsState::Initializing { .. });
    stats.finished || (checking && meta.completed_on.is_some())
}

/// 沒有動靜的話什麼時候重讀。還在變的（檢查中、搬移中、平滑速率還沒歸零、等 metadata）每次都讀。
fn next_read(state: &State, item: &Item, now: Instant) -> Instant {
    let Some(runtime) = state.runtime.get(&item.hash) else { return now };
    let changing = matches!(item.stats.state, TorrentStatsState::Initializing { .. })
        || item.handle.is_moving()
        || runtime.rates.get() != (0, 0)
        || runtime.info.is_none()
        || !runtime.priorities_applied;
    if changing {
        return now;
    }
    if item.stats.live.as_ref().is_some_and(|live| live.snapshot.peer_stats.live > 0) {
        return now + QUIET_WITH_PEERS_FOR;
    }
    // 錯開，不要同一秒讀全部。
    now + QUIET_FOR - Duration::from_secs(item.handle.id() as u64 % 10)
}

impl LibrqbitBackend {
    /// 讀取 librqbit 的狀態，更新快取的快照（只有內容真的改變的才會換新的版本號）。沒有動靜的 torrent
    /// 不重讀（見 `QUIET_FOR`）：有好幾千個 torrent 時，每秒全部讀一遍是閒置時最大的負擔。
    pub(super) fn refresh(&self, engine: &Engine, state: &mut State) {
        // 結束中：session 正在暫停所有 torrent，這時排程會以為有空位又把它們開始。
        if self.shared.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        log_blocked_peers(engine);
        self.follow_speed_schedule(state);
        let now = Instant::now();
        let last_tick = state.last_tick.replace(now);
        let tick = last_tick.map(|t| now.saturating_duration_since(t)).filter(|d| *d <= MAX_TICK);
        state.clock += tick.unwrap_or_default().as_secs_f64();

        let mut items = std::mem::take(&mut state.items);
        // 要看的：引擎說有變動的、剛操作過的、時間到了的。
        let mut due: HashMap<usize, Handle> =
            engine.session.take_changed_torrents().into_iter().map(|handle| (handle.id(), handle)).collect();
        let mut touched = std::mem::take(&mut state.touched);
        touched.append(&mut self.shared.touched());
        for hash in touched {
            let id = state.runtime.get(&hash).and_then(|r| r.engine_id);
            if let Some(item) = id.and_then(|id| items.get_mut(&id)) {
                item.fresh_until = Some(now + FRESH_FOR);
                due.entry(item.handle.id()).or_insert_with(|| Arc::clone(&item.handle));
            }
        }
        while let Some((_, id)) = state.checks.first().copied().filter(|(at, _)| *at <= now) {
            state.checks.pop_first();
            if let Some(item) = items.get(&id) {
                due.entry(id).or_insert_with(|| Arc::clone(&item.handle));
            }
        }
        let read_all = std::mem::take(&mut state.settings_changed);
        // 數量對不起來：有移除的（或才剛交給引擎、還不顯示的），重新比對一次。
        let known = items.len() + due.keys().filter(|id| !items.contains_key(id)).count();
        let mut removed = false;
        if read_all || known != engine.session.torrent_count() {
            let all: HashMap<usize, Handle> =
                engine.session.with_torrents(|torrents| torrents.map(|(id, t)| (id, Arc::clone(t))).collect());
            let before = items.len();
            items.retain(|id, item| all.get(id).is_some_and(|t| Arc::ptr_eq(t, &item.handle)));
            due.retain(|id, _| all.contains_key(id));
            removed = items.len() < before;
            due.extend(all.into_iter().filter(|(id, _)| read_all || !items.contains_key(id)));
        }
        due.retain(|_, handle| !state.is_arriving(&handle.info_hash().as_string()));

        let mut finished = Vec::new();
        let mut reschedule = read_all || state.starting_or_stopping;
        let mut update: HashSet<usize> = HashSet::with_capacity(due.len());
        for (id, handle) in due {
            // 編號會重複使用：同一個編號可能已經是另一個 torrent。
            if items.get(&id).is_some_and(|item| !Arc::ptr_eq(&item.handle, &handle)) {
                items.remove(&id);
                removed = true;
            }
            if let Some(item) = items.get_mut(&id).filter(|item| !read_all && !item.is_due(now)) {
                state.checks.insert((item.next_check(now), id));
                continue;
            }
            let previous = items.remove(&id);
            let queue = previous.as_ref().and_then(|item| item.queue.clone());
            let skipped_until = last_tick.filter(|last| previous.as_ref().is_some_and(|item| item.read_at < *last));
            let mut item = self.read_torrent(engine, state, handle, previous, now, &mut finished);
            count_transfer(state, &item, now, skipped_until);
            item.queue = state.meta.get(&item.hash).map(|meta| QueueInput {
                user_stopped: meta.user_stopped.unwrap_or(false),
                forced: meta.forced,
                finished: is_finished(&item.stats, meta),
                state: std::mem::discriminant(&item.stats.state),
                position: meta.queue_position,
                added_on: meta.added_on,
            });
            reschedule |= item.queue != queue;
            item.next_read = next_read(state, &item, now);
            state.checks.insert((item.next_check(now), id));
            items.insert(id, item);
            update.insert(id);
        }
        if reschedule || removed {
            update.extend(self.run_queue(engine, state, &items));
        }
        let counters = engine.session.stats_snapshot().counters;
        state.session_rates.sample(counters.fetched_bytes, counters.uploaded_bytes, now);

        for (item, action, why) in update_snapshots(state, update.iter().filter_map(|id| items.get(id))) {
            self.apply_share_limit_action(engine, state, &item.hash, &item.handle, action, why);
        }
        self.handle_finished(state, &items, finished);
        self.handle_added(state, &items);
        self.start_moves(engine, state, &items);
        if removed {
            forget_removed(state, &items);
        }
        state.items = items;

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
        mut previous: Option<Item>,
        now: Instant,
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

        // 先記動靜再讀：讀的時候又變了的話，下次會再讀。
        let activity = handle.activity();
        let active_secs = previous.as_mut().map_or(0, |item| item.take_active_secs(state.clock));
        let was_finished = previous.as_ref().is_some_and(|item| item.stats.finished);
        let item = Item {
            hash,
            stats: handle.stats_without_files(),
            handle,
            activity,
            read_at: now,
            next_read: now,
            fresh_until: previous.as_ref().and_then(|item| item.fresh_until),
            counted: previous.as_ref().map_or(state.clock, |item| item.counted),
            queue: None,
        };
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
        // 搬移檔案的時候引擎會暫時回報錯誤，不是真的出錯。
        let failed = stats.error.as_ref().filter(|e| !is_transient_engine_error(e) && !item.handle.is_moving());
        if let Some(raw) = failed {
            if runtime.logged_error.as_ref() != Some(raw) {
                eprintln!("torrent {} 的引擎錯誤：{raw}", item.hash);
                runtime.logged_error = Some(raw.clone());
            }
        }
        // 累計啟用與做種時間（只在引擎真的在跑的時候算）。
        add_active_secs(meta, active_secs, was_finished);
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

    /// 佇列：重新編號、決定哪些該執行（`State::should_run`），並讓引擎的狀態符合。回傳因此有變的 torrent。
    fn run_queue(&self, engine: &Engine, state: &mut State, items: &Items) -> Vec<usize> {
        let entries: Vec<QueueEntry> = items
            .values()
            .map(|Item { hash, stats, .. }| {
                let meta = state.meta.get(hash);
                QueueEntry {
                    id: hash.clone(),
                    user_stopped: meta.and_then(|m| m.user_stopped).unwrap_or(false),
                    forced: meta.is_some_and(|m| m.forced),
                    finished: meta.map_or(stats.finished, |meta| is_finished(stats, meta)),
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
            state.write(|store| store.save_queue_positions(&moved));
        }
        let should_run = queue::schedule(&state.queue, &entries);
        let moved: HashSet<&str> = moved.iter().map(|(hash, _)| hash.as_str()).collect();
        let changed = items
            .iter()
            .filter(|(_, Item { hash, .. })| {
                moved.contains(hash.as_str()) || should_run.contains(hash) != state.should_run.contains(hash)
            })
            .map(|(id, _)| *id)
            .collect();

        state.starting_or_stopping = false;
        for Item { hash, handle, stats, .. } in items.values() {
            // 檢查中的不動：librqbit 在檢查時暫停會中斷檢查。
            let start = match stats.state {
                TorrentStatsState::Live if !should_run.contains(hash) => false,
                TorrentStatsState::Paused if should_run.contains(hash) => true,
                _ => continue,
            };
            // 失敗的話下次再試。
            state.starting_or_stopping = true;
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
        state.should_run = should_run;
        changed
    }

    /// 剛下載完成的 torrent：要搬到儲存路徑的先搬，再執行「完成時」的外部程式。
    pub(super) fn handle_finished(&self, state: &mut State, items: &Items, finished: Vec<String>) {
        for hash in finished {
            let Some(Item { handle, .. }) = items.values().find(|i| i.hash == hash) else { continue };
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
                    Self::move_finished(state, &hash, target, program.zip(info));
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
    pub(super) fn handle_added(&self, state: &mut State, items: &Items) {
        if state.run_on_added.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut state.run_on_added);
        for hash in pending {
            let ready = items.values().find(|i| i.hash == hash).and_then(|Item { handle, .. }| {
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
                None if items.values().any(|i| i.hash == hash) => state.run_on_added.push(hash),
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
                state.leaving.insert(hash.to_string());
                self.shared.spawn(async move {
                    let _removing = removing;
                    shared.moves_done(&key).await;
                    let result = session.delete(TorrentIdOrHash::Hash(id), delete_files).await;
                    let mut state = shared.lock();
                    state.pending_ops.remove(&key);
                    Shared::left(&mut state, &key, result.is_ok());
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 重新啟動後還在確認進度的 torrent：完成過的不排進下載的佇列。
    #[test]
    fn finished_torrents_keep_out_of_the_queue_while_checked() {
        let stats = |state, finished| librqbit::TorrentStats {
            state,
            file_progress: Vec::new(),
            error: None,
            progress_bytes: 0,
            uploaded_bytes: 0,
            total_bytes: 1,
            finished,
            live: None,
        };
        let checking = stats(TorrentStatsState::Initializing { paused: false }, false);
        let done = TorrentMeta { completed_on: Some(1), ..TorrentMeta::default() };
        assert!(is_finished(&checking, &done));
        assert!(!is_finished(&checking, &TorrentMeta::default()));
        // 檢查完發現有缺：要重新下載。
        assert!(!is_finished(&stats(TorrentStatsState::Live, false), &done));
        assert!(is_finished(&stats(TorrentStatsState::Live, true), &TorrentMeta::default()));
    }
}
