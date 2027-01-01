// qbt-rs — librqbit 後端：記憶體裡的狀態
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// torrent 不會改變的資訊（取得 metadata 後算一次就快取起來）。
#[derive(Clone, Debug, Default)]
pub(super) struct StaticInfo {
    pub(super) total_size: u64,
    pub(super) piece_count: u32,
    pub(super) piece_length: u64,
    pub(super) is_private: bool,
    pub(super) comment: String,
    pub(super) created_by: String,
    pub(super) created_on: Option<i64>,
    /// BEP 52：純 v2 torrent 沒有 v1 雜湊值（網路上用截短的 v2 雜湊值），hybrid 兩種都有。
    pub(super) v2_only: bool,
    pub(super) info_hash_v2: Option<String>,
}

/// 一個 torrent 這次執行期間的資料（不存檔）；torrent 移除時整筆丟掉。
#[derive(Default)]
pub(super) struct Runtime {
    /// librqbit 的編號。變了表示同一個 torrent 移除後又加回來，其他欄位要重來。
    pub(super) engine_id: Option<usize>,
    pub(super) info: Option<StaticInfo>,
    /// 已經把資料庫裡的 HTTP 來源、tracker 清單、停用的 DHT／PeX／LSD 設定給引擎（librqbit 不保存）。
    pub(super) lists_applied: bool,
    /// 已經把資料庫裡的檔案優先度設定給引擎（同上；要等有 metadata）。
    pub(super) priorities_applied: bool,
    /// 停止條件是「檔案檢查完成時」，還在等第一次檢查完。
    pub(super) stop_after_check: bool,
    /// 上次檢查之後下載過（qBittorrent `TorrentImpl::m_unchecked`：檢查中時清掉、下載中時設定）；
    /// 「完成時重新檢查」只檢查這些。
    pub(super) unchecked: bool,
    /// 已經寫進記錄的引擎錯誤（同一個錯誤只寫一次）。
    pub(super) logged_error: Option<String>,
    /// 平滑速率（見 `rate.rs`：librqbit 自己的只平均 0.5 秒）。
    pub(super) rates: Rates,
    /// librqbit 每次開始（暫停後恢復也算）計數都從 0 開始；記下上次看到的 (下載, 上傳)，差額累加到
    /// `TorrentMeta::total_*`（跨重新啟動）與 `session_transfer`（這次執行）。
    pub(super) transfer_seen: (u64, u64),
    pub(super) session_transfer: (u64, u64),
    /// 上次寫進資料庫的累計值（沒有變的不必再寫）。
    pub(super) saved_times: Option<TimesRow>,
}

/// 速率限制：一般與替代兩組，0 表示不限制。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Limits {
    pub(super) download: u64,
    pub(super) upload: u64,
    pub(super) alt_download: u64,
    pub(super) alt_upload: u64,
    pub(super) alt_enabled: bool,
}

impl Limits {
    pub(super) fn active(&self) -> (u64, u64) {
        if self.alt_enabled {
            (self.alt_download, self.alt_upload)
        } else {
            (self.download, self.upload)
        }
    }
}

