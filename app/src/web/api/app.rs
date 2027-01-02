// qbt-rs — WebUI API：程式與設定
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 設定的名稱與單位對照 qBittorrent（commit d9aae7f）src/webui/api/appcontroller.cpp：
//   Copyright (C) 2018-2026  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006-2012  Christophe Dumez <chris@qbittorrent.org>
//   Copyright (C) 2006-2012  Ishan Arora <ishan@qbittorrent.org>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 和 qBittorrent 不同：
//   - 只有 qbt-rs 有的設定；不認得的名稱不理會。
//   - 不給密碼（proxy、電子郵件），只說有沒有設定（`…_password_set`）；可以換新的。換伺服器或改成不加密時，沒有一起
//     給新的密碼就清掉：不然拿到網頁密碼的人可以把存著的密碼寄到他的伺服器。
//   - 「加入時、完成時執行的外部程式」與網頁介面自己的設定只能看，不能從這裡改：不讓拿到
//     網頁密碼的人直接在這台電腦上執行程式。

use chrono::Timelike;
use iced::Task;
use qbt_core::web_api;
use serde_json::{json, Value};

use super::super::serialize::{self, object, Object};
use super::{done, Answer, ApiError, Call, Reply};
use crate::app::App;
use crate::backend::*;
use crate::mail::{MailSettings, SmtpEncryption};
use crate::model::share_limits::{Limit, ShareLimitAction, ShareLimitsMode};
use crate::model::speed_schedule::ScheduleDays;
use crate::search::storage::MAX_HISTORY_LENGTH;

pub fn version(_: &Call) -> Answer {
    Ok(Reply::Text(super::QBITTORRENT_VERSION.into()))
}

pub fn api_version(_: &Call) -> Answer {
    Ok(Reply::Text(super::API_VERSION.into()))
}

pub fn build_info(_: &Call) -> Answer {
    Ok(Reply::Json(json!({
        "qbt_rs": env!("CARGO_PKG_VERSION"),
        "qt": "", "libtorrent": "", "boost": "", "openssl": "", "zlib": "",
        "bitness": usize::BITS,
        "platform": std::env::consts::OS,
    })))
}

pub fn shutdown(call: &Call) -> Answer {
    crate::log::log_msg("從網頁介面結束程式", crate::log::MsgType::Normal);
    let _ = call.context.events.send(super::super::Event::Shutdown);
    done()
}

pub fn default_save_path(call: &Call) -> Answer {
    Ok(Reply::Text(call.context.backend.default_save_path()))
}

pub fn free_space(call: &Call) -> Answer {
    let path = std::path::Path::new(call.params.need("path")?);
    let free = if path.is_absolute() { disk::free_space(path) } else { None };
    Ok(Reply::Text(free.map_or(-1, |f| f as i64).to_string()))
}

fn layout_name(layout: ContentLayout) -> &'static str {
    match layout {
        ContentLayout::Original => "Original",
        ContentLayout::Subfolder => "Subfolder",
        ContentLayout::NoSubfolder => "NoSubfolder",
    }
}

pub fn parse_layout(text: &str) -> Option<ContentLayout> {
    ContentLayout::ALL.into_iter().find(|l| layout_name(*l) == text)
}

fn stop_name(condition: StopCondition) -> &'static str {
    match condition {
        StopCondition::None => "None",
        StopCondition::MetadataReceived => "MetadataReceived",
        StopCondition::FilesChecked => "FilesChecked",
    }
}

pub fn parse_stop(text: &str) -> Option<StopCondition> {
    StopCondition::ALL.into_iter().find(|c| stop_name(*c) == text)
}

/// 不限制是 -1。
fn count(limit: Option<u32>) -> i64 {
    limit.map_or(-1, i64::from)
}

