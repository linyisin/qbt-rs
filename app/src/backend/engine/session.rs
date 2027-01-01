// qbt-rs — librqbit 後端：啟動 librqbit 的 session
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 建立 librqbit 的 session。
/// 連線協定 → librqbit 的監聽模式。librqbit 只有在有 uTP 監聽 socket 時才會主動用 uTP 連線，
/// 所以「只用 TCP」時連出去也只用 TCP。
pub(super) fn listener_mode(protocol: PeerProtocol) -> ListenerMode {
    match protocol {
        PeerProtocol::TcpOnly => ListenerMode::TcpOnly,
        PeerProtocol::TcpAndUtp => ListenerMode::TcpAndUtp,
    }
}

/// 加密模式 → librqbit（fork 補上的 MSE/PE）的加密政策。
pub(super) fn encryption_policy(mode: EncryptionMode) -> librqbit::EncryptionPolicy {
    match mode {
        EncryptionMode::Allow => librqbit::EncryptionPolicy::Enabled,
        EncryptionMode::Require => librqbit::EncryptionPolicy::Required,
        EncryptionMode::Disable => librqbit::EncryptionPolicy::Disabled,
    }
}

/// DHT 的節點清單多久存一次（librqbit 預設每分鐘整個重寫）。舊一點沒關係，下次啟動一樣找得到節點。
const DHT_SAVE_EVERY: Duration = Duration::from_secs(15 * 60);

/// 隨機挑的埠被占用時最多試幾個。
pub(super) const RANDOM_PORT_ATTEMPTS: usize = 5;

/// 啟動引擎；失敗時用 `pick` 換一個埠再試，總共試 `attempts` 次。回傳引擎與實際用的埠。
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_session_retrying(
    config: &EngineConfig,
    net: &ConnectionSettings,
    downloads: &DownloadSettings,
    mut port: u16,
    attempts: usize,
    mut pick: impl FnMut() -> u16,
    protocol: PeerProtocol,
    encryption: EncryptionMode,
) -> Result<(Arc<Session>, u16), BackendError> {
    let mut tried = 1;
    loop {
        match create_session(config, net, downloads, port, protocol, encryption).await {
            Ok(session) => return Ok((session, port)),
            Err(error) if tried >= attempts => return Err(error),
            Err(error) => {
                eprintln!("連接埠 {port} 無法使用，換一個再試：{}", error.detail.as_deref().unwrap_or_default());
                port = pick();
                tried += 1;
            }
        }
    }
}

pub(super) async fn create_session(
    config: &EngineConfig,
    net: &ConnectionSettings,
    downloads: &DownloadSettings,
    port: u16,
    protocol: PeerProtocol,
    encryption: EncryptionMode,
) -> Result<Arc<Session>, BackendError> {
    let folder_error = |path: &std::path::Path, e: std::io::Error| {
        BackendError::new(
            format!("無法建立資料夾「{}」", path.display()),
            "請確認有寫入權限，或用 --download-dir／--data-dir 指定其他資料夾",
        )
        .with_detail(e.to_string())
    };
    std::fs::create_dir_all(&config.download_dir).map_err(|e| folder_error(&config.download_dir, e))?;
    let session_dir = config.data_dir.join("session");
    std::fs::create_dir_all(&session_dir).map_err(|e| folder_error(&session_dir, e))?;

    // 關掉 IPv6 的電腦（例如 Linux 開機參數 ipv6.disable=1）建不了 [::] 的 socket，整個引擎會
    // 起不來；這時只用 IPv4（librqbit upstream #666）。
    let ipv6 = ipv6_available();
    if !ipv6 {
        crate::log::log_msg("這台電腦沒有啟用 IPv6，只使用 IPv4 連線".to_string(), crate::log::MsgType::Info);
    }
    let options = SessionOptions {
        dht: net.dht.then(|| DhtSessionConfig {
            bootstrap_addrs: None,
            port: None,
            persistence: Some(DhtPersistenceConfig {
                dump_interval: Some(DHT_SAVE_EVERY),
                config_filename: Some(config.data_dir.join("dht.json")),
            }),
        }),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json { folder: Some(session_dir) }),
        // 注意：預設的 listen 是 None，會關掉外來連線與做種（CLAUDE.md「地雷」）。
        listen: Some(ListenerOptions {
            mode: listener_mode(protocol),
            listen_addr: listen_addr(ipv6, port),
            ipv4_only: !ipv6,
            enable_upnp_port_forwarding: net.port_forwarding,
            // qBittorrent 的「使用 UPnP / NAT-PMP 連接埠轉發」同時開啟兩者。
            enable_natpmp_port_forwarding: net.port_forwarding,
            ..ListenerOptions::default()
        }),
        disable_local_service_discovery: !net.lsd,
        disable_pex: !net.pex,
        anonymous_mode: net.anonymous,
        // .!qB 副檔名、.unwanted 資料夾、預先配置（「選項 → 下載」）。
        disk: downloads.disk_options(),
        announce_rules: downloads.announce_rules(),
        concurrent_init_limit: Some(net.max_checking.max(1) as usize),
        connect: Some(librqbit::ConnectionOptions {
            encryption: encryption_policy(encryption),
            // qBittorrent「用於 BitTorrent」：tracker 一律走 proxy，peer 只在「peer 連線也用」時。
            proxy_url: net.proxy.bittorrent_url(),
            proxy_trackers_only: !net.proxy.peers,
            ..librqbit::ConnectionOptions::default()
        }),
        client_name_and_version: Some(format!("qbt-rs {}", env!("CARGO_PKG_VERSION"))),
        ipv4_only: !ipv6,
        ..SessionOptions::default()
    };
    Session::new_with_opts(config.download_dir.clone(), options).await.map_err(|e| {
        let detail = format!("{e:#}");
        // fork 的 JsonSessionPersistenceStore 讀不懂檔案時的說明。
        let how = if detail.contains("deserializing session database") {
            "torrent 清單的檔案（資料資料夾裡的 session/session.json）損壞，請從備份還原這個檔案。把它改名後可以用空的清單啟動，已下載的檔案不受影響".to_string()
        } else {
            format!("可能是連接埠 {port} 已經被其他程式使用，請關閉其他 BT 軟體，或用 --port 換一個連接埠")
        };
        BackendError::new("BT 引擎無法啟動", how).with_detail(detail)
    })
}

/// 這台電腦能不能建立 IPv6 的 socket。
pub(super) fn ipv6_available() -> bool {
    std::net::UdpSocket::bind((std::net::Ipv6Addr::UNSPECIFIED, 0)).is_ok()
}

/// 監聽的位址：有 IPv6 時用 `[::]`（同時收 IPv4、IPv6），沒有時用 `0.0.0.0`。
pub(super) fn listen_addr(ipv6: bool, port: u16) -> SocketAddr {
    if ipv6 {
        SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 0], port))
    } else {
        SocketAddr::from(([0, 0, 0, 0], port))
    }
}
