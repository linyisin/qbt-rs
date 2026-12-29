// qbt-rs — librqbit 後端：設定的讀取與保存（資料庫的 settings 表）
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::category_paths::AutoManagement;

/// 佇列設定存在 settings 表；上限用 -1 表示不限制（同 qBittorrent）。
pub(super) fn load_queue_settings(store: Option<&MetadataStore>) -> QueueSettings {
    let defaults = QueueSettings::default();
    let Some(store) = store else {
        return defaults;
    };
    let limit = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(value) if value < 0 => None,
        Some(value) => Some(value.min(u32::MAX as i64) as u32),
        None => default,
    };
    QueueSettings {
        enabled: store.setting::<u8>("queue_enabled").map(|v| v == 1).unwrap_or(defaults.enabled),
        max_downloads: limit("max_active_downloads", defaults.max_downloads),
        max_uploads: limit("max_active_uploads", defaults.max_uploads),
        max_active: limit("max_active_torrents", defaults.max_active),
    }
}

pub(super) fn save_queue_settings(store: &mut MetadataStore, settings: &QueueSettings) -> Result<(), BackendError> {
    let limit = |v: Option<u32>| v.map(i64::from).unwrap_or(-1);
    store.set_setting("queue_enabled", u8::from(settings.enabled))?;
    store.set_setting("max_active_downloads", limit(settings.max_downloads))?;
    store.set_setting("max_active_uploads", limit(settings.max_uploads))?;
    store.set_setting("max_active_torrents", limit(settings.max_active))
}