pub fn preferences(call: &Call) -> Answer {
    let b = &call.context.backend;
    let mut all = Object::new();
    if let Some(d) = b.download_settings() {
        all.extend(object(json!({
            "save_path": d.save_path,
            "temp_path_enabled": d.use_download_path,
            "temp_path": d.download_path,
            "add_stopped_enabled": d.add_stopped,
            "torrent_content_layout": layout_name(d.content_layout),
            "torrent_stop_condition": stop_name(d.stop_condition),
            "merge_trackers": d.merge_trackers,
            "auto_delete_mode": d.delete_torrent_file.to_code(),
            "preallocate_all": d.preallocate,
            "incomplete_files_ext": d.append_extension,
            "use_unwanted_folder": d.unwanted_folder,
            "excluded_file_names_enabled": d.excluded_enabled,
            "excluded_file_names": d.excluded_names.join("\n"),
            "exclude_files_without_extension": d.exclude_no_extension,
            "auto_tmm_enabled": d.auto.by_default,
            "torrent_changed_tmm_enabled": !d.auto.manual_on_category_change,
            "save_path_changed_tmm_enabled": !d.auto.manual_on_default_path_change,
            "category_changed_tmm_enabled": !d.auto.manual_on_category_path_change,
            "use_category_paths_in_manual_mode": d.auto.category_paths_in_manual,
            "autorun_on_torrent_added_enabled": d.run_on_added_enabled,
            "autorun_on_torrent_added_program": d.run_on_added,
            "autorun_enabled": d.run_on_finished_enabled,
            "autorun_program": d.run_on_finished,
            "recheck_completed_torrents": d.recheck_on_completion,
            "announce_to_all_trackers": d.announce_all_trackers,
            "announce_to_all_tiers": d.announce_all_tiers,
            "torrent_file_size_limit": d.torrent_file_size_limit(),
            "mail_notification_enabled": d.mail.enabled,
            "mail_notification_sender": d.mail.sender,
            "mail_notification_email": d.mail.recipients,
            "mail_notification_smtp": d.mail.server,
            "mail_notification_encryption_type": mail_encryption(d.mail.encryption),
            "mail_notification_auth_enabled": d.mail.auth,
            "mail_notification_username": d.mail.username,
            "mail_notification_password_set": !d.mail.password.is_empty(),
            // 名稱與格式和 qBittorrent 的 `scan_dirs` 不同：它沒有子資料夾與分類。
            "watched_folders": serde_json::from_str::<Value>(&crate::watch::to_json(&d.watched_folders))
                .unwrap_or_default(),
        })));
    }
    if let Some(s) = b.speed_settings() {
        all.extend(object(json!({
            "dl_limit": s.download,
            "up_limit": s.upload,
            "alt_dl_limit": s.alt_download,
            "alt_up_limit": s.alt_upload,
            "scheduler_enabled": s.scheduler,
            "schedule_from_hour": s.schedule.start.hour(),
            "schedule_from_min": s.schedule.start.minute(),
            "schedule_to_hour": s.schedule.end.hour(),
            "schedule_to_min": s.schedule.end.minute(),
            "scheduler_days": s.schedule.days.to_code(),
            "limit_utp_rate": s.limit_utp,
            "limit_lan_peers": s.limit_lan,
        })));
    }
    if let Some(c) = b.connection_settings() {
        all.extend(object(json!({
            "listen_port": b.listen_port().or(c.port).unwrap_or(0),
            "upnp": c.port_forwarding,
            "dht": c.dht,
            "pex": c.pex,
            "lsd": c.lsd,
            "anonymous_mode": c.anonymous,
            "max_active_checking_torrents": c.max_checking,
            "proxy_type": proxy_type(c.proxy.kind),
            "proxy_ip": c.proxy.host,
            "proxy_port": c.proxy.port,
            "proxy_auth_enabled": c.proxy.auth,
            "proxy_username": c.proxy.username,
            "proxy_password_set": !c.proxy.password.is_empty(),
            "proxy_hostname_lookup": c.proxy.hostname_lookup,
            "proxy_bittorrent": c.proxy.bittorrent,
            "proxy_peer_connections": c.proxy.peers,
            "proxy_rss": c.proxy.rss,
            "proxy_misc": c.proxy.general,
        })));
    }
    if let Some(q) = b.queue_settings() {
        all.extend(object(json!({
            "queueing_enabled": q.enabled,
            "max_active_downloads": count(q.max_downloads),
            "max_active_uploads": count(q.max_uploads),
            "max_active_torrents": count(q.max_active),
        })));
    }
    if let Some(l) = b.connection_limits() {
        all.insert("max_connec".into(), count(l.global).into());
        all.insert("max_connec_per_torrent".into(), count(l.per_torrent).into());
    }
    if let Some(s) = b.upload_slots() {
        all.insert("max_uploads".into(), count(s.global).into());
        all.insert("max_uploads_per_torrent".into(), count(s.per_torrent).into());
    }
    if let Some(l) = b.global_share_limits() {
        all.extend(object(json!({
            "max_ratio_enabled": l.ratio.value().is_some(),
            "max_ratio": l.ratio.value().unwrap_or(-1.0),
            "max_seeding_time_enabled": l.seeding_minutes.value().is_some(),
            "max_seeding_time": l.seeding_minutes.value().map_or(-1, i64::from),
            "max_inactive_seeding_time_enabled": l.inactive_minutes.value().is_some(),
            "max_inactive_seeding_time": l.inactive_minutes.value().map_or(-1, i64::from),
            "share_limits_mode": serialize::limits_mode(l.mode),
            "max_ratio_act": l.action.to_code(),
        })));
    }
    if let Some(f) = b.ip_filter() {
        all.insert("ip_filter_enabled".into(), f.enabled.into());
        all.insert("ip_filter_path".into(), f.path.into());
        all.insert("banned_IPs".into(), f.banned.join("\n").into());
    }
    if let Some(a) = b.auto_trackers() {
        all.insert("add_trackers_enabled".into(), a.enabled.into());
        all.insert("add_trackers".into(), a.list.into());
        all.insert("add_trackers_from_url_enabled".into(), a.from_url_enabled.into());
        all.insert("add_trackers_url".into(), a.url.into());
    }
    if let Some(p) = b.peer_protocol() {
        // qBittorrent 的 `BTProtocol`：0 兩種都用、1 只用 TCP。
        all.insert("bittorrent_protocol".into(), u8::from(p == PeerProtocol::TcpOnly).into());
    }
    if let Some(e) = b.encryption() {
        all.insert("encryption".into(), EncryptionMode::ALL.iter().position(|m| *m == e).unwrap_or(0).into());
    }
    // 桌面程式沒有回應時，其他的還是給。
    if let Ok(more) = call.on_desktop(|app| (desktop_preferences(app), Task::none())) {
        all.extend(more);
    }
    Ok(Reply::Json(all.into()))
}

