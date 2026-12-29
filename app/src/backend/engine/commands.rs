// qbt-rs — librqbit 後端：介面下的指令（`TorrentBackend::execute`）
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 能當檔名的名稱（qBittorrent `Utils::Fs::toValidFileName`，pad 是「_」）：連續的保留字元換成一個
/// 「_」；空字串、「.」、「..」換成「_」。Windows 另外去掉結尾的點與空白。
pub(super) fn valid_file_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return "_".into();
    }
    let reserved = |c: char| {
        (c as u32) < 32
            || c as u32 == 127
            || c == '/'
            || (cfg!(windows) && matches!(c, '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
            || (cfg!(target_os = "macos") && c == ':')
    };
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if reserved(c) {
            if !out.ends_with('_') {
                out.push('_');
            }
        } else {
            out.push(c);
        }
    }
    if cfg!(windows) {
        out = out.trim_end_matches(['.', ' ']).to_string();
    }
    if out.is_empty() {
        "_".into()
    } else {
        out
    }
}

/// 「名稱.torrent」；已經有了就是「名稱 (1).torrent」「名稱 (2).torrent」…（同 qBittorrent）。
pub(super) fn unique_torrent_path(folder: &std::path::Path, name: &str) -> PathBuf {
    let mut path = folder.join(format!("{name}.torrent"));
    let mut counter = 0;
    while path.exists() {
        counter += 1;
        path = folder.join(format!("{name} ({counter}).torrent"));
    }
    path
}

/// 把 `old` 換成 `new`（qBittorrent `editSelectedTracker`：新網址已經在清單裡時不改）。
pub(crate) fn edit_tracker_in(list: &mut [String], old: &str, new: String) -> Result<(), BackendError> {
    if old == new {
        return Ok(());
    }
    if list.contains(&new) {
        return Err(BackendError::new("這個 tracker 已經在清單裡了", "請輸入別的網址，或直接移除原本的那一個"));
    }
    let slot = list
        .iter_mut()
        .find(|u| **u == old)
        .ok_or_else(|| BackendError::new("找不到要編輯的 tracker", "它可能已經被移除了，請重新整理清單"))?;
    *slot = new;
    Ok(())
}

impl LibrqbitBackend {
    /// 使用者按了「開始」：因為錯誤停下來的（例如磁碟滿了）再試一次（qBittorrent 的
    /// `TorrentImpl::start` 也會清除錯誤）。librqbit 會重新檢查檔案，之後照排程執行。
    pub(super) fn restart_errored(&self, ids: &[TorrentId]) {
        for id in ids {
            let Ok((engine, handle)) = self.handle(id) else { continue };
            let stats = handle.stats();
            if handle.is_moving()
                || !matches!(stats.state, TorrentStatsState::Error)
                || stats.error.as_deref().is_some_and(is_transient_engine_error)
            {
                continue;
            }
            let session = Arc::clone(&engine.session);
            self.shared.spawn(async move {
                session.unpause(&handle).await.map_err(|e| {
                    BackendError::new(
                        "無法重新開始這個 torrent",
                        "請先排除造成錯誤的原因（例如磁碟空間、資料夾權限），再試一次",
                    )
                    .with_detail(format!("{e:#}"))
                })
            });
        }
    }

    /// 使用者的操作改變了排程條件（停止、開始、佇列順序、設定）：馬上重新排程，不等下一次輪詢。
    pub(super) fn reschedule(&self) {
        if let Some(engine) = self.shared.engine.get() {
            let mut state = self.shared.lock();
            self.refresh(engine, &mut state);
        }
    }

    /// 修改選取的 torrent 的 App 層資料並存檔，再重新排程。
    /// 對每個 torrent 寫一則紀錄：「{what}「名稱」」。
    pub(super) fn log_torrents(&self, ids: &[TorrentId], what: &str) {
        let state = self.shared.lock();
        for id in ids {
            let name = state
                .snapshots
                .get(id.as_str())
                .map(|(t, _)| t.name.clone())
                .unwrap_or_else(|| id.as_str().to_string());
            crate::log::log_msg(format!("{what}「{name}」"), crate::log::MsgType::Normal);
        }
    }