pub(super) struct State {
    pub(super) store: Option<MetadataStore>,
    pub(super) meta: HashMap<String, TorrentMeta>,
    pub(super) categories: Vec<String>,
    pub(super) tags: Vec<String>,
    pub(super) runtime: HashMap<String, Runtime>,
    pub(super) snapshots: HashMap<String, (TorrentSnapshot, Revision)>,
    /// 每個快照最後一次改變的版本 → torrent，用來找出某個版本之後改變的。
    pub(super) changes: BTreeMap<Revision, String>,
    pub(super) removed: Vec<(Revision, TorrentId)>,
    /// 上次從引擎讀到的（見 refresh.rs）。
    pub(super) items: super::refresh::Items,
    /// 每個 torrent 下次什麼時候要看（編號）；同一個可能有好幾筆，多看一次沒有關係。
    pub(super) checks: BTreeSet<(Instant, usize)>,
    /// 佇列決定該執行的。
    pub(super) should_run: HashSet<String>,
    /// 引擎還沒照佇列的決定開始或停止。
    pub(super) starting_or_stopping: bool,
    /// 資料剛改過、要重讀的 torrent。
    pub(super) touched: Vec<String>,
    /// 設定剛改過：全部重讀。
    pub(super) settings_changed: bool,
    /// 這次執行的時間（秒），不含電腦休眠。
    pub(super) clock: f64,
    pub(super) revision: Revision,
    /// 桌面介面上次 `poll` 拿到的版本。
    pub(super) polled: Revision,
    pub(super) labels_revision: Revision,
    pub(super) errors: Vec<BackendError>,
    /// 手動加入的重複 torrent，等使用者決定要不要合併 tracker。
    pub(super) duplicates: Vec<crate::backend::DuplicateTorrent>,
    pub(super) last_tick: Option<Instant>,
    pub(super) last_flush: Instant,
    /// 每個 peer 上次的累計量，用來算速率：(torrent, 位址) → (下載, 上傳, 時間)。
    pub(super) peer_counters: HashMap<(String, String), (u64, u64, Instant)>,
    pub(super) limits: Limits,
    /// 引擎啟動完成前收到的新增要求。
    pub(super) pending_adds: Vec<(AddRequest, AddExtras)>,
    /// 正在交給引擎的新增要求有幾個，以及因此暫時不顯示的 torrent（見 `is_arriving`）。
    pub(super) adding: usize,
    pub(super) arriving: HashMap<String, Instant>,
    pub(super) queue: QueueSettings,
    /// 全域分享限制。
    pub(super) share_limits: ShareLimits,
    /// 上傳名額（交給 fork 的 choker）。
    pub(super) upload_slots: UploadSlots,
    /// 儲存的連線設定（下次啟動才生效；這次執行用的是啟動時讀到的值）。
    pub(super) connection: ConnectionSettings,
    /// 連線數上限（馬上生效）。
    pub(super) connection_limits: ConnectionLimits,
    /// 自動加到新下載的 tracker，以及上次從網址下載到的清單。
    pub(super) auto_trackers: AutoTrackers,
    pub(super) trackers_from_url: librqbit::TrackerList,
    /// 替代速率的排程、上次看到的時段狀態（`None`：剛開啟，下一次輪詢照目前的時段設定）、
    /// 全域速率限制的套用範圍。
    pub(super) scheduler: bool,
    pub(super) schedule: SpeedSchedule,
    pub(super) scheduled_alt: Option<bool>,
    pub(super) limit_utp: bool,
    pub(super) limit_lan: bool,
    /// IP 過濾的設定與上次套用的結果。
    pub(super) ip_filter: IpFilterSettings,
    pub(super) ip_filter_status: Option<String>,
    /// 每個分類自己的分享限制。
    pub(super) category_limits: HashMap<String, ShareLimits>,
    /// 每個分類自己的路徑（全部是預設的不列出）。
    pub(super) category_paths: HashMap<String, crate::backend::category_paths::CategoryPaths>,
    /// 等著搬或正在搬的 torrent（見 moves.rs）。
    pub(super) moves: super::moves::PendingMoves,
    /// 使用者（或分享限制）已經要移除、還沒做完的：不再開始搬。
    pub(super) leaving: HashSet<String>,
    /// 排程送出、還沒完成的開始／停止（避免重複送出）。
    pub(super) pending_ops: HashSet<String>,
    /// 整個 session 的平滑速率。
    pub(super) session_rates: Rates,
    /// 儲存的連線協定（下次啟動才生效；這次執行用的是啟動時讀到的值）。
    pub(super) peer_protocol: PeerProtocol,
    /// 儲存的加密模式（同上，下次啟動才生效）。
    pub(super) encryption: EncryptionMode,
    /// 下載設定（路徑、加入時的行為、排除的檔名、外部程式）。
    pub(super) downloads: DownloadSettings,
    /// 之前幾次執行的上傳、下載量（歷來的總量＝這個加上這次 session 的計數）。
    pub(super) previously_uploaded: u64,
    pub(super) previously_downloaded: u64,
    /// 資料庫裡現在的歷來總量（上傳、下載）：沒有變就不寫。
    pub(super) saved_all_time: (u64, u64),
    /// 剛加入、還要執行「加入時」外部程式的 torrent（等下一次輪詢有完整的資料再執行）。
    pub(super) run_on_added: Vec<String>,
}

