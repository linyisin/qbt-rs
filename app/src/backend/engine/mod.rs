// qbt-rs — 真正的 BT 引擎：librqbit（rqbit fork）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 這個模組把 librqbit 9.1 的 API 接到 `TorrentBackend`。librqbit 是 tokio async，GUI 是同步的
// Elm 架構，所以：
//   - 讀取類（poll／details／peers／files）直接讀 librqbit 的狀態（都是很短的鎖），不等待。
//   - 指令類丟到 tokio 執行，馬上返回；錯誤收集起來，下一次 poll 透過 `Delta::errors` 回報。
//   - 和 iced 共用同一個 tokio runtime（iced 在 runtime 裡呼叫 `boot`，取得目前的 Handle）。
//
// librqbit 沒有、App 層補上的資料（分類、標籤、時間戳、重新命名、累計時間、替代速率）存在
// `store::MetadataStore`（SQLite）。librqbit 自己的續傳狀態存在資料夾裡的 session/（JSON）。
//
// 佇列（含強制開始）在 App 層實作（`queue.rs`）：librqbit 只負責暫停與執行，誰該執行由這裡決定。
// 分享限制也是（`model::share_limits`）：每次輪詢檢查，達到後停止、移除或開啟超級做種。
//
// 檔案優先度：「不下載」用 librqbit 的 only_files；一般／高／最高用 fork 新增的
// `update_file_priorities`（決定先下載哪些檔案）。librqbit 不保存優先度，所以存在資料庫，
// 每次啟動後設定一次。

mod add;
mod commands;
mod config;
mod errors;
mod moves;
mod refresh;
mod session;
mod settings;
mod snapshot;
mod state;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use librqbit::api::{Api, TorrentIdOrHash};
use librqbit::dht::{DhtPersistenceConfig, Id20};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, DhtSessionConfig, ListenerMode, ListenerOptions, Session,
    SessionOptions, SessionPersistenceConfig, TorrentStatsState,
};

use super::category_paths::CategoryPaths;
use super::queue::{self, QueueEntry, QueueMove, QueueSettings};
use super::rate::Rates;
use super::store::{MetadataStore, TimesRow, TorrentMeta};
use super::{
    valid_file_name, AddExtras, AddRequest, AddSource, AutoTrackers, BackendError, Capabilities, Command,
    ConnectionLimits, ConnectionSettings, Delta, DiskStatistics, DoneFuture, DownloadSettings, EncryptionMode,
    IpFilterSettings, MergeTrackers, PeerProtocol, PreviewFile, PreviewFuture, ProxyKind, ProxySettings, Revision,
    ScheduleDays, SpeedSchedule, SpeedSettings, Statistics, TorrentBackend, TorrentFileDelete, TorrentPreview,
    UploadSlots,
};
use crate::format::MAX_ETA_SECS;
use crate::model::share_limits::{self, Limit, ShareLimitAction, ShareLimits, ShareLimitsMode, ShareStatus};
use crate::model::{
    derive_state, ConnectionStatus, DownloadPriority, FileEntry, PeerInfo, SessionStats, StateInputs, TorrentDetails,
    TorrentId, TorrentSnapshot, TrackerEntry, TrackerState, WebSeedEntry, WebSeedState, MAX_RATIO,
};

pub use config::EngineConfig;
use {config::*, errors::*, session::*, settings::*, snapshot::*, state::*};

/// librqbit 的 `ManagedTorrentHandle`（沒有對外匯出，型別本身就是這個）。
type Handle = Arc<librqbit::ManagedTorrent>;
/// qBittorrent 的替代速率預設值：上下傳各 10 KiB/s。
const DEFAULT_ALT_LIMIT: u64 = 10 * 1024;

fn now_unix() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn hash_of(id: &TorrentId) -> Result<Id20, BackendError> {
    id.as_str().parse::<Id20>().map_err(|_| {
        BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單")
            .with_detail(format!("bad id {}", id.as_str()))
    })
}

fn limit_to_nonzero(bytes_per_sec: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(bytes_per_sec.min(u32::MAX as u64) as u32)
}

struct Engine {
    session: Arc<Session>,
    api: Api,
}