/// 由桌面程式保管的設定。
fn desktop_preferences(app: &App) -> Object {
    let (rss, search) = (&app.rss.settings, &app.search_settings);
    object(json!({
        "rss_processing_enabled": rss.processing_enabled,
        "rss_refresh_interval": rss.refresh_interval_min,
        "rss_fetch_delay": rss.fetch_delay_secs,
        "rss_max_articles_per_feed": rss.max_articles,
        "rss_auto_downloading_enabled": rss.auto_download,
        "rss_download_repack_proper_episodes": rss.download_repacks,
        "rss_smart_episode_filters": rss.smart_filters.join("\n"),
        "resolve_peer_countries": app.resolve_countries,
        "search_history_length": search.history_length,
        "search_store_tabs": search.store_tabs,
        "search_store_results": search.store_results,
    }))
}

/// 改 `desktop_preferences` 裡的；沒有給的不變。
fn set_desktop_preferences(app: &mut App, c: &Changes) -> Result<(), BackendError> {
    let whole = |name: &str, old: u32, least: u32| match c.number(name) {
        None => Ok(old),
        Some(value) => u32::try_from(value)
            .ok()
            .filter(|v| *v >= least)
            .ok_or_else(|| BackendError::new(format!("{name} 的值不正確"), format!("請輸入 {least} 以上的整數"))),
    };
    let mut rss = app.rss.settings.clone();
    let mut search = app.search_settings.clone();
    rss.refresh_interval_min = whole("rss_refresh_interval", rss.refresh_interval_min, 1)?;
    rss.fetch_delay_secs = whole("rss_fetch_delay", rss.fetch_delay_secs, 0)?;
    rss.max_articles = whole("rss_max_articles_per_feed", rss.max_articles, 0)?;
    search.history_length = whole("search_history_length", search.history_length as u32, 0)? as usize;
    if search.history_length > MAX_HISTORY_LENGTH {
        return Err(BackendError::new("搜尋紀錄的筆數太多", format!("請輸入 0 到 {MAX_HISTORY_LENGTH}")));
    }
    let was_processing = (rss.auto_download, rss.smart_filters.clone());
    c.bool("rss_processing_enabled", &mut rss.processing_enabled);
    c.bool("rss_auto_downloading_enabled", &mut rss.auto_download);
    c.bool("rss_download_repack_proper_episodes", &mut rss.download_repacks);
    c.lines("rss_smart_episode_filters", &mut rss.smart_filters);
    if let Some(bad) = rss.smart_filters.iter().find(|f| regex::Regex::new(f).is_err()) {
        return Err(BackendError::new(format!("集數的正規表示式「{bad}」不正確"), "請檢查括號有沒有成對"));
    }
    c.bool("search_store_tabs", &mut search.store_tabs);
    c.bool("search_store_results", &mut search.store_results);
    search.store_results &= search.store_tabs;
    let mut countries = app.resolve_countries;
    c.bool("resolve_peer_countries", &mut countries);

    if rss != app.rss.settings {
        let process = rss.auto_download && was_processing != (true, rss.smart_filters.clone());
        app.rss.apply_settings(rss)?;
        if process {
            app.rss_process_unread();
        }
    }
    if search != app.search_settings {
        app.apply_search_settings(search)?;
    }
    app.apply_resolve_countries(countries)
}