impl State {
    /// 這個 torrent 是不是才剛交給引擎、分類與設定還沒寫進來。這時先不能顯示：使用者對它做的事（開始、
    /// 限速、排隊）會被接著寫進來的初始設定蓋掉。
    pub(super) fn is_arriving(&mut self, hash: &str) -> bool {
        /// 寫入只要一瞬間。過了這麼久還沒有，就是別的原因（例如舊的續傳資料），照常顯示。
        const AT_MOST: Duration = Duration::from_secs(10);
        if self.adding == 0 || self.meta.contains_key(hash) {
            return false;
        }
        self.arriving.entry(hash.to_string()).or_insert_with(Instant::now).elapsed() < AT_MOST
    }

    /// 除了引擎那邊的動靜，也沒有等著處理的事。
    pub(super) fn is_quiet(&self, now: Instant) -> bool {
        self.checks.first().is_none_or(|(at, _)| *at > now)
            && self.touched.is_empty()
            && !self.settings_changed
            && !self.starting_or_stopping
            && self.session_rates.get() == (0, 0)
            && self.errors.is_empty()
            && self.duplicates.is_empty()
            && self.moves.is_empty()
            && self.run_on_added.is_empty()
            && self.adding == 0
    }

    pub(super) fn bump(&mut self) -> Revision {
        self.revision += 1;
        self.revision
    }

    pub(super) fn info(&self, hash: &str) -> Option<&StaticInfo> {
        self.runtime.get(hash)?.info.as_ref()
    }

    pub(super) fn bump_labels(&mut self) {
        self.labels_revision = self.bump();
    }

    pub(super) fn push_error(&mut self, error: BackendError) {
        if let Some(detail) = &error.detail {
            eprintln!("引擎錯誤：{}（{detail}）", error.message());
        }
        // 執行紀錄：給使用者看的說明，加上原始的錯誤（qBittorrent 的警告訊息也附上原因）。
        let text = match &error.detail {
            Some(detail) => format!("{}（{detail}）", error.message()),
            None => error.message(),
        };
        crate::log::log_msg(text, crate::log::MsgType::Warning);
        self.errors.push(error);
    }

    /// 儲存設定；下次輪詢時所有的 torrent 都重讀。
    pub(super) fn persist(&mut self, write: impl FnOnce(&mut MetadataStore) -> Result<(), BackendError>) {
        self.settings_changed = true;
        self.write(write);
    }

    /// 寫入資料庫；失敗時記下錯誤（資料仍保留在記憶體裡，本次執行期間不會遺失）。
    pub(super) fn write(&mut self, write: impl FnOnce(&mut MetadataStore) -> Result<(), BackendError>) {
        let result = match self.store.as_mut() {
            Some(store) => write(store),
            None => Ok(()),
        };
        if let Err(error) = result {
            self.push_error(error);
        }
    }

    /// 把累計時間與傳輸量寫進資料庫；只寫上次之後有變的。
    pub(super) fn save_times(&mut self) {
        super::refresh::settle_times(self);
        let mut rows = Vec::new();
        for (hash, runtime) in &mut self.runtime {
            let Some(meta) = self.meta.get(hash) else { continue };
            let row = TimesRow::of(hash, meta);
            if runtime.saved_times.as_ref() != Some(&row) {
                runtime.saved_times = Some(row.clone());
                rows.push(row);
            }
        }
        if !rows.is_empty() {
            self.write(|store| store.save_times(&rows));
        }
    }

    pub(super) fn save_meta(&mut self, hash: &str) {
        if let Some(meta) = self.meta.get(hash).cloned() {
            self.write(|store| store.save(hash, &meta));
            self.touched.push(hash.to_string());
        }
    }

    pub(super) fn reload_labels(&mut self) {
        let loaded = self.store.as_ref().map(|s| (s.categories(), s.tags()));
        if let Some((categories, tags)) = loaded {
            match (categories, tags) {
                (Ok(categories), Ok(tags)) => {
                    self.categories = categories;
                    self.tags = tags;
                }
                (Err(e), _) | (_, Err(e)) => self.push_error(e),
            }
        }
        self.bump_labels();
    }
}
