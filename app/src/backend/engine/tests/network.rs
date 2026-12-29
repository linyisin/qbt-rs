// qbt-rs — librqbit 後端的整合測試（真的跑引擎）：連線：tracker、加密、web seed、IP 過濾、監聽埠
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 檔案優先度：一般／最高／不下載。要真的設進引擎（fork 的 update_file_priorities 與 only_files），
/// 而且 librqbit 不保存優先度，重新啟動後要從資料庫讀回來再設定一次。
#[test]
fn listens_on_ipv4_without_ipv6() {
    assert_eq!(listen_addr(false, 6881), SocketAddr::from(([0, 0, 0, 0], 6881)));
    assert_eq!(listen_addr(true, 6881), SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 0], 6881)));
}

/// IP 過濾：過濾檔（.p2p）加上手動封鎖的 IP 交給引擎；狀態說明封鎖了幾個範圍。不連網路。
#[test]
fn ip_filter_reaches_the_engine() {
    let root = TempDir::new("ip-filter");
    let filter = root.0.join("過濾.p2p");
    std::fs::write(&filter, "# 註解\nSome:Org:10.0.0.0-10.0.0.255\n壞掉的一行\n").unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir: root.0.join("資料"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    assert_eq!(backend.ip_filter(), Some(IpFilterSettings::default()), "預設關閉");
    let blocked = |ip: &str| backend.shared.engine.get().unwrap().session.blocklist.load().has(ip.parse().unwrap());

    let bad = IpFilterSettings { enabled: false, path: String::new(), banned: vec!["不是位址".into()] };
    assert!(backend.execute(Command::SetIpFilter(bad)).unwrap_err().message().contains("不是正確的 IP"));

    // 手動封鎖的 IP 不受開關影響（同 qBittorrent）。
    let settings =
        IpFilterSettings { enabled: false, path: filter.display().to_string(), banned: vec!["203.0.113.7".into()] };
    backend.execute(Command::SetIpFilter(settings.clone())).unwrap();
    wait_for("手動封鎖", 10, || blocked("203.0.113.7").then_some(()));
    assert!(!blocked("10.0.0.5"), "過濾檔沒有啟用");

    backend.execute(Command::SetIpFilter(IpFilterSettings { enabled: true, ..settings })).unwrap();
    wait_for("過濾檔生效", 10, || blocked("10.0.0.5").then_some(()));
    assert!(blocked("::ffff:10.0.0.9"), "IPv4 對應的 IPv6 位址也擋");
    assert!(blocked("203.0.113.7"));
    assert_eq!(backend.ip_filter_status().as_deref(), Some("已封鎖 1 個範圍，1 行格式不對而略過"));

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 自動加到新下載的 tracker（qBittorrent「選項 → BitTorrent」）：設定裡的清單，加上從網址
/// （本機的 HTTP 伺服器）下載的清單，都加到之後新增的 torrent。不連外部網路。
#[test]
fn auto_trackers_are_added_to_new_downloads() {
    use std::io::{Read, Write};
    let root = TempDir::new("auto-trackers");
    let download_dir = root.0.join("下載");
    let data_dir = root.0.join("資料");
    std::fs::create_dir_all(&download_dir).unwrap();
    // 本機的 tracker 清單網址。
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let list_url = format!("http://{}/trackers.txt", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = "udp://from-url.example:6969/announce\n\nhttp://a.example/announce\n";
            let _ =
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });

    let content: Vec<u8> = (0..256 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 9) as u8).collect();
    let file = download_dir.join("清單測試.bin");
    std::fs::write(&file, &content).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
        librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("清單測試.torrent");
    std::fs::write(&torrent_path, &bytes).unwrap();

    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: download_dir.clone(),
        data_dir: data_dir.clone(),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    assert_eq!(backend.auto_trackers(), Some(AutoTrackers::default()), "預設關閉（同 qBittorrent）");
    let auto = AutoTrackers {
        enabled: true,
        list: "http://a.example/announce\n\n  udp://b.example:1337/announce  \n".into(),
        from_url_enabled: true,
        url: list_url,
    };
    backend.execute(Command::SetAutoTrackers(auto.clone())).unwrap();
    wait_for("下載 tracker 清單", 15, || data_dir.join(TRACKERS_FROM_URL_FILE).exists().then_some(()));
    wait_for("清單生效", 5, || (!backend.shared.lock().trackers_from_url.is_empty()).then_some(()));
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: download_dir.display().to_string(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    let t = wait_for("新增", 30, || backend.poll(0).changed.into_iter().find(|t| t.name == "清單測試.bin"));
    let trackers: Vec<(&str, u32)> = t.trackers.iter().map(|e| (e.url.as_str(), e.tier)).collect();
    assert_eq!(
        trackers,
        [
            ("http://a.example/announce", 0),
            ("udp://b.example:1337/announce", 1),
            ("udp://from-url.example:6969/announce", 2)
        ],
        "設定的清單與網址下載的清單都加上，各自的層級接在前面的之後，重複的只加一次"
    );
    assert_eq!(backend.auto_trackers(), Some(auto));

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 連網測試：從真的 swarm 下載公開 torrent 的一部分（預設略過）。
/// `QBT_ONLINE_TORRENT=/路徑/x.torrent cargo test --release online_public_torrent -- --ignored --nocapture`
/// 可以再加 `QBT_GEOIP_GZ=/路徑/dbip-country-lite.mmdb.gz` 一起查 peer 的國家。
/// UPnP 關閉（不動路由器）；DHT 開啟，跟一般使用一樣找 peer。下載到 50 MiB 就停並刪除檔案。
#[test]
#[ignore = "需要網路，用 QBT_ONLINE_TORRENT 指定 .torrent"]
fn online_public_torrent() {
    let Ok(torrent) = std::env::var("QBT_ONLINE_TORRENT") else { panic!("請用 QBT_ONLINE_TORRENT 指定 .torrent") };
    let geoip = std::env::var("QBT_GEOIP_GZ").ok().map(|p| {
        let raw = crate::geoip::gunzip(&std::fs::read(p).unwrap()).unwrap();
        crate::geoip::GeoIpDatabase::load(raw).unwrap()
    });
    let root = TempDir::new("engine-online");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("dl"),
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: true,
        lsd: false,
    });
    wait_ready(&backend);
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    let started = Instant::now();
    let target = 50 * 1024 * 1024;
    let mut last_print = Instant::now();
    let t = wait_for("下載到 50 MiB", 600, || {
        let delta = backend.poll(0);
        if let Some(error) = delta.errors.first() {
            panic!("{error:?}");
        }
        let t = delta.changed.into_iter().next()?;
        if last_print.elapsed() > Duration::from_secs(5) {
            last_print = Instant::now();
            println!(
                "{:>5.1}s {:?} {:.1} MiB 下載 {:.1} KiB/s 種子 {} ({:?}) 下載者 {} ({:?})",
                started.elapsed().as_secs_f64(),
                t.state,
                t.completed_size as f64 / 1048576.0,
                t.download_rate as f64 / 1024.0,
                t.seeds_connected,
                t.seeds_total,
                t.leechers_connected,
                t.leechers_total
            );
        }
        (t.completed_size >= target).then_some(t)
    });
    let elapsed = started.elapsed();
    println!(
        "名稱 {}，{:.1} MiB／{:?}，平均 {:.1} MiB/s",
        t.name,
        t.completed_size as f64 / 1048576.0,
        elapsed,
        t.completed_size as f64 / 1048576.0 / elapsed.as_secs_f64()
    );
    for tr in &t.trackers {
        println!(
            "tracker {} {:?} 種子 {:?} 下載者 {:?} 完成 {:?} 訊息「{}」",
            tr.url, tr.state, tr.num_seeds, tr.num_leeches, tr.num_downloaded, tr.message
        );
    }
    let peers = backend.peers(&t.id);
    println!("peer {} 個", peers.len());
    for p in peers.iter().take(12) {
        let country = geoip.as_ref().and_then(|db| db.lookup(p.ip.parse().ok()?)).unwrap_or_default();
        println!(
            "  {:<40} {:<4} {:<6} {:<12} {:<24} 進度 {:?} 相關性 {:?} ↓{} 國家 {}",
            p.ip,
            p.connection,
            p.flags,
            p.flags_description.lines().next().unwrap_or(""),
            p.client,
            p.progress,
            p.relevance,
            p.download_rate,
            country
        );
    }
    assert!(!peers.is_empty());
    assert!(peers.iter().any(|p| p.progress.is_some_and(|v| v > 0.99)), "應該有完整的種子");
    assert!(peers.iter().all(|p| !p.flags.is_empty()));
    if let Some(db) = &geoip {
        let resolved = peers.iter().filter(|p| p.ip.parse().ok().and_then(|ip| db.lookup(ip)).is_some()).count();
        println!("查得到國家的 peer：{resolved}／{}", peers.len());
    }
    let session = backend.poll(0).session;
    println!("外部 IP {:?}，可用空間 {:?}", session.external_ip, session.free_space);
    assert!(session.free_space.is_some());

    // 個別限速：設 512 KiB/s，量 15 秒的平均。
    backend.execute(Command::SetDownloadLimit { ids: vec![t.id.clone()], limit: 512 * 1024 }).unwrap();
    std::thread::sleep(Duration::from_secs(3));
    // 用實際收到的位元組數量（不是驗證完成的 piece：限速時頻寬分散到很多 peer，各自的 piece
    // 都只完成一部分，完成量會落後）。
    let before = snapshot(&backend, &t.id).unwrap().total_downloaded;
    std::thread::sleep(Duration::from_secs(15));
    let after = snapshot(&backend, &t.id).unwrap().total_downloaded;
    let rate = (after - before) as f64 / 15.0 / 1024.0;
    println!("限速 512 KiB/s 時的平均：{rate:.1} KiB/s");
    assert!(rate < 512.0 * 1.25, "限速沒有生效：{rate:.1} KiB/s");
    assert!(rate > 512.0 * 0.6, "限速太嚴：{rate:.1} KiB/s");

    // 強制重新宣告：tracker 的下次宣告時間要重新開始算。
    backend.execute(Command::Reannounce(vec![t.id.clone()])).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    let again = snapshot(&backend, &t.id).unwrap();
    for tr in &again.trackers {
        println!(
            "重新宣告後 tracker {} {:?} 種子 {:?} 下載者 {:?} 下次 {:?} 秒 訊息「{}」",
            tr.url, tr.state, tr.num_seeds, tr.num_leeches, tr.next_announce_secs, tr.message
        );
    }

    let before = backend.poll(0).revision;
    backend.execute(Command::Remove { ids: vec![t.id.clone()], delete_files: true }).unwrap();
    wait_for("移除", 30, || backend.poll(before).removed.contains(&t.id).then_some(()));
    wait_for("刪除下載的檔案", 30, || {
        (!root.0.join("dl").join("debian-13.8.0-amd64-netinst.iso").exists() || !t.name.starts_with("debian"))
            .then_some(())
    });
    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// 指定的埠被占用：引擎不啟動，說明原因（不換埠，使用者指定的就照用）。
#[test]
fn occupied_port_reports_why() {
    let root = TempDir::new("engine-occupied");
    let blocker = std::net::TcpListener::bind("[::]:0").unwrap();
    let port = blocker.local_addr().unwrap().port();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("dl"),
        data_dir: root.0.join("data"),
        listen_port: Some(port),
        upnp: false,
        dht: false,
        lsd: false,
    });
    let error = wait_for("啟動失敗的訊息", 20, || backend.poll(0).errors.into_iter().next());
    assert_eq!(error.what, "BT 引擎無法啟動");
    assert!(error.how.contains(&port.to_string()), "{error:?}");
    assert!(!backend.is_ready());
    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 隨機挑的埠被占用時換一個再試。
