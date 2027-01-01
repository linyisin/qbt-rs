// qbt-rs — librqbit 後端的測試：單元測試與整合測試共用的工具
// SPDX-License-Identifier: GPL-3.0-or-later

use super::add::{add_torrent_source, is_torrent_file};
use super::*;
use crate::backend::valid_file_name;

mod auto_management;
mod downloads;
mod lifecycle;
mod network;

#[test]
fn download_settings_round_trip_through_settings() {
    let dir = crate::platform::abs("/下載");
    let dir = std::path::Path::new(&dir);
    let mut store = MetadataStore::open_in_memory().unwrap();
    let d = load_download_settings(Some(&store), dir);
    assert_eq!(d, DownloadSettings::with_save_path(&crate::platform::abs("/下載")));
    assert!(d.show_add_dialog && !d.use_download_path && !d.add_stopped, "同 qBittorrent 的預設");
    assert_eq!(d.download_path, crate::platform::abs("/下載/temp"));
    assert!(!d.preallocate && !d.append_extension && !d.unwanted_folder, "同 qBittorrent：三個磁碟選項預設關閉");
    assert!(!d.merge_trackers && d.confirm_merge_trackers, "同 qBittorrent：不合併 tracker、手動加入時詢問");
    assert_eq!(d.disk_options(), librqbit::storage::DiskOptions::default());
    assert!(!d.recheck_on_completion, "同 qBittorrent：完成時不重新檢查");
    assert!(!d.announce_all_trackers && d.announce_all_tiers, "同 qBittorrent：每一層用一個 tracker");
    assert_eq!(d.announce_rules(), librqbit::AnnounceRules::default());
    assert_eq!(d.torrent_file_size_limit(), 100 * 1024 * 1024, "同 qBittorrent：100 MiB");
    let changed = DownloadSettings {
        save_path: "/資料".into(),
        recheck_on_completion: true,
        announce_all_trackers: true,
        announce_all_tiers: false,
        torrent_file_size_limit_mib: 7,
        preallocate: true,
        append_extension: true,
        unwanted_folder: true,
        merge_trackers: true,
        confirm_merge_trackers: false,
        excluded_names: vec!["*.nfo".into(), "sample".into()],
        delete_torrent_file: TorrentFileDelete::Always,
        run_on_finished: "notify-send \"%N\"".into(),
        content_layout: crate::backend::ContentLayout::NoSubfolder,
        stop_condition: crate::backend::StopCondition::FilesChecked,
        mail: crate::mail::MailSettings {
            enabled: true,
            sender: "a@example.com".into(),
            recipients: "b@example.com;c@example.com".into(),
            server: "smtp.example.com:587".into(),
            encryption: crate::mail::SmtpEncryption::StartTls,
            auth: true,
            username: "使用者".into(),
            password: "密碼".into(),
        },
        watched_folders: vec![crate::watch::WatchedFolder {
            path: "/監視".into(),
            recursive: true,
            save_path: "/存放".into(),
            category: "影片".into(),
        }],
        ..d
    };
    save_download_settings(&mut store, &changed).unwrap();
    assert_eq!(load_download_settings(Some(&store), dir), changed);
    // 只存過儲存路徑：未完成的路徑跟著它。
    let mut store = MetadataStore::open_in_memory().unwrap();
    store.set_setting("save_path", crate::platform::abs("/資料")).unwrap();
    assert_eq!(load_download_settings(Some(&store), dir).download_path, crate::platform::abs("/資料/temp"));
    assert!(is_torrent_file("/a/b.TORRENT") && !is_torrent_file("/a/b.txt"));
}

#[test]
fn speed_extras_round_trip_through_settings() {
    let mut store = MetadataStore::open_in_memory().unwrap();
    assert_eq!(load_speed_extras(Some(&store)), SpeedSettings::default(), "沒存過：預設值");
    store.set_setting("scheduler_enabled", 1).unwrap();
    store.set_setting("scheduler_start", "22:00").unwrap();
    store.set_setting("scheduler_end", "壞掉").unwrap();
    store.set_setting("scheduler_days", 9).unwrap();
    store.set_setting("limit_lan", 0).unwrap();
    let s = load_speed_extras(Some(&store));
    assert!(s.scheduler && s.limit_utp && !s.limit_lan);
    assert_eq!(crate::model::speed_schedule::format_time(s.schedule.start), "22:00");
    assert_eq!(s.schedule.end, SpeedSchedule::default().end, "格式不對時用預設值");
    assert_eq!(s.schedule.days, ScheduleDays::Sunday);
}