struct Shared {
    runtime: tokio::runtime::Handle,
    /// 沒有外部 runtime 時（例如單元測試）自己建一個並保留。
    _own_runtime: Option<tokio::runtime::Runtime>,
    config: EngineConfig,
    engine: OnceLock<Engine>,
    state: Mutex<State>,
    /// 操作過、或詳細面板正在看的 torrent：下次輪詢要重讀。不放在 `State`：取用時可能正鎖著。
    touched: Mutex<Vec<String>>,
    /// 「自動從網址新增 tracker」的設定改變了（叫醒下載清單的工作）。
    tracker_list_changed: tokio::sync::Notify,
    /// 還沒做完的移除有幾個。新增要等它們做完（見 `Removing`）。
    removing: tokio::sync::watch::Sender<usize>,
    /// 程式正在結束（`shutdown`）：引擎已經或正在停止，不再排程。
    shutting_down: std::sync::atomic::AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // 鎖只在很短的同步區段持有；萬一某段 panic，仍然沿用裡面的資料。
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 取出 `touched`。
    fn touched(&self) -> Vec<String> {
        std::mem::take(&mut *self.touched.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    fn touch(&self, hash: &str) {
        self.touched.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(hash.to_string());
    }

    fn engine(&self) -> Result<&Engine, BackendError> {
        self.engine.get().ok_or_else(not_ready)
    }

    /// 把結果在背景回報的工作丟到 tokio。
    fn spawn<F>(self: &Arc<Self>, future: F)
    where
        F: std::future::Future<Output = Result<(), BackendError>> + Send + 'static,
    {
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            if let Err(error) = future.await {
                shared.lock().push_error(error);
            }
        });
    }
}

/// librqbit 後端。
pub struct LibrqbitBackend {
    shared: Arc<Shared>,
    /// 還在開啟引擎與載入之前的 torrent。
    starting: Arc<AtomicBool>,
}