fn proxy_type(kind: ProxyKind) -> &'static str {
    match kind {
        ProxyKind::None => "None",
        ProxyKind::Socks5 => "SOCKS5",
        ProxyKind::Http => "HTTP",
    }
}

fn mail_encryption(encryption: SmtpEncryption) -> &'static str {
    match encryption {
        SmtpEncryption::None => "None",
        SmtpEncryption::StartTls => "STARTTLS",
        SmtpEncryption::Smtps => "SMTPS",
    }
}

/// 列出資料夾的內容（完整路徑）；給路徑欄位選。
pub fn directory_content(call: &Call) -> Answer {
    /// 再多就不適合用選的了。
    const MOST: usize = 5000;
    let path = std::path::Path::new(call.params.need("dirPath")?);
    if !path.is_absolute() {
        return Err(ApiError::bad_params("要是完整的路徑"));
    }
    let (folders, files) = match call.params.get("mode").unwrap_or("all") {
        "dirs" => (true, false),
        "files" => (false, true),
        "all" => (true, true),
        _ => return Err(ApiError::bad_params("mode 要是 all、dirs 或 files")),
    };
    let entries = std::fs::read_dir(path).map_err(|_| ApiError::not_found("讀不到這個資料夾"))?;
    let wanted = |e: &std::fs::DirEntry| {
        // 連結看它指到的。
        std::fs::metadata(e.path()).is_ok_and(|m| (m.is_dir() && folders) || (m.is_file() && files))
    };
    let mut names: Vec<String> =
        entries.flatten().filter(wanted).take(MOST).map(|e| e.path().display().to_string()).collect();
    names.sort();
    Ok(Reply::Json(names.into()))
}