#[test]
fn random_port_retries_when_taken() {
    let root = TempDir::new("engine-retry");
    let blocker = std::net::TcpListener::bind("[::]:0").unwrap();
    let taken = blocker.local_addr().unwrap().port();
    let free = free_port();
    let config = EngineConfig {
        download_dir: root.0.join("dl"),
        data_dir: root.0.join("data"),
        listen_port: None,
        upnp: false,
        dht: false,
        lsd: false,
    };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let mut picked = 0;
    let net = effective_connection(&config, &ConnectionSettings::default());
    let result = rt.block_on(create_session_retrying(
        &config,
        &net,
        &DownloadSettings::with_save_path(&config.download_dir.display().to_string()),
        taken,
        RANDOM_PORT_ATTEMPTS,
        || {
            picked += 1;
            free
        },
        PeerProtocol::default(),
        EncryptionMode::default(),
    ));
    let (session, port) = result.expect("第二個埠可以用");
    assert_eq!((port, picked), (free, 1));
    assert_eq!(session.listen_addr().map(|a| a.port()), Some(free));
    rt.block_on(session.stop());
    // 只試一次（使用者指定的埠）：直接失敗。
    let once = rt.block_on(create_session_retrying(
        &config,
        &net,
        &DownloadSettings::with_save_path(&config.download_dir.display().to_string()),
        taken,
        1,
        || unreachable!(),
        PeerProtocol::default(),
        EncryptionMode::default(),
    ));
    assert!(once.is_err());
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// Tracker 狀態與 scrape（fork 補上的）：本機假的 HTTP tracker，一個正常、一個拒絕。
/// Tracker 分頁要顯示狀態與訊息，列表括號裡的 swarm 數量來自 scrape。
#[test]
fn tracker_status_comes_from_announce_and_scrape() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let root = TempDir::new("engine-tracker");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&download_dir).unwrap();
    let file = download_dir.join("資料.bin");
    std::fs::write(&file, vec![5u8; 48 * 1024]).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let ok = format!("http://127.0.0.1:{port}/announce");
    let fail = format!("http://127.0.0.1:{port}/fail/announce");

    let torrent = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions {
            name: None,
            // 同一層：先用拒絕的，再換下一個。
            trackers: vec![fail.clone(), ok.clone()],
            piece_length: Some(16 * 1024),
        };
        librqbit::create_torrent(&file, options, &spawner).await.unwrap()
    });
    let info_hash = torrent.info_hash().0;
    let torrent_path = root.0.join("資料.torrent");
    std::fs::write(&torrent_path, torrent.as_bytes().unwrap()).unwrap();

    // 假 tracker：/announce 成功（5 種子 3 下載者），/scrape 回 6／42／4，/fail/announce 拒絕。
    rt.spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let body: Vec<u8> = if path.starts_with("/fail/") {
                    b"d14:failure reason11:not allowede".to_vec()
                } else if path.starts_with("/scrape") {
                    let mut b = b"d5:filesd20:".to_vec();
                    b.extend_from_slice(&info_hash);
                    b.extend_from_slice(b"d8:completei6e10:downloadedi42e10:incompletei4eeee");
                    b
                } else {
                    b"d8:completei5e10:incompletei3e8:intervali1800e5:peers0:e".to_vec()
                };
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();

    let t = wait_for("tracker 回報完成", 30, || {
        backend.poll(0).changed.into_iter().find(|t| {
            t.trackers.len() == 2
                && t.trackers.iter().any(|e| e.url == ok && e.num_downloaded == Some(42))
                && t.trackers.iter().any(|e| e.url == fail && e.state == TrackerState::TrackerError)
        })
    });
    let ok_entry = t.trackers.iter().find(|e| e.url == ok).unwrap();
    assert_eq!(ok_entry.state, TrackerState::Working);
    assert_eq!((ok_entry.num_seeds, ok_entry.num_leeches, ok_entry.num_peers), (Some(6), Some(4), Some(0)));
    assert!(ok_entry.next_announce_secs.is_some_and(|s| s > 0));
    let fail_entry = t.trackers.iter().find(|e| e.url == fail).unwrap();
    assert_eq!(fail_entry.message, "not allowed");
    assert_eq!((t.seeds_total, t.leechers_total), (Some(6), Some(4)), "swarm 數量取最大值");
    assert_eq!(t.current_tracker, ok);
    // qBittorrent 的宣告狀態旗標（AnnounceStatus）也要看得出有 tracker 回報錯誤。
    use crate::model::torrent::AnnounceStatus;
    assert!(AnnounceStatus::from_trackers(&t.trackers).contains(AnnounceStatus::HAS_TRACKER_ERROR));

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 協定加密（fork 補上的 MSE/PE）：qbt-rs 設成「要求加密」，從一個也要求加密的 librqbit 做種端下載。
/// 雙方都不接受明文，下載得完就表示設定真的傳進了引擎，資料也真的走加密連線。
/// 做種端的位址由本機的假 tracker 提供（不連外部網路）。
#[test]
fn required_encryption_downloads_from_encrypted_seeder() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let root = TempDir::new("engine-encryption");
    let seed_dir = root.0.join("seed");
    let download_dir = root.0.join("dl");
    let data_dir = root.0.join("data");
    std::fs::create_dir_all(&seed_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let file = seed_dir.join("加密.bin");
    let content: Vec<u8> = (0..200 * 1024u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 9) as u8).collect();
    std::fs::write(&file, &content).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let tracker = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let tracker_url = format!("http://127.0.0.1:{}/announce", tracker.local_addr().unwrap().port());

    let (torrent_bytes, seeder) = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions {
            name: None,
            trackers: vec![tracker_url.clone()],
            piece_length: Some(16 * 1024),
        };
        let bytes = librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap();
        let seeder = Session::new_with_opts(
            seed_dir.clone(),
            SessionOptions {
                dht: None,
                persistence: None,
                listen: Some(ListenerOptions {
                    mode: ListenerMode::TcpOnly,
                    listen_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
                    ..ListenerOptions::default()
                }),
                connect: Some(librqbit::ConnectionOptions {
                    encryption: librqbit::EncryptionPolicy::Required,
                    ..librqbit::ConnectionOptions::default()
                }),
                disable_local_service_discovery: true,
                disable_trackers: true,
                ..SessionOptions::default()
            },
        )
        .await
        .unwrap();
        let handle = seeder
            .add_torrent(
                AddTorrent::from_bytes(bytes.clone()),
                Some(AddTorrentOptions { overwrite: true, disable_trackers: true, ..AddTorrentOptions::default() }),
            )
            .await
            .unwrap()
            .into_handle()
            .unwrap();
        handle.wait_until_completed().await.unwrap();
        (bytes, seeder)
    });
    let seeder_port = seeder.listen_addr().unwrap().port();

    // 假 tracker：回傳做種端的位址（compact 格式：4 bytes IP + 2 bytes 埠）。間隔 30 分鐘，
    // 所以宣告次數會增加只可能是「強制重新宣告」。
    let announces = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&announces);
    rt.spawn(async move {
        loop {
            let Ok((mut stream, _)) = tracker.accept().await else { return };
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = stream.read(&mut buf).await;
                let mut body = b"d8:intervali1800e5:peers6:".to_vec();
                body.extend_from_slice(&[127, 0, 0, 1]);
                body.extend_from_slice(&seeder_port.to_be_bytes());
                body.push(b'e');
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    // 和使用者在設定頁選「要求加密」一樣：先寫進資料庫，啟動時讀取。
    MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap().set_setting("encryption", "require").unwrap();
    let torrent_path = root.0.join("加密.torrent");
    std::fs::write(&torrent_path, &torrent_bytes).unwrap();

    let guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: download_dir.clone(),
        data_dir,
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    assert_eq!(backend.encryption(), Some(EncryptionMode::Require));
    // 順便測「完成時重新檢查」（qBittorrent 進階設定）：下載完先檢查一次才算完成。
    let downloads = backend.download_settings().unwrap();
    assert!(!downloads.recheck_on_completion, "同 qBittorrent 預設關閉");
    backend
        .execute(Command::SetDownloadSettings(DownloadSettings { recheck_on_completion: true, ..downloads }))
        .unwrap();
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: true,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    // 個別下載限速（小於一個 16 KiB 區塊也要能下載，fork 的 Limits 分次取得額度）。
    let id = wait_for("torrent 出現", 20, || backend.poll(0).changed.into_iter().next()).id;
    backend.execute(Command::SetDownloadLimit { ids: vec![id.clone()], limit: 12 * 1024 }).unwrap();
    backend.execute(Command::Start(vec![id.clone()])).unwrap();
    // 下載中的 peer：加密（E）、我方感興趣（D 或 d）、對方是做種者（進度 100%、相關性 > 0）。
    // 這一步在 Windows 的 CI 上失敗過一次，原因不明：每 5 秒印出當時的狀態，失敗時看得到。
    let mut next_report = Instant::now() + Duration::from_secs(5);
    let peer = wait_for("peer 的旗標與進度", 30, || {
        let peers = backend.peers(&id);
        if Instant::now() >= next_report {
            next_report += Duration::from_secs(5);
            backend.poll(0);
            let state = backend.shared.lock();
            let torrent = state.snapshots.get(&id.0).map(|(t, _)| (t.state, t.stopped, t.progress, t.trackers.clone()));
            let asked = announces.load(std::sync::atomic::Ordering::SeqCst);
            println!("還沒看到 peer：tracker 收到 {asked} 次宣告；{torrent:?}；{peers:?}");
        }
        peers.into_iter().find(|p| p.flags.contains('E') && p.progress.is_some())
    });
    assert_eq!(peer.progress, Some(1.0), "{peer:?}");
    assert!(peer.flags.split(' ').any(|f| f == "D" || f == "d"), "{peer:?}");
    assert!(peer.flags_description.contains("E = "), "{peer:?}");
    assert!(peer.relevance.is_some_and(|r| r > 0.0), "{peer:?}");
    let limited =
        wait_for("限速生效", 10, || backend.poll(0).changed.into_iter().find(|t| t.download_limit == 12 * 1024));
    assert!(limited.progress < 1.0, "200 KiB 在 12 KiB/s 下不可能這麼快下載完");
    backend.execute(Command::SetDownloadLimit { ids: vec![id.clone()], limit: 0 }).unwrap();
    wait_for("經由加密連線下載完成", 60, || {
        backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.total_downloaded > 0)
    });
    assert_eq!(std::fs::read(download_dir.join("加密.bin")).unwrap(), content, "下載的內容要完全一樣");
    wait_for("完成時重新檢查", 20, || {
        crate::log::messages(None).into_iter().find(|m| m.text.contains("依設定重新檢查「加密.bin」"))
    });
    let done = wait_for("檢查完才記完成時間", 30, || {
        backend.poll(0);
        let t = backend.shared.lock().snapshots.get(&id.0).map(|(t, _)| t.clone())?;
        (t.completed_on.is_some() && !t.state.is_checking()).then_some(t)
    });
    assert_eq!(done.progress, 1.0, "檢查後仍然是完整的");
    assert!(backend.shared.lock().runtime.values().all(|r| !r.unchecked), "只檢查一次");
    backend.execute(Command::SetUploadLimit { ids: vec![id.clone()], limit: 50 * 1024 }).unwrap();

    // 強制重新宣告：tracker 立刻又收到一次宣告。
    let before = announces.load(std::sync::atomic::Ordering::SeqCst);
    assert!(before >= 1);
    backend.execute(Command::Reannounce(vec![id.clone()])).unwrap();
    wait_for("重新宣告", 20, || (announces.load(std::sync::atomic::Ordering::SeqCst) > before).then_some(()));

    drop(backend);
    // 累計下載量與個別限速存在資料庫裡（librqbit 每次開始都從 0 算，也不保存限速）。
    let saved = MetadataStore::open(&root.0.join("data").join("qbt-rs.sqlite")).unwrap().load_all().unwrap();
    let meta = &saved[id.as_str()];
    assert!(meta.total_downloaded >= content.len() as u64, "{meta:?}");
    assert_eq!((meta.download_limit, meta.upload_limit), (0, 50 * 1024));
    drop(guard);
    rt.block_on(seeder.stop());
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// HTTP 來源（BEP 19）：沒有任何使用者，只從本機的 HTTP 伺服器下載。
#[test]
fn downloads_from_web_seed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let root = TempDir::new("engine-web-seed");
    let www = root.0.join("www");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&www).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let file = www.join("網頁種子.bin");
    let content: Vec<u8> = (0..150 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
    std::fs::write(&file, &content).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let server = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://127.0.0.1:{}/", server.local_addr().unwrap().port());
    // 只支援 Range 的迷你 HTTP 伺服器（一個連線一個請求）。
    let served = content.clone();
    rt.spawn(async move {
        loop {
            let Ok((mut stream, _)) = server.accept().await else { return };
            let data = served.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => head.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let expected = "get /%e7%b6%b2%e9%a0%81%e7%a8%ae%e5%ad%90.bin ";
                let range = head.lines().find_map(|l| {
                    let (a, b) = l.strip_prefix("range: bytes=")?.split_once('-')?;
                    Some((a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?))
                });
                let response = match range {
                    Some((a, b)) if head.starts_with(expected) && b < data.len() => {
                        let mut r = format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            b - a + 1
                        )
                        .into_bytes();
                        r.extend_from_slice(&data[a..=b]);
                        r
                    }
                    _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&response).await;
            });
        }
    });

    let bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
        librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    // 在最外層字典加上 "url-list"（指向資料夾，引擎會補上檔名）。
    let mut torrent = format!("d8:url-list{}:{base}", base.len()).into_bytes();
    torrent.extend_from_slice(&bytes[1..]);
    let torrent_path = root.0.join("網頁種子.torrent");
    std::fs::write(&torrent_path, &torrent).unwrap();

    let guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: download_dir.clone(),
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    let done = wait_for("從 HTTP 來源下載完成", 60, || {
        backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.total_downloaded > 0)
    });
    assert_eq!(std::fs::read(download_dir.join("網頁種子.bin")).unwrap(), content, "下載的內容要完全一樣");

    let seeds = backend.web_seeds(&done.id);
    assert_eq!(seeds.len(), 1);
    assert_eq!(seeds[0].url, base);
    assert!(seeds[0].downloaded >= content.len() as u64, "{seeds:?}");
    assert_ne!(seeds[0].state, WebSeedState::Error, "{seeds:?}");
    assert!(seeds[0].message.is_empty());

    // 手動移除與新增（torrent 執行中新增的來源馬上開始工作：連不上就顯示錯誤）。
    let dead = "http://127.0.0.1:1/沒有這台/".to_string();
    let dead = crate::backend::parse_web_seed_url(&dead).unwrap();
    backend.execute(Command::RemoveWebSeeds { id: done.id.clone(), urls: vec![base] }).unwrap();
    backend.execute(Command::AddWebSeeds { id: done.id.clone(), urls: vec![dead.clone()] }).unwrap();
    let seeds = backend.web_seeds(&done.id);
    assert_eq!(seeds.iter().map(|s| s.url.clone()).collect::<Vec<_>>(), vec![dead.clone()]);
    drop(backend);

    // 重新啟動：torrent 檔裡的 url-list 又會出現，要換回使用者改過的清單。
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_for("重新啟動後套用 HTTP 來源清單", 30, || {
        backend.poll(0);
        let urls: Vec<String> = backend.web_seeds(&done.id).into_iter().map(|s| s.url).collect();
        (urls == vec![dead.clone()]).then_some(())
    });

    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}