impl LibrqbitBackend {
    /// 開啟資料庫並在背景啟動 librqbit。不會阻塞：引擎啟動完成前 `poll` 回傳空的清單，
    /// 啟動失敗的原因會出現在 `Delta::errors`。
    pub fn start(config: EngineConfig) -> LibrqbitBackend {
        let (runtime, own_runtime) = match tokio::runtime::Handle::try_current() {
            Ok(handle) => (handle, None),
            Err(_) => {
                let rt =
                    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("無法建立 tokio runtime");
                (rt.handle().clone(), Some(rt))
            }
        };

        let mut errors = Vec::new();
        let store = match MetadataStore::open(&config.data_dir.join("qbt-rs.sqlite")) {
            Ok(store) => Some(store),
            Err(error) => {
                errors.push(error);
                None
            }
        };
        let meta = store.as_ref().map(super::store::MetadataStore::load_all).transpose().unwrap_or_else(|e| {
            errors.push(e);
            None
        });
        let setting = |key: &str| store.as_ref().and_then(|s| s.setting::<u64>(key));
        let limits = Limits {
            download: setting("download_limit").unwrap_or(0),
            upload: setting("upload_limit").unwrap_or(0),
            alt_download: setting("alt_download_limit").unwrap_or(DEFAULT_ALT_LIMIT),
            alt_upload: setting("alt_upload_limit").unwrap_or(DEFAULT_ALT_LIMIT),
            alt_enabled: setting("alt_speed_enabled").unwrap_or(0) == 1,
        };
        let stored_port = store.as_ref().and_then(|s| s.setting::<u16>("listen_port"));
        let queue = load_queue_settings(store.as_ref());
        let share_limits = load_share_limits(store.as_ref());
        let upload_slots = load_upload_slots(store.as_ref());
        let connection = load_connection_settings(store.as_ref());
        // RSS 與一般用途的 proxy 馬上生效。
        crate::net::set(connection.proxy.clone());
        let connection_limits = load_connection_limits(store.as_ref());
        let auto_trackers = load_auto_trackers(store.as_ref());
        let ip_filter = load_ip_filter(store.as_ref());
        let speed = load_speed_extras(store.as_ref());
        let previously_uploaded = setting("alltime_ul").unwrap_or(0);
        let previously_downloaded = setting("alltime_dl").unwrap_or(0);
        let downloads = load_download_settings(store.as_ref(), &config.download_dir);
        let downloads_at_start = downloads.clone();
        let trackers_from_url = std::fs::read_to_string(config.data_dir.join(TRACKERS_FROM_URL_FILE))
            .map(|text| crate::backend::trackers::parse(&text))
            .unwrap_or_default();
        // 這次啟動實際用的：命令列的 --no-upnp／--no-dht／--no-lsd 優先。
        let net = effective_connection(&config, &connection);
        let category_paths = store.as_ref().and_then(|s| s.category_paths().ok()).unwrap_or_default();
        let category_limits = store.as_ref().and_then(|s| s.category_share_limits().ok()).unwrap_or_default();
        let peer_protocol = store
            .as_ref()
            .and_then(|s| s.setting::<String>("peer_protocol"))
            .and_then(|k| PeerProtocol::from_key(&k))
            .unwrap_or_default();
        let encryption = store
            .as_ref()
            .and_then(|s| s.setting::<String>("encryption"))
            .and_then(|k| EncryptionMode::from_key(&k))
            .unwrap_or_default();

        let mut state = State {
            store,
            meta: meta.unwrap_or_default(),
            categories: Vec::new(),
            tags: Vec::new(),
            runtime: HashMap::new(),
            snapshots: HashMap::new(),
            changes: BTreeMap::new(),
            removed: Vec::new(),
            items: HashMap::new(),
            checks: BTreeSet::new(),
            should_run: HashSet::new(),
            starting_or_stopping: false,
            touched: Vec::new(),
            settings_changed: false,
            clock: 0.0,
            revision: 0,
            polled: 0,
            labels_revision: 0,
            errors,
            last_tick: None,
            last_flush: Instant::now(),
            peer_counters: HashMap::new(),
            limits,
            duplicates: Vec::new(),
            pending_adds: Vec::new(),
            adding: 0,
            arriving: HashMap::new(),
            queue,
            share_limits,
            upload_slots,
            category_limits,
            category_paths,
            moves: HashMap::new(),
            leaving: HashSet::new(),
            connection,
            connection_limits,
            auto_trackers,
            trackers_from_url,
            ip_filter,
            ip_filter_status: None,
            scheduler: speed.scheduler,
            schedule: speed.schedule,
            scheduled_alt: None,
            limit_utp: speed.limit_utp,
            limit_lan: speed.limit_lan,
            pending_ops: HashSet::new(),
            session_rates: Rates::default(),
            peer_protocol,
            encryption,
            downloads,
            run_on_added: Vec::new(),
            previously_uploaded,
            previously_downloaded,
            saved_all_time: (previously_uploaded, previously_downloaded),
        };
        state.reload_labels();

        // 第一次啟動（沒指定、也沒存過）隨機挑埠，同 qBittorrent `SessionImpl`（1024～65535 隨機，存起來）。
        // 隨機挑到被占用的埠時換一個再試；成功後才存，免得每次啟動都卡在同一個被占用的埠。
        let random = config.listen_port.is_none() && stored_port.is_none();
        let port = config.listen_port.or(stored_port).unwrap_or_else(random_port);

        let shared = Arc::new(Shared {
            runtime,
            _own_runtime: own_runtime,
            config,
            engine: OnceLock::new(),
            touched: Mutex::default(),
            state: Mutex::new(state),
            tracker_list_changed: tokio::sync::Notify::new(),
            removing: tokio::sync::watch::Sender::new(0),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
        });

        let task = Arc::clone(&shared);
        let starting = Arc::new(AtomicBool::new(true));
        let started = Arc::clone(&starting);
        shared.runtime.spawn(async move {
            let attempts = if random { RANDOM_PORT_ATTEMPTS } else { 1 };
            match create_session_retrying(
                &task.config,
                &net,
                &downloads_at_start,
                port,
                attempts,
                random_port,
                peer_protocol,
                encryption,
            )
            .await
            {
                Ok((session, port)) => {
                    // 同 qBittorrent 啟動時記下的資訊（SessionImpl::initializeNativeSession）。
                    use crate::log::{log_msg, MsgType::Info};
                    let on = |v: bool| if v { "開啟" } else { "關閉" };
                    log_msg(format!("HTTP User-Agent：「qbt-rs/{}」", env!("CARGO_PKG_VERSION")), Info);
                    log_msg(format!("分散式雜湊表（DHT）：{}", on(net.dht)), Info);
                    log_msg(format!("區域網路使用者探索（LSD）：{}", on(net.lsd)), Info);
                    log_msg(format!("使用者交換（PeX）：{}", on(net.pex)), Info);
                    log_msg(format!("匿名模式：{}", on(net.anonymous)), Info);
                    log_msg(format!("協定加密：{}", encryption.label()), Info);
                    log_msg(format!("UPnP / NAT-PMP 連接埠轉送：{}", on(net.port_forwarding)), Info);
                    log_msg(format!("正在監聽連接埠 {port}（{}）", peer_protocol.label()), crate::log::MsgType::Normal);
                    if stored_port != Some(port) {
                        task.lock().persist(|store| store.set_setting("listen_port", port));
                    }
                    let api = Api::new(Arc::clone(&session), None);
                    if task.engine.set(Engine { session, api }).is_ok() {
                        let (limits, pending, slots, connections, scope) = {
                            let mut state = task.lock();
                            (
                                state.limits,
                                std::mem::take(&mut state.pending_adds),
                                state.upload_slots,
                                state.connection_limits,
                                (state.limit_utp, state.limit_lan),
                            )
                        };
                        if let Some(engine) = task.engine.get() {
                            engine.session.set_rate_limit_scope(scope.0, scope.1);
                        }
                        task.apply_limits(limits);
                        task.apply_upload_slots(slots);
                        task.apply_connection_limits(connections);
                        task.spawn_tracker_list_updater();
                        task.apply_ip_filter();
                        for request in pending {
                            if let Err(error) = task.add(request.0, request.1) {
                                task.lock().push_error(error);
                            }
                        }
                    }
                }
                Err(error) => task.lock().push_error(error),
            }
            started.store(false, Ordering::Release);
        });

        LibrqbitBackend { shared, starting }
    }