// Windows 沒有 user-dirs.dirs，`/home/…` 在那裡也不是完整路徑。
#[cfg(unix)]
#[test]
fn xdg_download_dir() {
    let home = std::path::Path::new("/home/someone");
    let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/桌面\"\nXDG_DOWNLOAD_DIR=\"$HOME/下載\"\n";
    assert_eq!(parse_xdg_download_dir(text, home), Some(PathBuf::from("/home/someone/下載")));
    assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"/data/dl\"", home), Some(PathBuf::from("/data/dl")));
    // 指到家目錄本身（user-dirs 停用某個資料夾的寫法）或沒有設定時不採用。
    assert_eq!(parse_xdg_download_dir("XDG_DOWNLOAD_DIR=\"$HOME/\"", home), None);
    assert_eq!(parse_xdg_download_dir("", home), None);
}

#[test]
fn ratio_follows_qbittorrent() {
    assert_eq!(real_ratio(0, 0, 0), 0.0);
    assert_eq!(real_ratio(10, 0, 0), MAX_RATIO);
    assert_eq!(real_ratio(50, 100, 100), 0.5);
    // 直接做種現成的檔案：下載量幾乎是 0，改用已完成量當分母。
    assert_eq!(real_ratio(500, 0, 1000), 0.5);
    assert_eq!(real_ratio(u64::MAX, 1, 1), MAX_RATIO);
}

#[test]
fn pieces_are_downsampled_conservatively() {
    let have = vec![true, true, false, true];
    assert_eq!(downsample_pieces(&have, 10), have);
    assert_eq!(downsample_pieces(&have, 2), vec![true, false]);
    let many: Vec<bool> = (0..10_000).map(|i| i % 100 != 0).collect();
    let cells = downsample_pieces(&many, MAX_PIECE_CELLS);
    assert_eq!(cells.len(), MAX_PIECE_CELLS);
}

#[test]
fn bytes_source_needs_no_file() {
    let data = crate::watch::tests::torrent_bytes();
    let add = add_torrent_source(&AddSource::Bytes { name: "監視".into(), data: data.clone() }, u64::MAX).unwrap();
    assert!(matches!(add, AddTorrent::TorrentFileBytes(b) if b.as_ref() == data.as_slice()));
}

#[test]
fn engine_errors_become_actionable_messages() {
    for raw in ["No space left on device (os error 28)", "Permission denied (os error 13)", "something odd"] {
        let message = friendly_engine_error(raw);
        assert!(message.contains('請'), "{message}");
        assert!(!message.contains("os error"), "不直接顯示原始錯誤：{message}");
    }
}

#[test]
fn protocol_maps_to_listener_mode_and_round_trips() {
    assert!(matches!(listener_mode(PeerProtocol::TcpOnly), ListenerMode::TcpOnly));
    assert!(matches!(listener_mode(PeerProtocol::TcpAndUtp), ListenerMode::TcpAndUtp));
    for p in [PeerProtocol::TcpOnly, PeerProtocol::TcpAndUtp] {
        assert_eq!(PeerProtocol::from_key(p.key()), Some(p));
    }
    assert_eq!(PeerProtocol::from_key("??"), None);
    assert_eq!(PeerProtocol::default(), PeerProtocol::TcpAndUtp, "同 qBittorrent");
}

#[test]
fn encryption_modes_map_to_librqbit() {
    use librqbit::EncryptionPolicy as P;
    assert_eq!(encryption_policy(EncryptionMode::Allow), P::Enabled);
    assert_eq!(encryption_policy(EncryptionMode::Require), P::Required);
    assert_eq!(encryption_policy(EncryptionMode::Disable), P::Disabled);
    for m in EncryptionMode::ALL {
        assert_eq!(EncryptionMode::from_key(m.key()), Some(m));
    }
}

#[test]
fn transient_none_state_is_not_an_error() {
    assert!(is_transient_engine_error("bug: torrent in broken \"None\" state"));
    assert!(!is_transient_engine_error("No space left on device"));
}

#[test]
fn command_line_switches_override_saved_connection_settings() {
    let mut config = EngineConfig::platform_default();
    let saved = ConnectionSettings { pex: false, max_checking: 3, ..ConnectionSettings::default() };
    assert_eq!(effective_connection(&config, &saved), saved, "沒有命令列選項時照儲存的");
    config.dht = false;
    config.upnp = false;
    let net = effective_connection(&config, &saved);
    assert!(!net.dht && !net.port_forwarding, "--no-dht／--no-upnp 優先");
    assert!(net.lsd && !net.pex && net.max_checking == 3);
    // 儲存與讀回。
    let mut store = MetadataStore::open_in_memory().unwrap();
    assert_eq!(load_connection_settings(Some(&store)), ConnectionSettings::default());
    let changed = ConnectionSettings {
        port: Some(6881),
        port_forwarding: false,
        dht: false,
        pex: false,
        lsd: false,
        max_checking: 4,
        anonymous: true,
        proxy: ProxySettings {
            kind: ProxyKind::Http,
            host: "127.0.0.1".into(),
            port: 3128,
            rss: true,
            ..ProxySettings::default()
        },
    };
    save_connection_settings(&mut store, &changed).unwrap();
    assert_eq!(load_connection_settings(Some(&store)), changed);
}