/// 要改的設定。型別不對的就當作沒有（同 qBittorrent 的 `QVariant` 轉換，只是不會變成 0）。
struct Changes(Object);

impl Changes {
    fn bool(&self, name: &str, to: &mut bool) {
        if let Some(value) = self.0.get(name).and_then(Value::as_bool) {
            *to = value;
        }
    }
    fn text(&self, name: &str, to: &mut String) {
        if let Some(value) = self.0.get(name).and_then(Value::as_str) {
            *to = value.to_string();
        }
    }
    fn number(&self, name: &str) -> Option<i64> {
        let value = self.0.get(name)?;
        value.as_i64().or_else(|| value.as_f64().map(|f| f as i64))
    }
    /// 負數是 0。
    fn rate(&self, name: &str, to: &mut u64) {
        if let Some(value) = self.number(name) {
            *to = value.max(0) as u64;
        }
    }
    /// 0 以下是不限制。
    fn count(&self, name: &str, to: &mut Option<u32>) {
        if let Some(value) = self.number(name) {
            *to = u32::try_from(value).ok().filter(|v| *v > 0);
        }
    }
    fn lines(&self, name: &str, to: &mut Vec<String>) {
        if let Some(text) = self.0.get(name).and_then(Value::as_str) {
            *to = super::split(text, '\n').into_iter().map(str::to_string).collect();
        }
    }
    /// 「開關＋數值」的分享限制：關閉是不限制；只給數值時照數值。
    fn limit<T>(&self, switch: &str, name: &str, to: &mut Limit<T>, read: impl Fn(&Value) -> Option<T>) {
        let value = self.0.get(name).and_then(read);
        match (self.0.get(switch).and_then(Value::as_bool), value) {
            (Some(false), _) => *to = Limit::Unlimited,
            (_, Some(value)) => *to = Limit::Set(value),
            _ => {}
        }
    }
}