/// 連線設定存在 settings 表（監聽埠是原本的 listen_port）。
pub(super) fn load_connection_settings(store: Option<&MetadataStore>) -> ConnectionSettings {
    let defaults = ConnectionSettings::default();
    let Some(store) = store else {
        return defaults;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    ConnectionSettings {
        port: store.setting::<u16>("listen_port"),
        port_forwarding: flag("port_forwarding", defaults.port_forwarding),
        dht: flag("dht", defaults.dht),
        pex: flag("pex", defaults.pex),
        lsd: flag("lsd", defaults.lsd),
        max_checking: store.setting::<u32>("max_checking").filter(|&n| n > 0).unwrap_or(defaults.max_checking),
        anonymous: flag("anonymous_mode", defaults.anonymous),
        proxy: {
            let d = ProxySettings::default();
            let text = |key: &str| store.setting::<String>(key).unwrap_or_default();
            ProxySettings {
                kind: store.setting::<String>("proxy_type").and_then(|k| ProxyKind::from_key(&k)).unwrap_or(d.kind),
                host: text("proxy_host"),
                port: store.setting::<u16>("proxy_port").unwrap_or(d.port),
                auth: flag("proxy_auth", d.auth),
                username: text("proxy_username"),
                password: text("proxy_password"),
                hostname_lookup: flag("proxy_hostname_lookup", d.hostname_lookup),
                bittorrent: flag("proxy_bittorrent", d.bittorrent),
                peers: flag("proxy_peers", d.peers),
                rss: flag("proxy_rss", d.rss),
                general: flag("proxy_general", d.general),
            }
        },
    }
}

pub(super) fn save_connection_settings(store: &mut MetadataStore, s: &ConnectionSettings) -> Result<(), BackendError> {
    if let Some(port) = s.port {
        store.set_setting("listen_port", port)?;
    }
    store.set_setting("port_forwarding", u8::from(s.port_forwarding))?;
    store.set_setting("dht", u8::from(s.dht))?;
    store.set_setting("pex", u8::from(s.pex))?;
    store.set_setting("lsd", u8::from(s.lsd))?;
    store.set_setting("max_checking", s.max_checking.max(1))?;
    store.set_setting("anonymous_mode", u8::from(s.anonymous))?;
    let p = &s.proxy;
    store.set_setting("proxy_type", p.kind.key())?;
    store.set_setting("proxy_host", p.host.trim())?;
    store.set_setting("proxy_port", p.port)?;
    store.set_setting("proxy_auth", u8::from(p.auth))?;
    store.set_setting("proxy_username", &p.username)?;
    // 同 qBittorrent：密碼以未加密的方式儲存（設定頁有說明）。
    store.set_setting("proxy_password", &p.password)?;
    store.set_setting("proxy_hostname_lookup", u8::from(p.hostname_lookup))?;
    store.set_setting("proxy_bittorrent", u8::from(p.bittorrent))?;
    store.set_setting("proxy_peers", u8::from(p.peers))?;
    store.set_setting("proxy_rss", u8::from(p.rss))?;
    store.set_setting("proxy_general", u8::from(p.general))
}

/// 這次啟動實際用的連線設定：命令列關掉的（--no-upnp、--no-dht、--no-lsd）優先於儲存的設定。
pub(super) fn effective_connection(config: &EngineConfig, saved: &ConnectionSettings) -> ConnectionSettings {
    ConnectionSettings {
        port_forwarding: saved.port_forwarding && config.upnp,
        dht: saved.dht && config.dht,
        lsd: saved.lsd && config.lsd,
        ..saved.clone()
    }
}

/// 全域分享限制存在 settings 表，數字同 qBittorrent 的設定檔（-1 不限制）。
pub(super) fn load_share_limits(store: Option<&MetadataStore>) -> ShareLimits {
    let defaults = ShareLimits::GLOBAL_DEFAULT;
    let Some(store) = store else {
        return defaults;
    };
    let minutes = |key: &str, default: Limit<u32>| match store.setting::<i64>(key) {
        Some(v) if v < 0 => Limit::Unlimited,
        Some(v) => Limit::Set(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    ShareLimits {
        ratio: match store.setting::<f64>("share_ratio_limit") {
            Some(v) if v >= 0.0 => Limit::Set(v),
            Some(_) => Limit::Unlimited,
            None => defaults.ratio,
        },
        seeding_minutes: minutes("share_seeding_minutes", defaults.seeding_minutes),
        inactive_minutes: minutes("share_inactive_minutes", defaults.inactive_minutes),
        mode: match store.setting::<i64>("share_limits_mode").map(ShareLimitsMode::from_code) {
            Some(ShareLimitsMode::Default) | None => defaults.mode,
            Some(mode) => mode,
        },
        action: match store.setting::<i64>("share_limit_action").map(ShareLimitAction::from_code) {
            Some(ShareLimitAction::Default) | None => defaults.action,
            Some(action) => action,
        },
    }
}

/// 從網址下載的 tracker 清單存在資料夾裡的這個檔案（qBittorrent 也存一份）。
pub(super) const TRACKERS_FROM_URL_FILE: &str = "additional_trackers_from_url.txt";
/// 多久重新下載一次（qBittorrent 的 m_updateTrackersFromURLTimer）。
pub(super) const TRACKERS_FROM_URL_INTERVAL: Duration = Duration::from_secs(24 * 3600);

pub(super) fn load_ip_filter(store: Option<&MetadataStore>) -> IpFilterSettings {
    let Some(store) = store else {
        return IpFilterSettings::default();
    };
    IpFilterSettings {
        enabled: store.setting::<u8>("ip_filter_enabled").is_some_and(|v| v == 1),
        path: store.setting::<String>("ip_filter_path").unwrap_or_default(),
        banned: store
            .setting::<String>("banned_ips")
            .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
            .unwrap_or_default(),
    }
}

pub(super) fn load_auto_trackers(store: Option<&MetadataStore>) -> AutoTrackers {
    let Some(store) = store else {
        return AutoTrackers::default();
    };
    AutoTrackers {
        enabled: store.setting::<u8>("add_trackers").is_some_and(|v| v == 1),
        list: store.setting::<String>("additional_trackers").unwrap_or_default(),
        from_url_enabled: store.setting::<u8>("add_trackers_from_url").is_some_and(|v| v == 1),
        url: store.setting::<String>("additional_trackers_url").unwrap_or_default(),
    }
}

/// 歷來的上傳、下載量＝之前的加上這次 session 的計數。
pub(super) fn save_all_time(state: &mut State, counters: &librqbit::session_stats::SessionCountersSnapshot) {
    let (ul, dl) =
        (state.previously_uploaded + counters.uploaded_bytes, state.previously_downloaded + counters.fetched_bytes);
    if std::mem::replace(&mut state.saved_all_time, (ul, dl)) == (ul, dl) {
        return;
    }
    state.persist(|store| {
        store.set_setting("alltime_ul", ul)?;
        store.set_setting("alltime_dl", dl)
    });
}

/// 下載設定存在 settings 表；沒有存過的用預設值（儲存路徑是啟動時的預設下載資料夾）。
pub(super) fn load_download_settings(
    store: Option<&MetadataStore>,
    download_dir: &std::path::Path,
) -> DownloadSettings {
    let d = DownloadSettings::with_save_path(&download_dir.display().to_string());
    let Some(store) = store else {
        return d;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    let text = |key: &str, default: &str| store.setting::<String>(key).unwrap_or_else(|| default.to_string());
    let save_path = text("save_path", &d.save_path);
    // 沒存過未完成的路徑時，跟著儲存路徑（同 qBittorrent 的預設：儲存路徑底下的 temp）。
    let download_path = text("download_path", &DownloadSettings::with_save_path(&save_path).download_path);
    DownloadSettings {
        use_download_path: flag("download_path_enabled", d.use_download_path),
        download_path,
        add_stopped: flag("add_stopped", d.add_stopped),
        content_layout: store
            .setting::<u8>("content_layout")
            .map(crate::backend::ContentLayout::from_code)
            .unwrap_or_default(),
        stop_condition: store
            .setting::<u8>("stop_condition")
            .map(crate::backend::StopCondition::from_code)
            .unwrap_or_default(),
        show_add_dialog: flag("show_add_dialog", d.show_add_dialog),
        delete_torrent_file: store
            .setting::<u8>("torrent_file_delete")
            .map(TorrentFileDelete::from_code)
            .unwrap_or_default(),
        excluded_enabled: flag("excluded_names_enabled", d.excluded_enabled),
        excluded_names: store
            .setting::<String>("excluded_names")
            .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
            .unwrap_or_default(),
        exclude_no_extension: flag("exclude_no_extension", d.exclude_no_extension),
        run_on_added_enabled: flag("run_on_added_enabled", d.run_on_added_enabled),
        run_on_added: text("run_on_added", ""),
        run_on_finished_enabled: flag("run_on_finished_enabled", d.run_on_finished_enabled),
        run_on_finished: text("run_on_finished", ""),
        watched_folders: store
            .setting::<String>("watched_folders")
            .map(|j| crate::watch::from_json(&j))
            .unwrap_or_default(),
        mail: crate::mail::MailSettings {
            enabled: flag("mail_enabled", false),
            sender: text("mail_sender", ""),
            recipients: text("mail_recipients", ""),
            server: text("mail_smtp_server", ""),
            encryption: store
                .setting::<u8>("mail_smtp_encryption")
                .map(crate::mail::SmtpEncryption::from_code)
                .unwrap_or_default(),
            auth: flag("mail_smtp_auth", false),
            username: text("mail_smtp_username", ""),
            password: text("mail_smtp_password", ""),
        },
        preallocate: flag("preallocation", d.preallocate),
        append_extension: flag("append_extension", d.append_extension),
        unwanted_folder: flag("unwanted_folder", d.unwanted_folder),
        merge_trackers: flag("merge_trackers", d.merge_trackers),
        confirm_merge_trackers: flag("confirm_merge_trackers", d.confirm_merge_trackers),
        recheck_on_completion: flag("recheck_on_completion", d.recheck_on_completion),
        announce_all_trackers: flag("announce_to_all_trackers", d.announce_all_trackers),
        announce_all_tiers: flag("announce_to_all_tiers", d.announce_all_tiers),
        auto: AutoManagement {
            by_default: flag("auto_tmm_by_default", d.auto.by_default),
            manual_on_category_change: flag("manual_tmm_on_category_change", d.auto.manual_on_category_change),
            manual_on_default_path_change: flag(
                "manual_tmm_on_default_path_change",
                d.auto.manual_on_default_path_change,
            ),
            manual_on_category_path_change: flag(
                "manual_tmm_on_category_path_change",
                d.auto.manual_on_category_path_change,
            ),
            category_paths_in_manual: flag("category_paths_in_manual", d.auto.category_paths_in_manual),
        },
        torrent_file_size_limit_mib: store
            .setting::<u64>("torrent_file_size_limit_mib")
            .filter(|&v| v > 0)
            .unwrap_or(d.torrent_file_size_limit_mib),
        save_path,
    }
}

pub(super) fn save_download_settings(store: &mut MetadataStore, d: &DownloadSettings) -> Result<(), BackendError> {
    store.set_setting("save_path", &d.save_path)?;
    store.set_setting("download_path_enabled", u8::from(d.use_download_path))?;
    store.set_setting("download_path", &d.download_path)?;
    store.set_setting("add_stopped", u8::from(d.add_stopped))?;
    store.set_setting("content_layout", d.content_layout.to_code())?;
    store.set_setting("stop_condition", d.stop_condition.to_code())?;
    store.set_setting("show_add_dialog", u8::from(d.show_add_dialog))?;
    store.set_setting("torrent_file_delete", d.delete_torrent_file.to_code())?;
    store.set_setting("excluded_names_enabled", u8::from(d.excluded_enabled))?;
    store.set_setting("excluded_names", d.excluded_names.join("\n"))?;
    store.set_setting("exclude_no_extension", u8::from(d.exclude_no_extension))?;
    store.set_setting("run_on_added_enabled", u8::from(d.run_on_added_enabled))?;
    store.set_setting("run_on_added", &d.run_on_added)?;
    store.set_setting("run_on_finished_enabled", u8::from(d.run_on_finished_enabled))?;
    store.set_setting("run_on_finished", &d.run_on_finished)?;
    store.set_setting("watched_folders", crate::watch::to_json(&d.watched_folders))?;
    store.set_setting("preallocation", u8::from(d.preallocate))?;
    store.set_setting("append_extension", u8::from(d.append_extension))?;
    store.set_setting("unwanted_folder", u8::from(d.unwanted_folder))?;
    store.set_setting("merge_trackers", u8::from(d.merge_trackers))?;
    store.set_setting("confirm_merge_trackers", u8::from(d.confirm_merge_trackers))?;
    store.set_setting("recheck_on_completion", u8::from(d.recheck_on_completion))?;
    store.set_setting("announce_to_all_trackers", u8::from(d.announce_all_trackers))?;
    store.set_setting("announce_to_all_tiers", u8::from(d.announce_all_tiers))?;
    store.set_setting("torrent_file_size_limit_mib", d.torrent_file_size_limit_mib)?;
    store.set_setting("auto_tmm_by_default", u8::from(d.auto.by_default))?;
    store.set_setting("manual_tmm_on_category_change", u8::from(d.auto.manual_on_category_change))?;
    store.set_setting("manual_tmm_on_default_path_change", u8::from(d.auto.manual_on_default_path_change))?;
    store.set_setting("manual_tmm_on_category_path_change", u8::from(d.auto.manual_on_category_path_change))?;
    store.set_setting("category_paths_in_manual", u8::from(d.auto.category_paths_in_manual))?;
    let m = &d.mail;
    store.set_setting("mail_enabled", u8::from(m.enabled))?;
    store.set_setting("mail_sender", &m.sender)?;
    store.set_setting("mail_recipients", &m.recipients)?;
    store.set_setting("mail_smtp_server", &m.server)?;
    store.set_setting("mail_smtp_encryption", m.encryption.to_code())?;
    store.set_setting("mail_smtp_auth", u8::from(m.auth))?;
    store.set_setting("mail_smtp_username", &m.username)?;
    // 同 qBittorrent 以未加密的方式儲存（README 有說明）。
    store.set_setting("mail_smtp_password", &m.password)
}

/// 速度設定裡 `Limits` 以外的部分（排程與套用範圍）。
pub(super) fn load_speed_extras(store: Option<&MetadataStore>) -> SpeedSettings {
    let d = SpeedSettings::default();
    let Some(store) = store else {
        return d;
    };
    let flag = |key: &str, default: bool| store.setting::<u8>(key).map(|v| v == 1).unwrap_or(default);
    let time = |key: &str, default| {
        store.setting::<String>(key).and_then(|t| crate::model::speed_schedule::parse_time(&t)).unwrap_or(default)
    };
    SpeedSettings {
        scheduler: flag("scheduler_enabled", d.scheduler),
        schedule: SpeedSchedule {
            start: time("scheduler_start", d.schedule.start),
            end: time("scheduler_end", d.schedule.end),
            days: store.setting::<u8>("scheduler_days").map(ScheduleDays::from_code).unwrap_or(d.schedule.days),
        },
        limit_utp: flag("limit_utp", d.limit_utp),
        limit_lan: flag("limit_lan", d.limit_lan),
        ..d
    }
}

/// 連線數上限存在 settings 表；-1（或 0）表示不限制（同 qBittorrent 的 MaxConnections）。
pub(super) fn load_connection_limits(store: Option<&MetadataStore>) -> ConnectionLimits {
    let defaults = ConnectionLimits::default();
    let Some(store) = store else {
        return defaults;
    };
    let limit = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(v) if v <= 0 => None,
        Some(v) => Some(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    ConnectionLimits {
        global: limit("max_connections", defaults.global),
        per_torrent: limit("max_connections_per_torrent", defaults.per_torrent),
    }
}

/// 上傳名額存在 settings 表；-1 表示不限制（同 qBittorrent 的 MaxUploads／MaxUploadsPerTorrent）。
pub(super) fn load_upload_slots(store: Option<&MetadataStore>) -> UploadSlots {
    let defaults = UploadSlots::default();
    let Some(store) = store else {
        return defaults;
    };
    let slot = |key: &str, default: Option<u32>| match store.setting::<i64>(key) {
        Some(v) if v <= 0 => None,
        Some(v) => Some(v.min(i64::from(u32::MAX)) as u32),
        None => default,
    };
    UploadSlots {
        global: slot("max_uploads", defaults.global),
        per_torrent: slot("max_uploads_per_torrent", defaults.per_torrent),
    }
}

pub(super) fn save_share_limits(store: &mut MetadataStore, limits: &ShareLimits) -> Result<(), BackendError> {
    let minutes = |l: Limit<u32>| l.value().map(i64::from).unwrap_or(-1);
    store.set_setting("share_ratio_limit", limits.ratio.value().unwrap_or(-1.0))?;
    store.set_setting("share_seeding_minutes", minutes(limits.seeding_minutes))?;
    store.set_setting("share_inactive_minutes", minutes(limits.inactive_minutes))?;
    store.set_setting("share_limits_mode", limits.mode.to_code())?;
    store.set_setting("share_limit_action", limits.action.to_code())
}

impl Shared {
    /// 「自動從網址新增 tracker」：開啟時下載清單，之後每 24 小時一次（qBittorrent
    /// `updateTrackersFromURL`）；設定改變時馬上重新下載。清單存在資料夾裡，下次啟動先用它。
    pub(super) fn spawn_tracker_list_updater(self: &Arc<Self>) {
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            loop {
                let wake = shared.tracker_list_changed.notified();
                let (enabled, url) = {
                    let state = shared.lock();
                    (state.auto_trackers.from_url_enabled, state.auto_trackers.url.trim().to_string())
                };
                if enabled && !url.is_empty() {
                    match crate::rss::fetch::fetch_for(crate::net::Purpose::General, url).await {
                        Ok(bytes) => {
                            let text = String::from_utf8_lossy(&bytes).into_owned();
                            let list = crate::backend::trackers::parse(&text);
                            let _ = std::fs::write(shared.config.data_dir.join(TRACKERS_FROM_URL_FILE), &text);
                            eprintln!("已更新 tracker 清單（{} 個）", list.len());
                            crate::log::log_msg(
                                format!("已更新自動新增的 tracker 清單（{} 個）", list.len()),
                                crate::log::MsgType::Info,
                            );
                            shared.lock().trackers_from_url = list;
                        }
                        Err(e) => shared.lock().push_error(
                            BackendError::new(
                                "無法更新自動新增的 tracker 清單",
                                "請確認設定裡的網址正確、網路連線正常；24 小時後會再試一次",
                            )
                            .with_detail(e.detail),
                        ),
                    }
                }
                tokio::select! {
                    _ = wake => {}
                    _ = tokio::time::sleep(TRACKERS_FROM_URL_INTERVAL) => {}
                }
            }
        });
    }

    /// 讀 IP 過濾檔（在背景執行緒，檔案可能很大）加上手動封鎖的 IP，交給引擎（qBittorrent
    /// `SessionImpl::processBannedIPs`／`enableIPFilter`）。
    pub(super) fn apply_ip_filter(self: &Arc<Self>) {
        let Some(engine) = self.engine.get() else { return };
        let session = Arc::clone(&engine.session);
        let settings = self.lock().ip_filter.clone();
        let shared = Arc::clone(self);
        self.runtime.spawn(async move {
            let parsed = tokio::task::spawn_blocking(move || {
                let mut ranges = Vec::new();
                let mut status = None;
                if settings.enabled && !settings.path.trim().is_empty() {
                    match crate::ip_filter::load(std::path::Path::new(settings.path.trim())) {
                        Ok(f) => {
                            status = Some(if f.errors > 0 {
                                format!("已封鎖 {} 個範圍，{} 行格式不對而略過", f.ranges.len(), f.errors)
                            } else {
                                format!("已封鎖 {} 個範圍", f.ranges.len())
                            });
                            ranges = f.ranges;
                        }
                        Err(e) => status = Some(e),
                    }
                }
                ranges.extend(settings.banned.iter().filter_map(|ip| crate::ip_filter::parse_ip(ip)).map(|ip| ip..=ip));
                (ranges, status)
            })
            .await;
            let Ok((ranges, status)) = parsed else { return };
            if let Some(status) = &status {
                // 同 qBittorrent：讀取 IP 過濾檔的結果寫進執行紀錄（成功是資訊，失敗是警告）。
                let ok = status.starts_with("已封鎖");
                crate::log::log_msg(
                    format!("IP 過濾：{status}"),
                    if ok { crate::log::MsgType::Info } else { crate::log::MsgType::Warning },
                );
            }
            let dropped = session.set_ip_filter(ranges);
            if dropped > 0 {
                eprintln!("IP 過濾：中斷 {dropped} 個被封鎖的使用者");
            }
            shared.lock().ip_filter_status = status;
        });
    }

    pub(super) fn apply_connection_limits(&self, limits: ConnectionLimits) {
        if let Some(engine) = self.engine.get() {
            engine
                .session
                .set_connection_limits(limits.global.map(|n| n as usize), limits.per_torrent.map(|n| n as usize));
        }
    }

    pub(super) fn apply_upload_slots(&self, slots: UploadSlots) {
        if let Some(engine) = self.engine.get() {
            engine.session.set_upload_slots(slots.global, slots.per_torrent);
        }
    }

    pub(super) fn apply_limits(&self, limits: Limits) {
        if let Some(engine) = self.engine.get() {
            let (download, upload) = limits.active();
            engine.session.ratelimits.set_download_bps(limit_to_nonzero(download));
            engine.session.ratelimits.set_upload_bps(limit_to_nonzero(upload));
        }
    }
}

impl LibrqbitBackend {
    pub(super) fn set_global_share_limits(&self, limits: ShareLimits) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            state.share_limits = limits;
            state.persist(|store| save_share_limits(store, &limits));
        }
        self.reschedule();
        Ok(())
    }

    pub(super) fn set_category_share_limits(&self, category: String, limits: ShareLimits) -> Result<(), BackendError> {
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

    pub(super) fn set_connection_settings(&self, settings: ConnectionSettings) -> Result<(), BackendError> {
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

    pub(super) fn set_download_settings(&self, settings: DownloadSettings) -> Result<(), BackendError> {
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
            engine.session.set_announce_rules(settings.announce_rules());
            let session = Arc::clone(&engine.session);
            let disk = settings.disk_options();
            self.shared.runtime.spawn_blocking(move || session.set_disk_options(disk));
        }
        let mut state = self.shared.lock();
        state.persist(|store| save_download_settings(store, &settings));
        let before = state.path_rules();
        state.downloads = settings;
        let manual_instead = state.downloads.auto.manual_on_default_path_change;
        state.paths_changed(&before, manual_instead);
        Ok(())
    }

    pub(super) fn set_speed_settings(&self, speed: SpeedSettings) -> Result<(), BackendError> {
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
            store.set_setting("scheduler_start", crate::model::speed_schedule::format_time(speed.schedule.start))?;
            store.set_setting("scheduler_end", crate::model::speed_schedule::format_time(speed.schedule.end))?;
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

    pub(super) fn set_ip_filter(&self, filter: IpFilterSettings) -> Result<(), BackendError> {
        if let Some(bad) = filter.banned.iter().find(|ip| crate::ip_filter::parse_ip(ip).is_none()) {
            return Err(BackendError::new(format!("「{bad}」不是正確的 IP 位址"), "請一行輸入一個 IPv4 或 IPv6 位址"));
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

    pub(super) fn set_auto_trackers(&self, auto: AutoTrackers) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            state.persist(|store| {
                store.set_setting("add_trackers", u8::from(auto.enabled))?;
                store.set_setting("additional_trackers", &auto.list)?;
                store.set_setting("add_trackers_from_url", u8::from(auto.from_url_enabled))?;
                store.set_setting("additional_trackers_url", auto.url.trim())
            });
            if !auto.from_url_enabled || auto.url.trim().is_empty() {
                state.trackers_from_url = Default::default();
            }
            state.auto_trackers = auto;
        }
        self.shared.tracker_list_changed.notify_one();
        Ok(())
    }

    pub(super) fn set_connection_limits(&self, limits: ConnectionLimits) -> Result<(), BackendError> {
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

    pub(super) fn set_upload_slots(&self, slots: UploadSlots) -> Result<(), BackendError> {
        // 同 qBittorrent：0 和 -1 都是不限制。
        let slots =
            UploadSlots { global: slots.global.filter(|&n| n > 0), per_torrent: slots.per_torrent.filter(|&n| n > 0) };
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

    pub(super) fn set_queue_settings(&self, settings: QueueSettings) -> Result<(), BackendError> {
        {
            let mut state = self.shared.lock();
            state.queue = settings;
            state.persist(|store| save_queue_settings(store, &settings));
        }
        self.reschedule();
        Ok(())
    }

    pub(super) fn set_alt_speed(&self, enabled: bool) -> Result<(), BackendError> {
        let mut state = self.shared.lock();
        state.limits.alt_enabled = enabled;
        let limits = state.limits;
        state.persist(|store| store.set_setting("alt_speed_enabled", u8::from(enabled)));
        drop(state);
        self.shared.apply_limits(limits);
        Ok(())
    }
}