#[test]
fn random_ports_are_in_range() {
    for _ in 0..100 {
        let port = random_port();
        assert!((10_000..60_000).contains(&port));
    }
}

// ───────────────────────────── 整合測試：真的跑 librqbit ─────────────────────────────

use crate::model::TorrentState;

/// 測試用的暫存資料夾，結束時刪除。
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("qbt-rs-{label}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 測試用的監聽埠：每次給不同的，而且 TCP 與 UDP 都能綁。
/// 只用 20000～31999：各系統配給對外連線的臨時埠都在這個範圍之外（Linux 從 32768、Windows 與 macOS 從
/// 49152 開始）。之前讓系統配一個埠再放開，偶爾會在引擎綁定之前被同時執行的測試拿走。
fn free_port() -> u16 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    // 同時跑兩份測試程式時從不同的地方開始。
    let start = std::process::id().wrapping_mul(97);
    loop {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let port = 20_000 + (start.wrapping_add(n) % 12_000) as u16;
        if std::net::TcpListener::bind(("::", port)).is_ok() && std::net::UdpSocket::bind(("::", port)).is_ok() {
            return port;
        }
    }
}

/// 等引擎啟動；啟動失敗時直接顯示原因（不要等到逾時）。
fn wait_ready(backend: &LibrqbitBackend) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !backend.is_ready() {
        if let Some(error) = backend.peek_startup_error() {
            panic!("引擎無法啟動：{} {:?}", error.message(), error.detail);
        }
        assert!(Instant::now() < deadline, "等太久：引擎啟動");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 反覆輪詢直到條件成立；逾時就失敗。
fn wait_for<T>(what: &str, seconds: u64, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "等太久：{what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn snapshot(backend: &LibrqbitBackend, id: &TorrentId) -> Option<TorrentSnapshot> {
    backend.poll(0).changed.into_iter().find(|t| &t.id == id)
}

#[test]
fn valid_file_names() {
    assert_eq!(valid_file_name("  a/b//c  "), "a_b_c");
    assert_eq!(valid_file_name(".."), "_");
    assert_eq!(valid_file_name("一\u{7}二"), "一_二");
}

#[test]
fn v2_add_errors_are_explained() {
    let magnet = v2_add_error("magnet link didn't contain a BTv1 infohash").unwrap();
    assert!(magnet.what.contains("v2"));
    let layers =
        v2_add_error(&format!("{}: v2 piece_layers missing entry", librqbit::V2_PIECE_LAYERS_MISSING)).unwrap();
    assert!(layers.what.contains("piece layers"));
    assert!(v2_add_error("connection refused").is_none());
}

#[test]
fn peer_flags_follow_qbittorrent() {
    let flags = librqbit::PeerFlags {
        interesting: true,
        remote_choked: false,
        remote_interested: true,
        choked: false,
        incoming: true,
        rc4_encrypted: true,
        from_pex: true,
        ..Default::default()
    };
    let (text, description) = peer_flags(&flags, true);
    assert_eq!(text, "D U I X E P");
    assert_eq!(description.lines().count(), 6);
    assert!(description.starts_with("D = "));
    // 對方 choke 我方、雙方都不感興趣。
    let idle = librqbit::PeerFlags { remote_choked: true, ..Default::default() };
    assert_eq!(peer_flags(&idle, false).0, "?");
    let waiting = librqbit::PeerFlags {
        interesting: true,
        remote_choked: true,
        plaintext_encrypted: true,
        from_dht: true,
        ..Default::default()
    };
    assert_eq!(peer_flags(&waiting, false).0, "d ? H e");
    // 對方想下載、我方用 optimistic slot 傳給它；被 choke 的顯示 u。
    let optimistic =
        librqbit::PeerFlags { remote_interested: true, optimistic: true, remote_choked: true, ..Default::default() };
    assert_eq!(peer_flags(&optimistic, false).0, "U O");
    let choked =
        librqbit::PeerFlags { remote_interested: true, choked: true, remote_choked: true, ..Default::default() };
    assert_eq!(peer_flags(&choked, false).0, "u");
}

#[test]
fn web_seed_errors_are_explained() {
    assert!(friendly_web_seed_error("HTTP 404 Not Found").contains("HTTP 404"));
    assert!(friendly_web_seed_error("HTTP 503 Service Unavailable").contains("暫時無法使用"));
    assert!(friendly_web_seed_error("HTTP 403 Forbidden").contains("拒絕"));
    assert!(friendly_web_seed_error("the server does not support range requests").contains("不支援分段下載"));
    assert!(friendly_web_seed_error("piece 3: i am probably a bogus peer. dying.").contains("不符"));
    assert!(friendly_web_seed_error("the server did not respond in time").contains("沒有回應"));
    assert!(friendly_web_seed_error("request failed: error sending request").contains("連不上"));
    // 不會把英文原文直接給使用者看。
    assert!(!friendly_web_seed_error("something else entirely").is_ascii());
}