pub fn set_preferences(call: &Call) -> Answer {
    let json = call.params.need("json")?;
    let Ok(Value::Object(map)) = serde_json::from_str(json) else {
        return Err(ApiError::bad_params("json 要是一個物件"));
    };
    let c = Changes(map);
    let b = &call.context.backend;

    // 先全部算好再改，有錯就什麼都不改。
    let mut commands = Vec::new();
    if let Some(old) = b.download_settings() {
        let mut d = old.clone();
        c.text("save_path", &mut d.save_path);
        c.bool("temp_path_enabled", &mut d.use_download_path);
        c.text("temp_path", &mut d.download_path);
        // 只檢查有改的；未完成的路徑可以是空的（儲存路徑底下的 temp）。
        let absolute = |path: &str| std::path::Path::new(path.trim()).is_absolute();
        if (d.save_path != old.save_path && !absolute(&d.save_path))
            || (d.download_path != old.download_path
                && !d.download_path.trim().is_empty()
                && !absolute(&d.download_path))
        {
            return Err(ApiError::bad_params("儲存路徑要是完整的路徑"));
        }
        c.bool("add_stopped_enabled", &mut d.add_stopped);
        if let Some(layout) = c.0.get("torrent_content_layout").and_then(Value::as_str).and_then(parse_layout) {
            d.content_layout = layout;
        }
        if let Some(stop) = c.0.get("torrent_stop_condition").and_then(Value::as_str).and_then(parse_stop) {
            d.stop_condition = stop;
        }
        c.bool("merge_trackers", &mut d.merge_trackers);
        if let Some(mode) = c.number("auto_delete_mode").and_then(|m| u8::try_from(m).ok()) {
            d.delete_torrent_file = TorrentFileDelete::from_code(mode);
        }
        c.bool("preallocate_all", &mut d.preallocate);
        c.bool("incomplete_files_ext", &mut d.append_extension);
        c.bool("use_unwanted_folder", &mut d.unwanted_folder);
        c.bool("excluded_file_names_enabled", &mut d.excluded_enabled);
        c.lines("excluded_file_names", &mut d.excluded_names);
        c.bool("exclude_files_without_extension", &mut d.exclude_no_extension);
        c.bool("auto_tmm_enabled", &mut d.auto.by_default);
        for (name, manual) in [
            ("torrent_changed_tmm_enabled", &mut d.auto.manual_on_category_change),
            ("save_path_changed_tmm_enabled", &mut d.auto.manual_on_default_path_change),
            ("category_changed_tmm_enabled", &mut d.auto.manual_on_category_path_change),
        ] {
            let mut automatic = !*manual;
            c.bool(name, &mut automatic);
            *manual = !automatic;
        }
        c.bool("use_category_paths_in_manual_mode", &mut d.auto.category_paths_in_manual);
        c.bool("recheck_completed_torrents", &mut d.recheck_on_completion);
        c.bool("announce_to_all_trackers", &mut d.announce_all_trackers);
        c.bool("announce_to_all_tiers", &mut d.announce_all_tiers);
        if let Some(size) = c.number("torrent_file_size_limit") {
            d.torrent_file_size_limit_mib = (size.max(0) as u64).div_ceil(1024 * 1024).max(1);
        }
        set_mail(&c, &old.mail, &mut d.mail)?;
        if let Some(list) = c.0.get("watched_folders").filter(|v| v.is_array()) {
            d.watched_folders = crate::watch::from_json(&list.to_string());
            if d.watched_folders != old.watched_folders {
                crate::watch::validate(&d.watched_folders)?;
            }
        }
        if let Some(bad) = d
            .excluded_names
            .iter()
            // 以前就存著的不擋：不然別的設定也不能改。
            .filter(|w| !old.excluded_names.contains(w))
            .find(|w| regex::RegexBuilder::new(&crate::rss::rule::wildcard_to_regex(w)).build().is_err())
        {
            return Err(ApiError::bad_params(format!("排除的檔名「{bad}」不是正確的萬用字元樣式")));
        }
        if d != old {
            commands.push(Command::SetDownloadSettings(d));
        }
    }
    if let Some(old) = b.speed_settings() {
        let mut s = old;
        c.rate("dl_limit", &mut s.download);
        c.rate("up_limit", &mut s.upload);
        c.rate("alt_dl_limit", &mut s.alt_download);
        c.rate("alt_up_limit", &mut s.alt_upload);
        c.bool("scheduler_enabled", &mut s.scheduler);
        c.bool("limit_utp_rate", &mut s.limit_utp);
        c.bool("limit_lan_peers", &mut s.limit_lan);
        for (hour, minute, time) in [
            ("schedule_from_hour", "schedule_from_min", &mut s.schedule.start),
            ("schedule_to_hour", "schedule_to_min", &mut s.schedule.end),
        ] {
            let part = |name, now: u32| c.number(name).map_or(Some(now), |v| u32::try_from(v).ok());
            let (h, m) = (part(hour, time.hour()), part(minute, time.minute()));
            let new = h.zip(m).and_then(|(h, m)| chrono::NaiveTime::from_hms_opt(h, m, 0));
            *time = new.ok_or_else(|| ApiError::bad_params("排程的時間不正確"))?;
        }
        if let Some(days) = c.number("scheduler_days").and_then(|d| u8::try_from(d).ok()) {
            s.schedule.days = ScheduleDays::from_code(days);
        }
        if s != old {
            commands.push(Command::SetSpeedSettings(s));
        }
    }
    if let Some(old) = b.connection_settings() {
        let mut s = old.clone();
        if let Some(port) = c.number("listen_port") {
            let port = u16::try_from(port).map_err(|_| ApiError::bad_params("連接埠要在 0 到 65535 之間"))?;
            // 0 是隨機挑一個。沒有改的話不要把這次執行的連接埠寫成設定。
            if b.listen_port().or(s.port) != Some(port) {
                s.port = Some(port).filter(|p| *p != 0);
            }
        }
        c.bool("upnp", &mut s.port_forwarding);
        c.bool("dht", &mut s.dht);
        c.bool("pex", &mut s.pex);
        c.bool("lsd", &mut s.lsd);
        c.bool("anonymous_mode", &mut s.anonymous);
        if let Some(n) = c.number("max_active_checking_torrents").and_then(|n| u32::try_from(n).ok()) {
            s.max_checking = n.max(1);
        }
        set_proxy(&c, &old.proxy, &mut s.proxy)?;
        if s != old {
            commands.push(Command::SetConnectionSettings(s));
        }
    }
    if let Some(old) = b.queue_settings() {
        let mut q = old;
        c.bool("queueing_enabled", &mut q.enabled);
        c.count("max_active_downloads", &mut q.max_downloads);
        c.count("max_active_uploads", &mut q.max_uploads);
        c.count("max_active_torrents", &mut q.max_active);
        if q != old {
            commands.push(Command::SetQueueSettings(q));
        }
    }
    if let Some(old) = b.connection_limits() {
        let mut l = old;
        c.count("max_connec", &mut l.global);
        c.count("max_connec_per_torrent", &mut l.per_torrent);
        if l != old {
            commands.push(Command::SetConnectionLimits(l));
        }
    }
    if let Some(old) = b.upload_slots() {
        let mut s = old;
        c.count("max_uploads", &mut s.global);
        c.count("max_uploads_per_torrent", &mut s.per_torrent);
        if s != old {
            commands.push(Command::SetUploadSlots(s));
        }
    }
    if let Some(old) = b.global_share_limits() {
        let mut l = old;
        let minutes = |v: &Value| v.as_i64().and_then(|v| u32::try_from(v).ok());
        c.limit("max_ratio_enabled", "max_ratio", &mut l.ratio, |v| v.as_f64().filter(|v| *v >= 0.0));
        c.limit("max_seeding_time_enabled", "max_seeding_time", &mut l.seeding_minutes, minutes);
        c.limit("max_inactive_seeding_time_enabled", "max_inactive_seeding_time", &mut l.inactive_minutes, minutes);
        if let Some(mode) = c.0.get("share_limits_mode").and_then(Value::as_str).and_then(web_api::parse_limits_mode) {
            if mode != ShareLimitsMode::Default {
                l.mode = mode;
            }
        }
        let action = c.number("max_ratio_act").map(ShareLimitAction::from_code);
        if let Some(action) = action.filter(|a| *a != ShareLimitAction::Default) {
            l.action = action;
        }
        if l != old {
            commands.push(Command::SetGlobalShareLimits(l));
        }
    }
    if let Some(old) = b.ip_filter() {
        let mut f = old.clone();
        c.bool("ip_filter_enabled", &mut f.enabled);
        c.text("ip_filter_path", &mut f.path);
        c.lines("banned_IPs", &mut f.banned);
        if f != old {
            commands.push(Command::SetIpFilter(f));
        }
    }
    if let Some(old) = b.auto_trackers() {
        let mut a = old.clone();
        c.bool("add_trackers_enabled", &mut a.enabled);
        c.text("add_trackers", &mut a.list);
        c.bool("add_trackers_from_url_enabled", &mut a.from_url_enabled);
        c.text("add_trackers_url", &mut a.url);
        if a != old {
            commands.push(Command::SetAutoTrackers(a));
        }
    }
    if let (Some(old), Some(new)) = (b.peer_protocol(), c.number("bittorrent_protocol")) {
        let new = match new {
            0 => PeerProtocol::TcpAndUtp,
            1 => PeerProtocol::TcpOnly,
            _ => return Err(ApiError::bad_params("目前的引擎不能只用 μTP")),
        };
        if new != old {
            commands.push(Command::SetPeerProtocol(new));
        }
    }
    if let (Some(old), Some(new)) = (b.encryption(), c.number("encryption")) {
        let new = usize::try_from(new).ok().and_then(|i| EncryptionMode::ALL.get(i).copied());
        let new = new.ok_or_else(|| ApiError::bad_params("encryption 要是 0、1 或 2"))?;
        if new != old {
            commands.push(Command::SetEncryption(new));
        }
    }
    // 只有桌面程式有的先改：不正確時其他的還沒動。
    const ON_DESKTOP: [&str; 3] = ["rss_", "search_", "resolve_peer_countries"];
    if c.0.keys().any(|name| ON_DESKTOP.iter().any(|start| name.starts_with(start))) {
        call.on_desktop(move |app| (set_desktop_preferences(app, &c), Task::none()))?
            .map_err(|e| ApiError::bad_params(e.message()))?;
    }
    for command in commands {
        b.execute(command)?;
    }
    done()
}