    /// 引擎是否已經啟動完成（測試用）。
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.shared.engine.get().is_some()
    }

    /// 引擎啟動失敗的原因（測試用；不取走錯誤）。
    #[cfg(test)]
    fn peek_startup_error(&self) -> Option<BackendError> {
        self.shared.lock().errors.iter().find(|e| e.what == "BT 引擎無法啟動").cloned()
    }

    /// 監聽中的埠（測試用）。
    pub fn listen_port(&self) -> Option<u16> {
        self.shared.engine.get().and_then(|e| e.session.listen_addr()).map(|a| a.port())
    }

    fn handle(&self, id: &TorrentId) -> Result<(&Engine, Handle), BackendError> {
        let engine = self.shared.engine()?;
        let hash = hash_of(id)?;
        let handle = engine
            .session
            .get(TorrentIdOrHash::Hash(hash))
            .ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"))?;
        self.shared.touch(id.as_str());
        Ok((engine, handle))
    }
}

impl Drop for LibrqbitBackend {
    fn drop(&mut self) {
        // 結束前把累計時間寫回資料庫。
        let mut state = self.shared.lock();
        state.save_times();
    }
}

impl TorrentBackend for LibrqbitBackend {
    fn name(&self) -> &'static str {
        "librqbit 9.1（rqbit fork）"
    }

    fn is_starting(&self) -> bool {
        self.starting.load(Ordering::Acquire)
    }

    fn watch(&self, id: &TorrentId) {
        self.shared.touch(id.as_str());
    }

    fn is_quiet(&self) -> bool {
        let Some(engine) = self.shared.engine.get() else { return false };
        let state = self.shared.lock();
        !engine.session.has_changed_torrents()
            && self.shared.touched.lock().is_ok_and(|touched| touched.is_empty())
            && state.is_quiet(Instant::now())
            // 網頁介面讀過（`peek`）、桌面還沒有的。
            && state.polled == state.revision
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            force_start: true,
            recheck: true,
            queue: true,
            file_priority: true,
            move_storage: true,
            per_torrent_limits: true,
            reannounce: true,
            alt_speed: true,
            piece_order: true,
            super_seeding: true,
            share_limits: true,
        }
    }

    fn poll(&self, since: Revision) -> Delta {
        let delta = self.peek(since);
        let mut state = self.shared.lock();
        let (errors, duplicates) = (std::mem::take(&mut state.errors), std::mem::take(&mut state.duplicates));
        state.polled = delta.revision;
        Delta { errors, duplicates, ..delta }
    }

    fn pieces(&self, id: &TorrentId) -> Vec<bool> {
        let Ok((engine, handle)) = self.handle(id) else { return Vec::new() };
        match engine.api.api_dump_haves(TorrentIdOrHash::Hash(handle.info_hash())) {
            Ok((bits, len)) => bits.iter().by_vals().take(len as usize).collect(),
            // 還在檢查：不知道有哪些，當作都沒有。還沒有 metadata 的才是空的。
            Err(_) => {
                handle.with_metadata(|m| vec![false; m.info.lengths().total_pieces() as usize]).unwrap_or_default()
            }
        }
    }

    fn torrent_file(&self, id: &TorrentId) -> Result<(String, Vec<u8>), BackendError> {
        let (_, handle) = self.handle(id)?;
        let name = handle.name().unwrap_or_else(|| handle.info_hash().as_string());
        let bytes = handle.export_torrent_bytes().map_err(|e| {
            BackendError::new("無法匯出這個 torrent", "還沒有 metadata 的磁力連結要等收到之後才能匯出")
                .with_detail(format!("{e:#}"))
        })?;
        Ok((format!("{}.torrent", crate::backend::valid_file_name(&name)), bytes.to_vec()))
    }

    fn peek(&self, since: Revision) -> Delta {
        let mut state = self.shared.lock();
        if let Some(engine) = self.shared.engine.get() {
            self.refresh(engine, &mut state);
        }
        Delta {
            revision: state.revision,
            changed: state
                .changes
                .range(since + 1..)
                .filter_map(|(_, hash)| state.snapshots.get(hash).map(|(t, _)| t.clone()))
                .collect(),
            removed: if since == 0 {
                Vec::new()
            } else {
                state.removed.iter().filter(|(rev, _)| *rev > since).map(|(_, id)| id.clone()).collect()
            },
            session: self.session_stats(&state),
            labels_changed: state.labels_revision > since,
            errors: Vec::new(),
            duplicates: Vec::new(),
        }
    }

    fn details(&self, id: &TorrentId) -> Option<TorrentDetails> {
        let (engine, handle) = self.handle(id).ok()?;
        let state = self.shared.lock();
        let info = state.info(id.as_str()).cloned().unwrap_or_default();
        drop(state);
        let (pieces, pieces_have) = match engine.api.api_dump_haves(TorrentIdOrHash::Hash(handle.info_hash())) {
            Ok((bits, len)) => {
                let have: Vec<bool> = bits.iter().by_vals().take(len as usize).collect();
                let count = have.iter().filter(|b| **b).count() as u32;
                (downsample_pieces(&have, MAX_PIECE_CELLS), count)
            }
            Err(_) => (Vec::new(), 0),
        };
        let connections = handle.stats().live.map(|l| l.snapshot.peer_stats.live).unwrap_or(0);
        Some(TorrentDetails {
            comment: info.comment,
            created_by: info.created_by,
            piece_count: info.piece_count,
            piece_length: info.piece_length,
            pieces_have,
            wasted: 0,
            connections,
            connections_limit: None,
            reannounce_in_secs: 0,
            pieces,
        })
    }

    fn peers(&self, id: &TorrentId) -> Vec<PeerInfo> {
        let Ok((engine, handle)) = self.handle(id) else {
            return Vec::new();
        };
        let Ok(snapshot) = engine.api.api_peer_stats(TorrentIdOrHash::Hash(handle.info_hash()), Default::default())
        else {
            return Vec::new();
        };
        let now = Instant::now();
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        let piece_count = state.info(&hash).map(|i| i.piece_count).unwrap_or(0);
        let mut peers: Vec<PeerInfo> = snapshot
            .peers
            .iter()
            .map(|(address, stats)| {
                let fetched = stats.counters.fetched_bytes;
                let uploaded = stats.counters.uploaded_bytes;
                // 速率＝和上次取得時的累計量相減（librqbit 沒有每個 peer 的速率）。
                let key = (hash.clone(), address.clone());
                let (download_rate, upload_rate) = match state.peer_counters.get(&key) {
                    Some((f0, u0, t0)) => {
                        let secs = now.saturating_duration_since(*t0).as_secs_f64();
                        if secs >= 0.5 {
                            (
                                (fetched.saturating_sub(*f0) as f64 / secs) as u64,
                                (uploaded.saturating_sub(*u0) as f64 / secs) as u64,
                            )
                        } else {
                            (0, 0)
                        }
                    }
                    None => (0, 0),
                };
                state.peer_counters.insert(key, (fetched, uploaded, now));
                let (ip, port) = match address.parse::<SocketAddr>() {
                    Ok(addr) => (addr.ip().to_string(), addr.port()),
                    Err(_) => (address.clone(), 0),
                };
                let connection = match stats.conn_kind.map(|k| format!("{k:?}")).as_deref() {
                    Some("Utp") => "μTP",
                    Some("Socks") => "BT（SOCKS）",
                    _ => "BT",
                };
                let (flags, flags_description) = peer_flags(&stats.flags, connection == "μTP");
                PeerInfo {
                    country: String::new(),
                    ip,
                    port,
                    connection: connection.to_string(),
                    flags,
                    flags_description,
                    client: stats.client_name.clone().unwrap_or_default(),
                    peer_id_client: String::new(),
                    progress: match (stats.pieces_have, piece_count) {
                        (Some(have), total) if total > 0 => Some((have as f64 / total as f64).min(1.0)),
                        _ => None,
                    },
                    download_rate,
                    upload_rate,
                    total_downloaded: fetched,
                    total_uploaded: uploaded,
                    relevance: stats.relevance,
                }
            })
            .collect();
        let present: HashSet<&String> = snapshot.peers.keys().collect();
        state.peer_counters.retain(|(h, a), _| h != &hash || present.contains(a));
        peers.sort_by(|a, b| a.ip.cmp(&b.ip).then(a.port.cmp(&b.port)));
        peers
    }

    fn web_seeds(&self, id: &TorrentId) -> Vec<WebSeedEntry> {
        let Ok((_, handle)) = self.handle(id) else {
            return Vec::new();
        };
        handle
            .web_seeds()
            .into_iter()
            .map(|s| WebSeedEntry {
                url: s.url,
                state: if s.error.is_some() {
                    WebSeedState::Error
                } else if s.active {
                    WebSeedState::Downloading
                } else {
                    WebSeedState::Idle
                },
                downloaded: s.downloaded_bytes,
                message: s.error.as_deref().map(friendly_web_seed_error).unwrap_or_default(),
            })
            .collect()
    }

    fn files(&self, id: &TorrentId) -> Vec<FileEntry> {
        let Ok((_, handle)) = self.handle(id) else {
            return Vec::new();
        };
        let stats = handle.stats();
        let only: Option<HashSet<usize>> = handle.only_files().map(|v| v.into_iter().collect());
        // 檔案可得性（qBittorrent `fetchAvailableFileFractions`）：檔案裡有 peer 擁有的 piece 佔幾成；
        // 做種中（libtorrent 回傳空的）或沒在執行時沒有資料。
        let availability = if stats.finished { None } else { handle.piece_availability() };
        let levels = self.shared.lock().meta.get(id.as_str()).and_then(|m| m.file_priorities.clone());
        handle
            .with_metadata(|m| {
                m.file_infos
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| !f.attrs.padding)
                    .map(|(index, f)| {
                        let done = stats.file_progress.get(index).copied().unwrap_or(0).min(f.len);
                        let wanted = only.as_ref().is_none_or(|set| set.contains(&index));
                        let path: Vec<String> = f
                            .relative_filename
                            .components()
                            .map(|c| c.as_os_str().to_string_lossy().into_owned())
                            .collect();
                        FileEntry {
                            index,
                            path: path.join("/"),
                            size: f.len,
                            progress: if f.len == 0 { 1.0 } else { done as f64 / f.len as f64 },
                            priority: if !wanted {
                                DownloadPriority::Ignored
                            } else {
                                levels
                                    .as_ref()
                                    .and_then(|l| l.get(index))
                                    .map(|l| priority_from_level((*l).max(1)))
                                    .unwrap_or(DownloadPriority::Normal)
                            },
                            remaining: if wanted { f.len - done } else { 0 },
                            availability: availability.as_ref().map(|a| {
                                let range = f.piece_range_usize();
                                if range.is_empty() {
                                    1.0
                                } else {
                                    let available = range.clone().filter(|&p| a.get(p).is_some_and(|&c| c > 0)).count();
                                    available as f64 / range.len() as f64
                                }
                            }),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn categories(&self) -> Vec<String> {
        self.shared.lock().categories.clone()
    }

    fn queue_settings(&self) -> Option<QueueSettings> {
        Some(self.shared.lock().queue)
    }

    fn global_share_limits(&self) -> Option<ShareLimits> {
        Some(self.shared.lock().share_limits)
    }

    fn upload_slots(&self) -> Option<UploadSlots> {
        Some(self.shared.lock().upload_slots)
    }

    fn listen_port(&self) -> Option<u16> {
        LibrqbitBackend::listen_port(self)
    }

    fn connection_settings(&self) -> Option<ConnectionSettings> {
        Some(self.shared.lock().connection.clone())
    }

    fn connection_limits(&self) -> Option<ConnectionLimits> {
        Some(self.shared.lock().connection_limits)
    }

    fn auto_trackers(&self) -> Option<AutoTrackers> {
        Some(self.shared.lock().auto_trackers.clone())
    }

    fn ip_filter(&self) -> Option<IpFilterSettings> {
        Some(self.shared.lock().ip_filter.clone())
    }

    fn download_settings(&self) -> Option<DownloadSettings> {
        Some(self.shared.lock().downloads.clone())
    }

    fn save_before_exit(&self) {
        let Some(engine) = self.shared.engine.get() else { return };
        let counters = engine.session.stats_snapshot().counters;
        let mut state = self.shared.lock();
        state.save_times();
        save_all_time(&mut state, &counters);
    }

    fn shutdown(&self) -> DoneFuture {
        self.shared.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
        let Some(session) = self.shared.engine.get().map(|e| Arc::clone(&e.session)) else {
            return Box::pin(std::future::ready(()));
        };
        // 在引擎的 runtime 上執行（stop 需要 tokio 的計時器），GUI 只等它結束。
        let stopping = self.shared.runtime.spawn(async move { session.stop().await });
        Box::pin(async move {
            let _ = stopping.await;
        })
    }

    fn flush(&self) -> DoneFuture {
        let Some(session) = self.shared.engine.get().map(|e| Arc::clone(&e.session)) else {
            return Box::pin(std::future::ready(()));
        };
        let flushing = self.shared.runtime.spawn(async move { session.flush_bitfields().await });
        Box::pin(async move {
            let _ = flushing.await;
        })
    }

    fn statistics(&self) -> Option<Statistics> {
        let session = &self.shared.engine.get()?.session;
        let (counters, disk) = (session.stats_snapshot().counters, session.disk_stats());
        let micros = |duration: Duration| u64::try_from(duration.as_micros()).unwrap_or(u64::MAX);
        let state = self.shared.lock();
        let snapshots = || state.snapshots.values().map(|(t, _)| t);
        Some(Statistics {
            all_time_upload: state.previously_uploaded + counters.uploaded_bytes,
            all_time_download: state.previously_downloaded + counters.fetched_bytes,
            session_waste: counters.wasted_bytes,
            connected_peers: snapshots().map(|t| t.seeds_connected + t.leechers_connected).sum(),
            queued_tracker_announces: snapshots().flat_map(|t| &t.trackers).filter(|e| e.updating).count() as u32,
            disk: DiskStatistics {
                buffered_bytes: disk.buffered_bytes,
                queued_bytes: disk.queued_bytes,
                peers_waiting_to_read: disk.peers_waiting_to_read,
                peers_waiting_to_write: disk.peers_waiting_to_write,
                queued_jobs: disk.queued_jobs,
                average_job_micros: micros(disk.average_job_time),
                request_latency_micros: micros(disk.request_latency),
            },
        })
    }

    fn speed_settings(&self) -> Option<SpeedSettings> {
        let s = self.shared.lock();
        Some(SpeedSettings {
            download: s.limits.download,
            upload: s.limits.upload,
            alt_download: s.limits.alt_download,
            alt_upload: s.limits.alt_upload,
            scheduler: s.scheduler,
            schedule: s.schedule,
            limit_utp: s.limit_utp,
            limit_lan: s.limit_lan,
        })
    }

    fn ip_filter_status(&self) -> Option<String> {
        self.shared.lock().ip_filter_status.clone()
    }

    fn category_share_limits(&self) -> Option<HashMap<String, ShareLimits>> {
        Some(self.shared.lock().category_limits.clone())
    }

    fn category_paths(&self) -> HashMap<String, CategoryPaths> {
        self.shared.lock().category_paths.clone()
    }

    fn preview(&self, source: AddSource) -> PreviewFuture {
        self.run_preview(source)
    }

    fn peer_protocol(&self) -> Option<PeerProtocol> {
        Some(self.shared.lock().peer_protocol)
    }

    fn encryption(&self) -> Option<EncryptionMode> {
        Some(self.shared.lock().encryption)
    }

    fn tags(&self) -> Vec<String> {
        self.shared.lock().tags.clone()
    }

    fn default_save_path(&self) -> String {
        self.shared.lock().downloads.save_path.clone()
    }

    fn execute(&self, command: Command) -> Result<(), BackendError> {
        self.run_command(command)
    }
}