    pub(super) fn edit_meta(&self, ids: &[TorrentId], edit: impl Fn(&mut TorrentMeta)) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            for id in ids {
                let hash = id.as_str().to_string();
                let Some(meta) = state.meta.get_mut(&hash) else {
                    return Err(BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"));
                };
                edit(meta);
                state.save_meta(&hash);
            }
        }
        self.reschedule();
        Ok(())
    }

    /// 佇列上下移。
    pub(super) fn move_queue(&self, ids: &[TorrentId], how: QueueMove) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            let mut waiting: Vec<(String, u32)> =
                state.meta.iter().filter_map(|(h, m)| m.queue_position.map(|p| (h.clone(), p))).collect();
            waiting.sort_by_key(|(_, p)| *p);
            let mut order: Vec<String> = waiting.into_iter().map(|(h, _)| h).collect();
            let selected: HashSet<String> = ids.iter().map(|id| id.as_str().to_string()).collect();
            queue::move_in_queue(&mut order, &selected, how);
            let mut moved = Vec::new();
            for (position, hash) in order.iter().enumerate() {
                if let Some(meta) = state.meta.get_mut(hash) {
                    if meta.queue_position != Some(position as u32) {
                        meta.queue_position = Some(position as u32);
                        moved.push((hash.clone(), Some(position as u32)));
                    }
                }
            }
            state.persist(|store| store.save_queue_positions(&moved));
        }
        self.reschedule();
        Ok(())
    }

    /// 新增或移除 HTTP 來源，並把結果清單記進資料庫（librqbit 不保存）。
    /// 改 tracker 清單：交給引擎（執行中馬上生效），並記進資料庫（librqbit 不保存）。
    pub(super) fn edit_trackers(
        &self,
        id: &TorrentId,
        edit: impl FnOnce(&mut Vec<String>) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        let (engine, handle) = self.handle(id)?;
        let mut list: Vec<String> = handle.trackers().iter().map(std::string::ToString::to_string).collect();
        let before = list.clone();
        edit(&mut list)?;
        let name = handle.name().unwrap_or_default();
        for url in list.iter().filter(|u| !before.contains(u)) {
            crate::log::log_msg(format!("已新增 tracker「{url}」到 torrent「{name}」"), crate::log::MsgType::Normal);
        }
        for url in before.iter().filter(|u| !list.contains(u)) {
            crate::log::log_msg(format!("已從 torrent「{name}」移除 tracker「{url}」"), crate::log::MsgType::Normal);
        }
        engine.session.set_trackers(&handle, list.iter().filter_map(|u| reqwest::Url::parse(u).ok()));
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        if let Some(meta) = state.meta.get_mut(&hash) {
            meta.trackers = Some(list);
            state.save_meta(&hash);
        }
        Ok(())
    }

    pub(super) fn edit_web_seeds(&self, id: &TorrentId, urls: &[String], add: bool) -> Result<(), BackendError> {
        let (_, handle) = self.handle(id)?;
        for text in urls {
            let url = reqwest::Url::parse(text).map_err(|e| {
                BackendError::new(format!("「{text}」不是有效的網址"), "請輸入完整的網址").with_detail(e.to_string())
            })?;
            if add {
                handle.add_web_seed(url);
            } else {
                handle.remove_web_seed(&url);
            }
        }
        let list: Vec<String> = handle.shared().web_seeds.urls().iter().map(std::string::ToString::to_string).collect();
        let hash = id.as_str().to_string();
        let mut state = self.shared.lock();
        if let Some(meta) = state.meta.get_mut(&hash) {
            meta.web_seeds = Some(list);
            state.save_meta(&hash);
        }
        Ok(())
    }

    /// 個別速率限制：記進資料庫，並立刻套用到引擎（不必等下一次輪詢）。
    pub(super) fn set_torrent_limit(&self, ids: &[TorrentId], limit: u64, upload: bool) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                if upload {
                    meta.upload_limit = limit;
                } else {
                    meta.download_limit = limit;
                }
                state.save_meta(&hash);
            }
        }
        drop(state);
        for id in ids {
            if let Ok((_, handle)) = self.handle(id) {
                let mut config = handle.ratelimits();
                if upload {
                    config.upload_bps = limit_to_nonzero(limit);
                } else {
                    config.download_bps = limit_to_nonzero(limit);
                }
                handle.set_ratelimits(config);
            }
        }
        Ok(())
    }

    /// 依順序下載／先下載首尾 piece：存進資料庫，馬上套用到引擎（每秒的輪詢也會再對一次）。
    pub(super) fn set_piece_order(
        &self,
        ids: &[TorrentId],
        edit: impl Fn(&mut TorrentMeta),
    ) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        let mut apply = Vec::new();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                edit(meta);
                apply.push((id.clone(), meta.sequential, meta.first_last_piece));
                state.save_meta(&hash);
            }
        }
        drop(state);
        for (id, sequential, first_last) in apply {
            if let Ok((_, handle)) = self.handle(&id) {
                handle.set_sequential_download(sequential);
                handle.set_first_last_piece_priority(first_last);
            }
        }
        Ok(())
    }

    pub(super) fn set_tags(&self, ids: &[TorrentId], edit: impl Fn(&mut BTreeSet<String>)) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        for id in ids {
            let hash = id.as_str().to_string();
            if let Some(meta) = state.meta.get_mut(&hash) {
                edit(&mut meta.tags);
                state.save_meta(&hash);
            }
        }
        state.reload_labels();
        Ok(())
    }

    /// 設定檔案優先度。「不下載」用 librqbit 的 `only_files`；一般／高／最高用 fork 的
    /// `update_file_priorities`（決定先下載哪些檔案）。優先度記在資料庫，重新啟動後再設定一次。
    pub(super) fn set_file_priority(
        &self,
        id: &TorrentId,
        files: &[usize],
        priority: DownloadPriority,
    ) -> Result<(), BackendError> {
        let Some(level) = priority_level(priority) else {
            return Ok(()); // 「混合」只是顯示用，不能選
        };
        let (engine, handle) = self.handle(id)?;
        let real_files: Vec<usize> = handle
            .with_metadata(|m| {
                m.file_infos.iter().enumerate().filter(|(_, f)| !f.attrs.padding).map(|(i, _)| i).collect()
            })
            .map_err(|_| BackendError::new("還沒有檔案清單", "請等 metadata 下載完成後再設定"))?;
        let count = handle.with_metadata(|m| m.file_infos.len()).unwrap_or(0);

        let hash = id.as_str().to_string();
        let mut levels = {
            let state = self.shared.lock();
            state.meta.get(&hash).and_then(|m| m.file_priorities.clone()).filter(|l| l.len() == count)
        }
        .unwrap_or_else(|| {
            // 第一次設定：從 librqbit 目前的選取狀態開始（沒選的是「不下載」）。
            let only: Option<HashSet<usize>> = handle.only_files().map(|v| v.into_iter().collect());
            (0..count).map(|i| if only.as_ref().is_none_or(|s| s.contains(&i)) { 1 } else { 0 }).collect()
        });
        for index in files {
            if let Some(slot) = levels.get_mut(*index) {
                *slot = level;
            }
        }

        let selected: HashSet<usize> = real_files.iter().copied().filter(|i| levels[*i] > 0).collect();
        if selected.is_empty() {
            return Err(BackendError::new("至少要下載一個檔案", "如果整個 torrent 都不要了，請改用「停止」或「移除」"));
        }
        let current: HashSet<usize> = handle
            .only_files()
            .map(|v| v.into_iter().collect())
            .unwrap_or_else(|| real_files.iter().copied().collect());

        // 全部都是一般（或不下載）時不必另外設定順序。
        let stored = levels.iter().any(|l| *l > 1 || *l == 0).then(|| levels.clone());
        {
            let mut state = self.shared.lock();
            if let Some(meta) = state.meta.get_mut(&hash) {
                meta.file_priorities = stored.clone();
            }
            state.save_meta(&hash);
        }

        let session = Arc::clone(&engine.session);
        self.shared.spawn(async move {
            if selected != current {
                session.update_only_files(&handle, &selected).await.map_err(|e| {
                    BackendError::new("無法變更要下載的檔案", "請稍後再試一次").with_detail(format!("{e:#}"))
                })?;
            }
            session.update_file_priorities(&handle, stored).await.map_err(|e| {
                BackendError::new("無法變更檔案的下載順序", "請稍後再試一次").with_detail(format!("{e:#}"))
            })
        });
        Ok(())
    }

    pub(super) fn run_execute(&self, command: Command) -> Result<(), BackendError> {
        match command {
            // 開始、停止、強制開始只改使用者的意圖，實際的開始／暫停由排程決定（同 qBittorrent：
            // 「開始」之後如果沒有名額，會變成「佇列中」）。
            Command::Start(ids) => {
                self.log_torrents(&ids, "已開始 torrent");
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(false);
                    m.forced = false;
                })?;
                self.restart_errored(&ids);
                Ok(())
            }
            Command::Stop(ids) => {
                self.log_torrents(&ids, "已停止 torrent");
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(true);
                    m.forced = false;
                })
            }
            Command::ForceStart(ids) => {
                self.edit_meta(&ids, |m| {
                    m.user_stopped = Some(false);
                    m.forced = true;
                })?;
                self.restart_errored(&ids);
                Ok(())
            }
            Command::QueueTop(ids) => self.move_queue(&ids, QueueMove::Top),
            Command::QueueUp(ids) => self.move_queue(&ids, QueueMove::Up),
            Command::QueueDown(ids) => self.move_queue(&ids, QueueMove::Down),
            Command::QueueBottom(ids) => self.move_queue(&ids, QueueMove::Bottom),
            Command::SetGlobalShareLimits(limits) => {
                {
                    let mut state = self.shared.lock();
                    state.share_limits = limits;
                    state.persist(|store| save_share_limits(store, &limits));
                }
                self.reschedule();
                Ok(())
            }
            Command::SetCategoryShareLimits { category, limits } => {
                let category = category.trim().trim_matches('/').to_string();
                if category.is_empty() {
                    return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
                }
                {
                    let mut state = self.shared.lock();
                    if limits == ShareLimits::default() {
                        state.category_limits.remove(&category);
                    } else {
                        state.category_limits.insert(category.clone(), limits);
                    }
                    state.persist(|store| store.set_category_share_limits(&category, &limits));
                    state.reload_labels();
                }
                self.reschedule();
                Ok(())
            }
            Command::SetConnectionSettings(settings) => {
                if settings.port == Some(0) {
                    return Err(BackendError::new("監聽埠不正確", "請輸入 1 到 65535 之間的數字"));
                }
                let settings = ConnectionSettings { max_checking: settings.max_checking.max(1), ..settings };
                crate::net::set(settings.proxy.clone());
                let mut state = self.shared.lock();
                state.persist(|store| save_connection_settings(store, &settings));
                state.connection = settings;
                Ok(())
            }
            Command::SetDownloadSettings(settings) => {
                let absolute = |p: &str| p.trim().is_empty() || std::path::Path::new(p.trim()).is_absolute();
                if settings.save_path.trim().is_empty() || !absolute(&settings.save_path) {
                    return Err(BackendError::new("預設儲存路徑要是完整的資料夾路徑", folder_hint()));
                }
                if settings.use_download_path
                    && (settings.download_path.trim().is_empty() || !absolute(&settings.download_path))
                {
                    return Err(BackendError::new("未完成的 torrent 的路徑要是完整的資料夾路徑", folder_hint()));
                }
                let settings = DownloadSettings {
                    save_path: settings.save_path.trim().to_string(),
                    download_path: settings.download_path.trim().to_string(),
                    excluded_names: settings
                        .excluded_names
                        .iter()
                        .map(|l| l.trim().to_string())
                        .filter(|l| !l.is_empty())
                        .collect(),
                    ..settings
                };
                // 同 qBittorrent：改了副檔名或 .unwanted 設定，每個 torrent 的檔案馬上改名。
                if let Some(engine) = self.shared.engine.get() {
                    let session = Arc::clone(&engine.session);
                    let disk = settings.disk_options();
                    self.shared.runtime.spawn_blocking(move || session.set_disk_options(disk));
                }
                let mut state = self.shared.lock();
                state.persist(|store| save_download_settings(store, &settings));
                state.downloads = settings;
                Ok(())
            }
            Command::SetSpeedSettings(speed) => {
                let mut state = self.shared.lock();
                state.limits.download = speed.download;
                state.limits.upload = speed.upload;
                state.limits.alt_download = speed.alt_download;
                state.limits.alt_upload = speed.alt_upload;
                // 剛開啟（或改了時段）：下一次輪詢照目前的時段設定一次。
                if !state.scheduler || state.schedule != speed.schedule {
                    state.scheduled_alt = None;
                }
                state.scheduler = speed.scheduler;
                state.schedule = speed.schedule;
                state.limit_utp = speed.limit_utp;
                state.limit_lan = speed.limit_lan;
                state.persist(|store| {
                    store.set_setting("download_limit", speed.download)?;
                    store.set_setting("upload_limit", speed.upload)?;
                    store.set_setting("alt_download_limit", speed.alt_download)?;
                    store.set_setting("alt_upload_limit", speed.alt_upload)?;
                    store.set_setting("scheduler_enabled", u8::from(speed.scheduler))?;
                    store.set_setting(
                        "scheduler_start",
                        crate::model::speed_schedule::format_time(speed.schedule.start),
                    )?;
                    store
                        .set_setting("scheduler_end", crate::model::speed_schedule::format_time(speed.schedule.end))?;
                    store.set_setting("scheduler_days", speed.schedule.days.to_code())?;
                    store.set_setting("limit_utp", u8::from(speed.limit_utp))?;
                    store.set_setting("limit_lan", u8::from(speed.limit_lan))
                });
                let limits = state.limits;
                drop(state);
                self.shared.apply_limits(limits);
                if let Some(engine) = self.shared.engine.get() {
                    engine.session.set_rate_limit_scope(speed.limit_utp, speed.limit_lan);
                }
                self.reschedule();
                Ok(())
            }
            Command::AddTrackers { id, urls } => {
                let urls = urls.iter().map(|u| crate::backend::parse_tracker_url(u)).collect::<Result<Vec<_>, _>>()?;
                self.edit_trackers(&id, |list| {
                    for url in urls {
                        if !list.contains(&url) {
                            list.push(url);
                        }
                    }
                    Ok(())
                })
            }
            Command::EditTracker { id, old, new } => {
                let new = crate::backend::parse_tracker_url(&new)?;
                self.edit_trackers(&id, |list| edit_tracker_in(list, &old, new))
            }
            Command::RemoveTrackers { id, urls } => self.edit_trackers(&id, |list| {
                list.retain(|u| !urls.contains(u));
                Ok(())
            }),
            Command::ReannounceTrackers { id, urls } => {
                let (engine, handle) = self.handle(&id)?;
                let urls: Vec<reqwest::Url> = urls.iter().filter_map(|u| reqwest::Url::parse(u).ok()).collect();
                engine.session.reannounce_trackers(&handle, &urls);
                Ok(())
            }
            Command::BanPeers(ips) => {
                // 加到手動封鎖的清單（不受 IP 過濾開關影響），已經連上的馬上斷線。
                let mut next = self.shared.lock().ip_filter.clone();
                for ip in ips {
                    let ip = ip.trim().to_string();
                    // 同 qBittorrent `banSelectedPeers`。
                    crate::log::log_msg(format!("已手動封鎖使用者「{ip}」"), crate::log::MsgType::Normal);
                    crate::log::add_peer(ip.clone(), false, "");
                    if !next.banned.contains(&ip) {
                        next.banned.push(ip);
                    }
                }
                self.run_execute(Command::SetIpFilter(next))
            }
            Command::AddPeers { id, peers } => {
                let (_, handle) = self.handle(&id)?;
                // 同 qBittorrent：私人 torrent 不能自己加 peer。
                if handle.with_metadata(|m| m.info.info().private).unwrap_or(false) {
                    return Err(BackendError::new(
                        "私人 torrent 不能自己新增使用者",
                        "私人 torrent 只能從它的 tracker 取得使用者",
                    ));
                }
                if handle.live().is_none() {
                    return Err(BackendError::new(
                        "這個 torrent 沒有在執行，不能新增使用者",
                        "請先開始這個 torrent，等檢查完成後再新增",
                    ));
                }
                let failed: Vec<String> = peers
                    .iter()
                    .filter(|addr| handle.connect_peer(**addr).is_err())
                    .map(std::string::ToString::to_string)
                    .collect();
                if failed.is_empty() {
                    Ok(())
                } else {
                    Err(BackendError::new(
                        format!("有 {} 個使用者無法新增", failed.len()),
                        "請確認這個 torrent 還在執行，再試一次",
                    )
                    .with_detail(failed.join(", ")))
                }
            }
            Command::SetIpFilter(filter) => {
                if let Some(bad) = filter.banned.iter().find(|ip| crate::ip_filter::parse_ip(ip).is_none()) {
                    return Err(BackendError::new(
                        format!("「{bad}」不是正確的 IP 位址"),
                        "請一行輸入一個 IPv4 或 IPv6 位址",
                    ));
                }
                {
                    let mut state = self.shared.lock();
                    state.persist(|store| {
                        store.set_setting("ip_filter_enabled", u8::from(filter.enabled))?;
                        store.set_setting("ip_filter_path", filter.path.trim())?;
                        store.set_setting("banned_ips", filter.banned.join("\n"))
                    });
                    state.ip_filter = filter;
                }
                self.shared.apply_ip_filter();
                Ok(())
            }
            Command::SetAutoTrackers(auto) => {
                {
                    let mut state = self.shared.lock();
                    state.persist(|store| {
                        store.set_setting("add_trackers", u8::from(auto.enabled))?;
                        store.set_setting("additional_trackers", &auto.list)?;
                        store.set_setting("add_trackers_from_url", u8::from(auto.from_url_enabled))?;
                        store.set_setting("additional_trackers_url", auto.url.trim())
                    });
                    if !auto.from_url_enabled || auto.url.trim().is_empty() {
                        state.trackers_from_url.clear();
                    }
                    state.auto_trackers = auto;
                }
                self.shared.tracker_list_changed.notify_one();
                Ok(())
            }
            Command::SetConnectionLimits(limits) => {
                // 同 qBittorrent：0 和 -1 都是不限制。
                let limits = ConnectionLimits {
                    global: limits.global.filter(|&n| n > 0),
                    per_torrent: limits.per_torrent.filter(|&n| n > 0),
                };
                {
                    let mut state = self.shared.lock();
                    state.connection_limits = limits;
                    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
                    state.persist(|store| {
                        store.set_setting("max_connections", limit(limits.global))?;
                        store.set_setting("max_connections_per_torrent", limit(limits.per_torrent))
                    });
                }
                self.shared.apply_connection_limits(limits);
                Ok(())
            }
            Command::SetUploadSlots(slots) => {
                // 同 qBittorrent：0 和 -1 都是不限制。
                let slots = UploadSlots {
                    global: slots.global.filter(|&n| n > 0),
                    per_torrent: slots.per_torrent.filter(|&n| n > 0),
                };
                {
                    let mut state = self.shared.lock();
                    state.upload_slots = slots;
                    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
                    state.persist(|store| {
                        store.set_setting("max_uploads", limit(slots.global))?;
                        store.set_setting("max_uploads_per_torrent", limit(slots.per_torrent))
                    });
                }
                self.shared.apply_upload_slots(slots);
                Ok(())
            }
            Command::SetShareLimits { ids, limits } => self.edit_meta(&ids, |m| m.share_limits = limits),
            Command::SetSuperSeeding { ids, enabled } => {
                self.edit_meta(&ids, |m| m.super_seeding = enabled)?;
                for id in &ids {
                    if let Ok((_, handle)) = self.handle(id) {
                        handle.set_super_seeding(enabled);
                    }
                }
                Ok(())
            }
            Command::SetQueueSettings(settings) => {
                {
                    let mut state = self.shared.lock();
                    state.queue = settings;
                    state.persist(|store| save_queue_settings(store, &settings));
                }
                self.reschedule();
                Ok(())
            }
            Command::Remove { ids, delete_files } => {
                let engine = self.shared.engine()?;
                for id in ids {
                    let hash = hash_of(&id)?;
                    let session = Arc::clone(&engine.session);
                    let shared = Arc::clone(&self.shared);
                    self.shared.spawn(async move {
                        let deleted = session.delete(TorrentIdOrHash::Hash(hash), delete_files).await.map_err(|e| {
                            BackendError::new(
                                "無法移除這個 torrent",
                                "請稍後再試一次；若要刪除檔案，請確認檔案沒有被其他程式開啟",
                            )
                            .with_detail(format!("{e:#}"))
                        });
                        if deleted.is_err() && session.get(TorrentIdOrHash::Hash(hash)).is_some() {
                            return deleted;
                        }
                        // torrent 已經不在清單裡了（可能只是檔案刪不掉）：App 層的資料也一起移除。
                        let mut state = shared.lock();
                        let key = id.as_str().to_string();
                        let name =
                            state.snapshots.get(&key).map(|(t, _)| t.name.clone()).unwrap_or_else(|| key.clone());
                        crate::log::log_msg(
                            if delete_files {
                                format!("已移除 torrent 並刪除檔案「{name}」")
                            } else {
                                format!("已移除 torrent「{name}」")
                            },
                            crate::log::MsgType::Normal,
                        );
                        state.meta.remove(&key);
                        state.persist(|store| store.remove(&key));
                        deleted
                    });
                }
                Ok(())
            }
            Command::Rename { id, name } => {
                let mut state = self.shared.lock();
                let hash = id.as_str().to_string();
                let meta = state
                    .meta
                    .get_mut(&hash)
                    .ok_or_else(|| BackendError::new("找不到這個 torrent", "它可能已經被移除了，請重新整理清單"))?;
                let name = name.trim();
                meta.name_override = (!name.is_empty()).then(|| name.to_string());
                state.save_meta(&hash);
                Ok(())
            }
            Command::SetCategory { ids, category } => {
                let category = category.trim().trim_matches('/').to_string();
                let mut state = self.shared.lock();
                for id in &ids {
                    let hash = id.as_str().to_string();
                    if let Some(meta) = state.meta.get_mut(&hash) {
                        meta.category = category.clone();
                        state.save_meta(&hash);
                    }
                }
                state.reload_labels();
                Ok(())
            }
            Command::AddTags { ids, tags } => self.set_tags(&ids, |set| set.extend(tags.iter().cloned())),
            Command::RemoveTags { ids, tags } => self.set_tags(&ids, |set| set.retain(|t| !tags.contains(t))),
            Command::RemoveCategory(name) => {
                let mut state = self.shared.lock();
                let prefix = format!("{name}/");
                // 同 qBittorrent `removeCategory`：這個分類與子分類的 torrent 改到父分類。
                let parent = share_limits::parent_category(&name).to_string();
                for meta in state.meta.values_mut() {
                    if meta.category == name || meta.category.starts_with(&prefix) {
                        meta.category = parent.clone();
                    }
                }
                state.category_limits.retain(|c, _| c != &name && !c.starts_with(&prefix));
                state.persist(|store| store.remove_category(&name));
                state.reload_labels();
                Ok(())
            }
            Command::CreateTag(name) => {
                let mut state = self.shared.lock();
                state.persist(|store| store.create_tag(name.trim()));
                state.reload_labels();
                Ok(())
            }
            Command::RemoveTag(name) => {
                let mut state = self.shared.lock();
                for meta in state.meta.values_mut() {
                    meta.tags.remove(&name);
                }
                state.persist(|store| store.remove_tag(&name));
                state.reload_labels();
                Ok(())
            }
            Command::SetFilePriority { id, files, priority } => self.set_file_priority(&id, &files, priority),
            Command::Add(request) => self.shared.add(request),
            Command::SetGlobalDownloadLimit(limit) | Command::SetGlobalUploadLimit(limit) => {
                let upload = matches!(command, Command::SetGlobalUploadLimit(_));
                let mut state = self.shared.lock();
                // 同 qBittorrent：開著替代速率時，改的是替代速率那一組。
                let (key, slot) = match (state.limits.alt_enabled, upload) {
                    (false, false) => ("download_limit", &mut state.limits.download),
                    (false, true) => ("upload_limit", &mut state.limits.upload),
                    (true, false) => ("alt_download_limit", &mut state.limits.alt_download),
                    (true, true) => ("alt_upload_limit", &mut state.limits.alt_upload),
                };
                *slot = limit;
                let limits = state.limits;
                state.persist(|store| store.set_setting(key, limit));
                drop(state);
                self.shared.apply_limits(limits);
                Ok(())
            }
            Command::SetPeerProtocol(protocol) => {
                let mut state = self.shared.lock();
                state.peer_protocol = protocol;
                state.persist(|store| store.set_setting("peer_protocol", protocol.key()));
                Ok(())
            }
            Command::SetEncryption(mode) => {
                let mut state = self.shared.lock();
                state.encryption = mode;
                state.persist(|store| store.set_setting("encryption", mode.key()));
                Ok(())
            }
            Command::SetAltSpeed(enabled) => {
                let mut state = self.shared.lock();
                state.limits.alt_enabled = enabled;
                let limits = state.limits;
                state.persist(|store| store.set_setting("alt_speed_enabled", u8::from(enabled)));
                drop(state);
                self.shared.apply_limits(limits);
                Ok(())
            }
            Command::Recheck(ids) => {
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    let session = Arc::clone(&engine.session);
                    self.shared.spawn(async move {
                        session.recheck(&handle).await.map_err(|e| {
                            let detail = format!("{e:#}");
                            if detail.contains("already being checked") {
                                BackendError::new("這個 torrent 正在檢查中", "請等目前的檢查完成").with_detail(detail)
                            } else {
                                BackendError::new("無法重新檢查這個 torrent", "請確認檔案沒有被其他程式鎖住，再試一次")
                                    .with_detail(detail)
                            }
                        })
                    });
                }
                Ok(())
            }
            Command::Reannounce(ids) => {
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    // 同 qBittorrent：所有 tracker 立刻宣告（不管最短間隔），公開 torrent 另外查一次 DHT。
                    // 只對執行中的 torrent 有作用（librqbit 暫停時不跟 tracker 聯絡）。
                    engine.session.reannounce(&handle);
                }
                Ok(())
            }
            Command::SetLocation { ids, save_path, download_path } => {
                let absolute = |p: &str| !p.trim().is_empty() && std::path::Path::new(p.trim()).is_absolute();
                if !absolute(&save_path) || download_path.as_deref().is_some_and(|p| !absolute(p)) {
                    return Err(BackendError::new("儲存位置要是完整的資料夾路徑", folder_hint()));
                }
                let save_path = save_path.trim().to_string();
                for id in ids {
                    let (_, handle) = self.handle(&id)?;
                    let hash = id.as_str().to_string();
                    let finished = handle.stats().finished;
                    // 還沒下載完、有另一個路徑：放在那裡，完成後搬到儲存路徑（qBittorrent
                    // `TorrentImpl::adjustStorageLocation`）。
                    let (target, move_on_finish) = match download_path.as_deref().map(str::trim) {
                        Some(dp) if !finished => (dp.to_string(), Some(save_path.clone())),
                        _ => (save_path.clone(), None),
                    };
                    {
                        let mut state = self.shared.lock();
                        if let Some(meta) = state.meta.get_mut(&hash) {
                            meta.move_on_finish = move_on_finish;
                        }
                        state.save_meta(&hash);
                    }
                    if std::path::Path::new(&target) != handle.save_path() {
                        self.run_execute(Command::Move { ids: vec![id], save_path: target })?;
                    }
                }
                Ok(())
            }
            Command::SetPeerDiscovery { ids, dht_disabled, pex_disabled, lsd_disabled } => {
                for id in ids {
                    let (engine, handle) = self.handle(&id)?;
                    let hash = id.as_str().to_string();
                    let flags = {
                        let mut state = self.shared.lock();
                        let Some(meta) = state.meta.get_mut(&hash) else { continue };
                        meta.dht_disabled = dht_disabled.unwrap_or(meta.dht_disabled);
                        meta.pex_disabled = pex_disabled.unwrap_or(meta.pex_disabled);
                        meta.lsd_disabled = lsd_disabled.unwrap_or(meta.lsd_disabled);
                        let flags = (meta.dht_disabled, meta.pex_disabled, meta.lsd_disabled);
                        state.save_meta(&hash);
                        flags
                    };
                    engine.session.set_peer_discovery(&handle, !flags.0, !flags.1, !flags.2);
                }
                Ok(())
            }
            Command::ExportTorrents { ids, folder } => {
                let folder = PathBuf::from(folder.trim());
                if !folder.is_absolute() || !folder.is_dir() {
                    return Err(BackendError::new("找不到要存放匯出檔案的資料夾", "請輸入已經存在的資料夾的完整路徑"));
                }
                let mut failed = false;
                for id in &ids {
                    let (_, handle) = self.handle(id)?;
                    let name = handle.name().unwrap_or_else(|| handle.info_hash().as_string());
                    let path = unique_torrent_path(&folder, &valid_file_name(&name));
                    let result = handle
                        .export_torrent_bytes()
                        .map_err(|e| format!("{e:#}"))
                        .and_then(|bytes| std::fs::write(&path, &bytes).map_err(|e| e.to_string()));
                    match result {
                        Ok(()) => crate::log::log_msg(
                            format!("已匯出 torrent「{name}」到「{}」", path.display()),
                            crate::log::MsgType::Info,
                        ),
                        Err(reason) => {
                            // 同 qBittorrent：每個失敗的寫一則警告，最後再告訴使用者看執行紀錄。
                            crate::log::log_msg(
                                format!("無法匯出 torrent「{name}」到「{}」：{reason}", path.display()),
                                crate::log::MsgType::Warning,
                            );
                            failed = true;
                        }
                    }
                }
                if failed {
                    return Err(BackendError::new(
                        "有些 .torrent 檔匯出失敗",
                        "詳細原因請看執行紀錄；可以換一個資料夾再試一次",
                    ));
                }
                Ok(())
            }
            Command::Move { ids, save_path } => {
                let target = PathBuf::from(save_path.trim());
                if save_path.trim().is_empty() || !target.is_absolute() {
                    return Err(BackendError::new(
                        "搬移的目的地要是完整的資料夾路徑",
                        if cfg!(windows) {
                            "請輸入像「D:\\下載\\影片」這樣的路徑"
                        } else {
                            "請輸入像「/home/使用者/下載/影片」這樣、以 / 開頭的路徑"
                        },
                    ));
                }
                for id in &ids {
                    let (engine, handle) = self.handle(id)?;
                    let session = Arc::clone(&engine.session);
                    let target = target.clone();
                    let name = handle.name().unwrap_or_default();
                    self.shared.spawn(async move {
                        let shown = target.display().to_string();
                        session
                            .move_storage(&handle, target)
                            .await
                            .map(|()| {
                                crate::log::log_msg(
                                    format!("已搬移 torrent「{name}」到「{shown}」"),
                                    crate::log::MsgType::Normal,
                                );
                            })
                            .map_err(|e| {
                                let detail = format!("{e:#}");
                                if detail.contains("destination file already exists") {
                                    BackendError::new(
                                        "目的地已經有同名的檔案，沒有搬移任何檔案",
                                        "請換一個資料夾，或先把那些檔案移走",
                                    )
                                } else if detail.contains("being checked") {
                                    BackendError::new("這個 torrent 正在檢查中，不能搬移", "請等檢查完成後再搬移")
                                } else if detail.contains("already being moved") {
                                    BackendError::new("這個 torrent 正在搬移中", "請等目前的搬移完成")
                                } else {
                                    BackendError::new(
                                        "無法搬移檔案，已經搬過去的檔案都搬回原處了",
                                        "請確認目的地資料夾可以寫入、空間足夠，再試一次",
                                    )
                                }
                                .with_detail(detail)
                            })
                    });
                }
                Ok(())
            }
            Command::AddWebSeeds { id, urls } => self.edit_web_seeds(&id, &urls, true),
            Command::RemoveWebSeeds { id, urls } => self.edit_web_seeds(&id, &urls, false),
            Command::SetDownloadLimit { ids, limit } => self.set_torrent_limit(&ids, limit, false),
            Command::SetUploadLimit { ids, limit } => self.set_torrent_limit(&ids, limit, true),
            Command::SetSequential { ids, enabled } => self.set_piece_order(&ids, |m| m.sequential = enabled),
            Command::SetFirstLastPiece { ids, enabled } => self.set_piece_order(&ids, |m| m.first_last_piece = enabled),
        }
    }
}