fn set_proxy(c: &Changes, old: &ProxySettings, p: &mut ProxySettings) -> Result<(), ApiError> {
    if let Some(kind) = c.0.get("proxy_type").and_then(Value::as_str) {
        let known = ProxyKind::ALL.into_iter().find(|k| proxy_type(*k) == kind);
        p.kind = known.ok_or_else(|| ApiError::bad_params("proxy_type 要是 None、SOCKS5 或 HTTP"))?;
    }
    c.text("proxy_ip", &mut p.host);
    p.host = p.host.trim().to_string();
    if let Some(port) = c.number("proxy_port") {
        let port = u16::try_from(port).ok().filter(|p| *p > 0);
        p.port = port.ok_or_else(|| ApiError::bad_params("Proxy 的連接埠要在 1 到 65535 之間"))?;
    }
    if p.kind != ProxyKind::None && p.host.is_empty() {
        return Err(ApiError::bad_params("沒有填 proxy 伺服器的主機"));
    }
    c.bool("proxy_auth_enabled", &mut p.auth);
    c.text("proxy_username", &mut p.username);
    c.bool("proxy_hostname_lookup", &mut p.hostname_lookup);
    c.bool("proxy_bittorrent", &mut p.bittorrent);
    c.bool("proxy_peer_connections", &mut p.peers);
    c.bool("proxy_rss", &mut p.rss);
    c.bool("proxy_misc", &mut p.general);
    if (&p.host, p.port) != (&old.host, old.port) {
        p.password.clear();
    }
    c.text("proxy_password", &mut p.password);
    Ok(())
}

fn set_mail(c: &Changes, old: &MailSettings, m: &mut MailSettings) -> Result<(), ApiError> {
    c.bool("mail_notification_enabled", &mut m.enabled);
    c.text("mail_notification_sender", &mut m.sender);
    c.text("mail_notification_email", &mut m.recipients);
    c.text("mail_notification_smtp", &mut m.server);
    if let Some(name) = c.0.get("mail_notification_encryption_type").and_then(Value::as_str) {
        let known = SmtpEncryption::ALL.into_iter().find(|e| mail_encryption(*e) == name);
        m.encryption = known.ok_or_else(|| ApiError::bad_params("加密方式要是 None、STARTTLS 或 SMTPS"))?;
    }
    c.bool("mail_notification_auth_enabled", &mut m.auth);
    c.text("mail_notification_username", &mut m.username);
    let less_safe = m.encryption == SmtpEncryption::None && old.encryption != SmtpEncryption::None;
    if m.server != old.server || less_safe {
        m.password.clear();
    }
    c.text("mail_notification_password", &mut m.password);
    if m.enabled && m != old {
        m.check().map_err(ApiError::bad_params)?;
    }
    Ok(())
}
