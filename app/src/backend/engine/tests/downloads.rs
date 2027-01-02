// qbt-rs — librqbit 後端的整合測試（真的跑引擎）：下載：磁碟選項、內容配置、檔案優先度、完成後的動作、重複加入、搬移
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 寫入失敗（這裡用同名的檔案擋住資料夾）而停在錯誤狀態的 torrent：排除原因後按「開始」就會繼續。
#[test]
fn start_retries_after_an_error() {
    let root = TempDir::new("engine-retry");
    let content: Vec<u8> = (0..200 * 1024u32).map(|i| (i.wrapping_mul(2_246_822_519) >> 9) as u8).collect();
    let source = root.0.join("做種").join("合集");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("一.bin"), &content).unwrap();
    std::fs::write(source.join("二.bin"), &content).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let bytes = rt.block_on(async {
        let options = librqbit::CreateTorrentOptions { piece_length: Some(16 * 1024), ..Default::default() };
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap().to_vec()
    });
    let _guard = rt.enter();
    let start = |name: &str| {
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: root.0.join(name),
            data_dir: root.0.join(format!("{name}-資料")),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        let source = AddSource::Bytes { name: "合集".into(), data: bytes.clone() };
        backend
            .execute(Command::Add(AddRequest {
                source,
                save_path: String::new(),
                auto_managed: None,
                category: String::new(),
                tags: vec![],
                stopped: false,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: MergeTrackers::Auto,
            }))
            .unwrap();
        backend
    };
    let seeder = start("做種");
    let peer = SocketAddr::from(([127, 0, 0, 1], seeder.listen_port().unwrap()));
    let state_is = |backend: &LibrqbitBackend, state: fn(&TorrentSnapshot) -> bool| {
        backend.poll(0).changed.into_iter().find(&state).map(|t| t.id)
    };
    wait_for("做種端檢查完", 20, || state_is(&seeder, |t| t.progress >= 1.0 && !t.state.is_checking()));

    let blocked = root.0.join("下載").join("合集");
    std::fs::create_dir_all(root.0.join("下載")).unwrap();
    std::fs::write(&blocked, b"x").unwrap();
    let client = start("下載");
    let live = |t: &TorrentSnapshot| !t.state.is_checking() && !t.state.is_errored() && !t.stopped;
    let id = wait_for("下載端開始", 20, || state_is(&client, live));
    // 引擎開始執行後才能加 peer。
    let add_peer = |id: &TorrentId| {
        wait_for("加入做種端", 20, || {
            client.poll(0);
            client.execute(Command::AddPeers { id: id.clone(), peers: vec![peer] }).ok()
        })
    };
    add_peer(&id);
    wait_for("寫入失敗", 20, || state_is(&client, |t| t.state.is_errored()));

    std::fs::remove_file(&blocked).unwrap();
    client.execute(Command::Start(vec![id.clone()])).unwrap();
    add_peer(&id);
    wait_for("下載完成", 30, || state_is(&client, |t| t.progress >= 1.0 && !t.state.is_checking()));
    assert_eq!(std::fs::read(blocked.join("二.bin")).unwrap(), content);
    rt.block_on(client.shutdown());
    rt.block_on(seeder.shutdown());
}

/// 下載設定：未完成的放在另一個路徑、完成後搬到儲存路徑再執行外部程式；加入後刪除 .torrent 檔；
/// 排除的檔名。不連網路：檔案事先放在未完成的資料夾，檢查完就算下載完成。
#[cfg(unix)]
#[test]
fn download_settings_move_finished_and_run_programs() {
    let root = TempDir::new("engine-downloads");
    let session_dir = root.0.join("session");
    let incomplete = root.0.join("未完成");
    let final_dir = root.0.join("完成");
    let data_dir = root.0.join("資料");
    let source = root.0.join("來源").join("合集");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(incomplete.join("合集")).unwrap();
    // 兩個檔案都剛好是整數個 piece：被排除的說明.txt 不會和一.bin 共用 piece（共用的 piece
    // 少了說明.txt 的資料就驗證不過，qBittorrent 也一樣）。
    let content: Vec<u8> = (0..640 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(source.join("一.bin"), &content).unwrap();
    std::fs::write(source.join("說明.txt"), vec![b'r'; 64 * 1024]).unwrap();
    // 只有要下載的檔案在未完成的資料夾裡；說明.txt 被排除，不需要。
    std::fs::write(incomplete.join("合集").join("一.bin"), &content).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let torrent_bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合集.torrent");
    std::fs::write(&torrent_path, &torrent_bytes).unwrap();
    let script = root.0.join("記錄.sh");
    std::fs::write(&script, "printf '%s|%s|%s' \"$2\" \"$3\" \"$4\" > \"$1\"\n").unwrap();
    let finished_log = root.0.join("完成.txt");
    let added_log = root.0.join("加入.txt");
    // 下載完成的電子郵件通知寄到本機的假 SMTP 伺服器。
    let (smtp_port, smtp_log) = rt.block_on(crate::mail::tests::fake_smtp("", None));

    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: session_dir.clone(),
        data_dir,
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let defaults = backend.download_settings().unwrap();
    assert_eq!(defaults.save_path, session_dir.display().to_string(), "預設儲存路徑是啟動時的下載資料夾");
    assert_eq!(defaults.download_path, session_dir.join("temp").display().to_string());
    assert!(backend
        .execute(Command::SetDownloadSettings(DownloadSettings { save_path: "相對".into(), ..defaults.clone() }))
        .unwrap_err()
        .message()
        .contains("完整"));
    backend
        .execute(Command::SetDownloadSettings(DownloadSettings {
            save_path: final_dir.display().to_string(),
            use_download_path: true,
            download_path: incomplete.display().to_string(),
            delete_torrent_file: TorrentFileDelete::IfAdded,
            excluded_enabled: true,
            excluded_names: vec!["*.TXT".into()],
            run_on_added_enabled: true,
            run_on_added: format!("/bin/sh {} {} \"%N\" %C %Z", script.display(), added_log.display()),
            run_on_finished_enabled: true,
            run_on_finished: format!("/bin/sh {} {} \"%N\" %D %F", script.display(), finished_log.display()),
            mail: crate::mail::MailSettings {
                enabled: true,
                sender: "qbt@example.com".into(),
                recipients: "me@example.com".into(),
                server: format!("127.0.0.1:{smtp_port}"),
                encryption: crate::mail::SmtpEncryption::None,
                ..Default::default()
            },
            ..defaults
        }))
        .unwrap();
    assert_eq!(backend.default_save_path(), final_dir.display().to_string());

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
    let done = wait_for("完成後搬到儲存路徑", 30, || {
        backend.poll(0);
        let t = backend.shared.lock().snapshots.values().next().map(|(t, _)| t.clone())?;
        (t.save_path == final_dir.display().to_string()
            && t.download_path.is_empty()
            && !t.state.is_checking()
            && final_dir.join("合集").join("一.bin").exists())
        .then_some(t)
    });
    assert_eq!(done.wanted_size, content.len() as u64, "說明.txt 被排除了");
    assert!(!torrent_path.exists(), "加入後刪除 .torrent 檔");
    assert!(!incomplete.join("合集").join("一.bin").exists(), "已經從未完成的資料夾搬走");
    let log = wait_for("完成時的外部程式", 10, || {
        std::fs::read_to_string(&finished_log).ok().filter(|t| !t.is_empty())
    });
    assert_eq!(log, format!("合集|{}|{}", final_dir.display(), final_dir.join("合集").display()), "搬移之後的路徑");
    let mail = wait_for("下載完成的電子郵件通知", 10, || {
        smtp_log.lock().unwrap().iter().find(|l| l.starts_with("DATA:")).cloned()
    });
    let body = mail.split("\n\n").nth(1).unwrap().replace('\n', "");
    let body =
        String::from_utf8(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).unwrap()).unwrap();
    assert!(body.contains("Torrent 名稱：合集"), "{body}");
    assert!(body.contains(&format!("儲存路徑：{}", final_dir.display())), "搬移之後的路徑：{body}");
    assert!(smtp_log.lock().unwrap().contains(&"RCPT TO:<me@example.com>".to_string()));
    let log =
        wait_for("加入時的外部程式", 10, || std::fs::read_to_string(&added_log).ok().filter(|t| !t.is_empty()));
    assert_eq!(log, format!("合集|2|{}", content.len() + 64 * 1024));
    // 執行紀錄（qBittorrent 也記下這些）。
    let logged: Vec<String> = crate::log::messages(None).into_iter().map(|m| m.text).collect();
    for expected in [
        "已新增 torrent「合集」",
        "torrent 下載完成「合集」",
        "已把下載完成的 torrent「合集」搬到儲存路徑",
        "執行外部程式。torrent：「合集」",
    ] {
        assert!(logged.iter().any(|t| t.contains(expected)), "執行紀錄裡要有「{expected}」");
    }
    let txt = final_dir.join("合集").join("說明.txt");
    assert_eq!(std::fs::metadata(&txt).map(|m| m.len()).unwrap_or(0), 0, "被排除的檔案沒有資料");

    // 順便測「使用者」分頁的新增與永久封鎖（同一個做種中的 torrent）。
    let id = done.id;
    let closed: std::net::SocketAddr = format!("127.0.0.1:{}", free_port()).parse().unwrap();
    backend.execute(Command::AddPeers { id: id.clone(), peers: vec![closed] }).unwrap();
    backend.execute(Command::BanPeers(vec!["192.0.2.7".into(), "2001:db8::7".into()])).unwrap();
    backend.execute(Command::BanPeers(vec!["192.0.2.7".into()])).unwrap();
    assert_eq!(backend.ip_filter().unwrap().banned, vec!["192.0.2.7".to_string(), "2001:db8::7".to_string()], "不重複");
    assert!(crate::log::peers(None).iter().any(|p| p.ip == "2001:db8::7" && !p.blocked), "封鎖的 IP 寫進執行紀錄");
    backend.execute(Command::Stop(vec![id.clone()])).unwrap();
    wait_for("停止", 10, || {
        backend.poll(0);
        backend.shared.lock().snapshots.values().next().filter(|(t, _)| t.stopped).map(|_| ())
    });
    let error = wait_for("停止後不能新增使用者", 10, || {
        backend.execute(Command::AddPeers { id: id.clone(), peers: vec![closed] }).err()
    });
    assert!(error.message().contains("沒有在執行"));
}

/// 「選項 → 下載」的磁碟選項（qBittorrent `AddExtensionToIncompleteFiles`、`UseUnwantedFolder`）：
/// 啟動時從資料庫讀出交給引擎，未完成的檔案帶 .!qB；
/// 按「完成」關掉後馬上改回原本的檔名。不連網路。
/// 沒選的檔案根本不建立（libtorrent 的 part file，qBittorrent 也一樣），
/// .unwanted 只放已經有資料、後來才取消的檔案（那部分在 rqbit 的 e2e_disk_options 測）。
#[test]
fn disk_options_rename_files() {
    let root = TempDir::new("engine-disk");
    let save = root.0.join("下載");
    let data_dir = root.0.join("資料");
    let source = root.0.join("來源").join("合集");
    std::fs::create_dir_all(&source).unwrap();
    let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(source.join("一.bin"), &content).unwrap();
    std::fs::write(source.join("二.bin"), &content).unwrap();
    {
        let mut store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
        store.set_setting("append_extension", 1).unwrap();
        store.set_setting("unwanted_folder", 1).unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let torrent_bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合集.torrent");
    std::fs::write(&torrent_path, &torrent_bytes).unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: save.clone(),
        data_dir,
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let settings = backend.shared.lock().downloads.clone();
    assert!(settings.append_extension && settings.unwanted_folder && !settings.preallocate, "從資料庫讀回來");
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: true,
            only_files: Some(vec![0]),
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    // 檔案編號照 create_torrent 讀資料夾的順序，不一定是檔名順序：哪個是第 0 個都可以。
    let dir = save.join("合集");
    let (wanted, unwanted) = wait_for("未完成的檔案帶 .!qB", 30, || {
        [("一.bin", "二.bin"), ("二.bin", "一.bin")].into_iter().find(|(w, _)| dir.join(format!("{w}.!qB")).exists())
    });
    assert!(!dir.join(wanted).exists(), "沒有不帶副檔名的檔案");
    let not_created = |u: &str| {
        !dir.join(u).exists()
            && !dir.join(format!("{u}.!qB")).exists()
            && !dir.join(".unwanted").join(u).exists()
            && !dir.join(".unwanted").join(format!("{u}.!qB")).exists()
    };
    assert!(not_created(unwanted), "沒選的檔案不建立");

    backend
        .execute(Command::SetDownloadSettings(DownloadSettings {
            append_extension: false,
            unwanted_folder: false,
            ..settings
        }))
        .unwrap();
    wait_for("關掉後改回原本的檔名", 30, || dir.join(wanted).exists().then_some(()));
    assert!(!dir.join(format!("{wanted}.!qB")).exists() && !dir.join(".unwanted").exists(), "沒有 .unwanted 資料夾");
    assert!(not_created(unwanted), "沒選的檔案還是不建立");
}

/// 重複加入（qBittorrent `handleDuplicateTorrent`、`GUIAddTorrentManager`）與匯出 .torrent
/// （`exportTorrent`）。不連網路：磁力連結在找 metadata 之前就認出重複。
#[test]
fn duplicate_add_merges_trackers_and_export() {
    use crate::backend::MergeTrackers;
    let root = TempDir::new("engine-duplicate");
    let source = root.0.join("來源").join("一.bin");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, vec![7u8; 64 * 1024]).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let torrent = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions {
            name: None,
            trackers: vec!["http://a.invalid/announce".into()],
            piece_length: Some(16 * 1024),
        };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap()
    });
    let hash = torrent.info_hash().as_string();
    let torrent_path = root.0.join("一.torrent");
    std::fs::write(&torrent_path, torrent.as_bytes().unwrap()).unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("來源"),
        data_dir: root.0.join("資料"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let request = |source: AddSource, merge| AddRequest {
        source,
        save_path: String::new(),
        auto_managed: None,
        category: String::new(),
        tags: vec![],
        stopped: true,
        only_files: None,
        share_limits: Default::default(),
        content_layout: None,
        stop_condition: None,
        merge_trackers: merge,
    };
    backend
        .execute(Command::Add(request(AddSource::File(torrent_path.display().to_string()), MergeTrackers::Auto)))
        .unwrap();
    let id = wait_for("加入", 30, || {
        backend.poll(0);
        backend.shared.lock().snapshots.values().next().map(|(t, _)| t.id.clone())
    });
    let trackers = |backend: &LibrqbitBackend| -> Vec<String> {
        let (_, handle) = backend.handle(&id).unwrap();
        handle.trackers().urls().map(std::string::ToString::to_string).collect()
    };
    let magnet = AddSource::Url(format!("magnet:?xt=urn:btih:{hash}&tr=http%3A%2F%2Fb.invalid%2Fannounce"));
    let error =
        |backend: &LibrqbitBackend| wait_for("重複加入的說明", 10, || backend.poll(0).errors.into_iter().last());

    // 預設不合併：說明已經在清單裡，怎麼開啟合併。
    backend.execute(Command::Add(request(magnet.clone(), MergeTrackers::Auto))).unwrap();
    let e = error(&backend);
    assert!(e.what.contains("已經在清單裡") && e.how.contains("合併 tracker"), "{e:?}");
    assert_eq!(trackers(&backend), vec!["http://a.invalid/announce".to_string()]);

    // 手動加入、設定要詢問（預設）：不合併，等 GUI 問使用者。
    backend.execute(Command::Add(request(magnet, MergeTrackers::Ask))).unwrap();
    let asked = wait_for("詢問是否合併", 10, || backend.poll(0).duplicates.into_iter().next());
    assert_eq!(asked.name, "一.bin");
    assert!(!asked.private && !asked.merge_default);
    assert_eq!(trackers(&backend).len(), 1);

    // 回答「是」：合併，記進資料庫。
    backend.execute(Command::Add(AddRequest { merge_trackers: MergeTrackers::Yes, ..asked.request })).unwrap();
    wait_for("合併 tracker", 10, || (trackers(&backend).len() == 2).then_some(()));
    assert_eq!(
        backend.shared.lock().meta.get(&hash).and_then(|m| m.trackers.clone()).map(|t| t.len()),
        Some(2),
        "合併後的清單記進資料庫"
    );
    assert!(
        crate::log::messages(None)
            .iter()
            .any(|m| m.text.contains("偵測到重複加入的 torrent「一.bin」，結果：已合併新來源的 tracker")),
        "寫進執行紀錄"
    );

    // 匯出 .torrent：檔名是 torrent 名稱，同名就加 (1)；內容有目前的 tracker。
    let out = root.0.join("匯出");
    std::fs::create_dir_all(&out).unwrap();
    for _ in 0..2 {
        backend.execute(Command::ExportTorrents { ids: vec![id.clone()], folder: out.display().to_string() }).unwrap();
    }
    let bytes = std::fs::read(out.join("一.bin.torrent")).unwrap();
    assert!(out.join("一.bin (1).torrent").exists());
    let parsed = librqbit::torrent_from_bytes(&bytes).unwrap();
    assert_eq!(parsed.info_hash.as_string(), hash);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("http://a.invalid/announce") && text.contains("http://b.invalid/announce"));
    assert!(
        backend
            .execute(Command::ExportTorrents {
                ids: vec![id.clone()],
                folder: root.0.join("沒有").display().to_string()
            })
            .is_err(),
        "資料夾不存在"
    );
}

/// .torrent 檔大小上限（qBittorrent「進階 → .torrent 檔大小上限」）：本機檔案與讀進來的內容。
#[test]
fn torrent_file_size_limit() {
    let root = TempDir::new("engine-size-limit");
    let path = root.0.join("大.torrent");
    std::fs::write(&path, vec![b'd'; 2048]).unwrap();
    let file = AddSource::File(path.display().to_string());
    let error = add_torrent_source(&file, 1024).err().expect("超過上限");
    assert!(error.what.contains("太大") && error.how.contains("設定 → 進階"), "{error:?}");
    assert!(add_torrent_source(&file, 2048).is_ok(), "剛好等於上限可以");
    let bytes = AddSource::Bytes { name: "監視".into(), data: vec![0; 2049] };
    assert!(add_torrent_source(&bytes, 2048).is_err());
    assert!(
        add_torrent_source(&AddSource::Url("https://example.com/a.torrent".into()), 1).is_ok(),
        "網址由引擎下載時檢查"
    );
    assert!(is_torrent_too_large("error downloading: the torrent file from x is over the size limit of 5 bytes"));
    let d = DownloadSettings { torrent_file_size_limit_mib: 0, ..DownloadSettings::with_save_path("/") };
    assert_eq!(d.torrent_file_size_limit(), 1024 * 1024, "至少 1 MiB");
}

/// 內容配置與停止條件（qBittorrent 的同名選項）：不建立子資料夾的多檔案 torrent 直接放在儲存路徑；
/// 「檔案檢查完成時」檢查完就停止；「收到 metadata 時」對 .torrent 檔等於加入後不要開始。不連網路。
#[test]
fn content_layout_and_stop_conditions() {
    use crate::backend::{ContentLayout, StopCondition};
    let root = TempDir::new("engine-layout");
    let save = root.0.join("下載");
    let source = root.0.join("來源").join("合集");
    std::fs::create_dir_all(&source).unwrap();
    let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(source.join("一.bin"), &content).unwrap();
    std::fs::write(source.join("二.bin"), &content).unwrap();
    // 不建立子資料夾：檔案直接放在儲存路徑，事先放好讓檢查直接通過。
    std::fs::create_dir_all(&save).unwrap();
    std::fs::write(save.join("一.bin"), &content).unwrap();
    std::fs::write(save.join("二.bin"), &content).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let torrent_bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合集.torrent");
    std::fs::write(&torrent_path, &torrent_bytes).unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: save.clone(),
        data_dir: root.0.join("資料"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let add = |layout, stop| {
        backend.execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: Some(layout),
            stop_condition: Some(stop),
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
    };
    let current = || backend.shared.lock().snapshots.values().next().map(|(t, _)| t.clone());

    add(ContentLayout::NoSubfolder, StopCondition::FilesChecked).unwrap();
    let t = wait_for("檢查完就停止", 30, || {
        backend.poll(0);
        current().filter(|t| t.stopped && t.progress >= 1.0)
    });
    assert_eq!(t.save_path, save.display().to_string());
    assert!(!save.join("合集").exists(), "不建立子資料夾");
    assert!(crate::log::messages(None).iter().any(|m| m.text.contains("依停止條件停止")), "寫進執行紀錄");
    backend.execute(Command::Remove { ids: vec![t.id], delete_files: false }).unwrap();
    wait_for("移除", 10, || {
        backend.poll(0);
        current().is_none().then_some(())
    });

    // 「收到 metadata 時」：.torrent 檔已經有 metadata，加入後就是停止的。
    add(ContentLayout::NoSubfolder, StopCondition::MetadataReceived).unwrap();
    let t = wait_for("加入就停止", 30, || {
        backend.poll(0);
        current()
    });
    assert!(t.stopped);
    // Torrent 選項：停用 DHT、PeX（交給引擎、記進資料庫、顯示在快照）。
    backend
        .execute(Command::SetPeerDiscovery {
            ids: vec![t.id],
            dht_disabled: Some(true),
            pex_disabled: Some(true),
            lsd_disabled: None,
        })
        .unwrap();
    let t = wait_for("快照顯示停用", 10, || {
        backend.poll(0);
        current().filter(|t| t.dht_disabled && t.pex_disabled && !t.lsd_disabled)
    });
    // 位置：已經下載完的，「另一個路徑」不用，直接搬到儲存路徑。
    wait_for("檢查完成", 30, || {
        backend.poll(0);
        current().filter(|t| !t.state.is_checking() && t.progress >= 1.0)
    });
    let other = root.0.join("其他");
    backend
        .execute(Command::SetLocation {
            ids: vec![t.id.clone()],
            save_path: other.display().to_string(),
            download_path: Some(root.0.join("暫存").display().to_string()),
        })
        .unwrap();
    wait_for("搬到新的儲存路徑", 30, || {
        backend.poll(0);
        current().filter(|t| t.save_path == other.display().to_string() && t.download_path.is_empty())
    });
    assert!(other.join("一.bin").exists());
    assert!(backend
        .execute(Command::SetLocation { ids: vec![t.id], save_path: "相對".into(), download_path: None })
        .is_err());
}

/// 回歸測試：移除（連同檔案）之後馬上重新加入同一個 torrent，舊的收尾不能刪掉新加入的設定與續傳檔。
#[test]
fn adding_again_right_after_removing() {
    let root = TempDir::new("engine-readd");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&download_dir).unwrap();
    let data_dir = root.0.join("data");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: data_dir.clone(),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let data = super::lifecycle::made_up_torrent("再一次", 20, 5);
    let add = |category: &str| {
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::Bytes { name: "再一次".into(), data: data.clone() },
                save_path: String::new(),
                auto_managed: None,
                category: category.into(),
                tags: vec![],
                stopped: true,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: MergeTrackers::Auto,
            }))
            .unwrap();
    };
    let current = || {
        let errors = backend.poll(0).errors;
        assert!(errors.is_empty(), "{errors:?}");
        backend.shared.lock().snapshots.values().next().map(|(t, _)| t.clone())
    };
    add("第 0 次");
    for i in 1..=10 {
        let old = wait_for("加入", 30, || current().filter(|t| t.category == format!("第 {} 次", i - 1)));
        backend.execute(Command::Remove { ids: vec![old.id], delete_files: true }).unwrap();
        add(&format!("第 {i} 次"));
    }
    wait_for("最後一次加入", 30, || current().filter(|t| t.category == "第 10 次"));
    // 等收尾的工作都做完，設定與續傳檔都還在。
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(current().unwrap().category, "第 10 次");
    let saved = std::fs::read_dir(data_dir.join("session")).unwrap().filter_map(Result::ok);
    assert_eq!(saved.filter(|f| f.path().extension().is_some_and(|e| e == "torrent")).count(), 1);
}

/// 回歸測試：同時新增兩個不同的 torrent，兩個都要加進去。
/// librqbit 9.1 原本在開啟續傳保存時會給兩個新增配到同一個編號，第二個被誤判成「已經在清單裡」；
/// 已在 rqbit fork 修正（crates/librqbit/src/session.rs 的 add_torrent）。
#[test]
fn concurrent_adds_get_distinct_ids() {
    let root = TempDir::new("engine-concurrent");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&download_dir).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

    let mut torrents = Vec::new();
    for (index, name) in ["一.bin", "二.bin"].iter().enumerate() {
        let file = download_dir.join(name);
        let content: Vec<u8> = (0..512 * 1024u32).map(|i| (i.wrapping_mul(97 + index as u32) >> 3) as u8).collect();
        std::fs::write(&file, &content).unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let path = root.0.join(format!("{index}.torrent"));
        std::fs::write(&path, &bytes).unwrap();
        torrents.push(path);
    }

    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    // 引擎還沒啟動完成就送出：兩個都會先排隊，啟動後同時加入（最容易撞號的情況）。
    for path in &torrents {
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(path.display().to_string()),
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
    }
    let names = wait_for("兩個都加入並完成檢查", 30, || {
        let delta = backend.poll(0);
        assert!(delta.errors.is_empty(), "不應該有錯誤：{:?}", delta.errors);
        let mut names: Vec<String> =
            delta.changed.iter().filter(|t| t.progress >= 1.0).map(|t| t.name.clone()).collect();
        names.sort();
        (names.len() == 2).then_some(names)
    });
    assert_eq!(names, vec!["一.bin", "二.bin"]);

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

#[test]
fn file_priorities_reach_the_engine_and_survive_restart() {
    let root = TempDir::new("engine-priority");
    let source = root.0.join("source").join("合集");
    let download_dir = root.0.join("dl");
    let data_dir = root.0.join("data");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    for (index, name) in ["一.bin", "二.bin", "三.bin"].iter().enumerate() {
        let content: Vec<u8> = (0..96 * 1024u32).map(|i| (i.wrapping_mul(13 + index as u32) >> 3) as u8).collect();
        std::fs::write(source.join(name), content).unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(32 * 1024) };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合集.torrent");
    std::fs::write(&torrent_path, &bytes).unwrap();

    let config = |port| EngineConfig {
        download_dir: download_dir.clone(),
        data_dir: data_dir.clone(),
        listen_port: Some(port),
        upnp: false,
        dht: false,
        lsd: false,
    };

    let guard = rt.enter();
    let backend = LibrqbitBackend::start(config(free_port()));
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
    let id = wait_for("加入", 20, || backend.poll(0).changed.into_iter().next().map(|t| t.id));
    let files = wait_for("檔案清單", 20, || Some(backend.files(&id)).filter(|f| f.len() == 3));
    // 檢查途中不能改要下載的檔案。
    wait_for("檢查完成", 20, || snapshot(&backend, &id).filter(|t| !t.state.is_checking()));

    // 新增前預覽：本機 .torrent 檔不用等網路。已經在清單裡的要說明，不能重複加入。
    drop(guard);
    let preview = rt.block_on(backend.preview(AddSource::File(torrent_path.display().to_string())));
    let guard = rt.enter();
    let error = preview.unwrap_err();
    assert!(error.what.contains("已經在清單裡"), "{error:?}");
    let index = |name: &str| files.iter().find(|f| f.path.ends_with(name)).unwrap().index;
    let (one, two, three) = (index("一.bin"), index("二.bin"), index("三.bin"));

    backend
        .execute(Command::SetFilePriority { id: id.clone(), files: vec![two], priority: DownloadPriority::Maximum })
        .unwrap();
    backend
        .execute(Command::SetFilePriority { id: id.clone(), files: vec![three], priority: DownloadPriority::Ignored })
        .unwrap();

    let mut expected = vec![1u8; 3];
    expected[two] = 7;
    expected[three] = 0;
    let check = |backend: &LibrqbitBackend, what: &str| {
        wait_for(what, 20, || {
            // GUI 每秒輪詢一次；資料庫裡的優先度是在輪詢時補設定給引擎的。
            let _ = backend.poll(0);
            let (_, handle) = backend.handle(&id).ok()?;
            let only: HashSet<usize> = handle.only_files()?.into_iter().collect();
            let shown: Vec<DownloadPriority> = {
                let mut f = backend.files(&id);
                f.sort_by_key(|f| f.index);
                f.into_iter().map(|f| f.priority).collect()
            };
            let mut want = vec![DownloadPriority::Normal; 3];
            want[two] = DownloadPriority::Maximum;
            want[three] = DownloadPriority::Ignored;
            (handle.file_priorities() == Some(expected.clone()) && only == HashSet::from([one, two]) && shown == want)
                .then_some(())
        })
    };
    check(&backend, "優先度設進引擎");

    // 依順序下載、先下載首尾 piece：馬上設進引擎，列表的快照也看得到。
    backend.execute(Command::SetSequential { ids: vec![id.clone()], enabled: true }).unwrap();
    backend.execute(Command::SetFirstLastPiece { ids: vec![id.clone()], enabled: true }).unwrap();
    let piece_order = |backend: &LibrqbitBackend, what: &str| {
        wait_for(what, 20, || {
            let t = snapshot(backend, &id)?;
            let (_, handle) = backend.handle(&id).ok()?;
            (t.sequential && t.first_last_piece && handle.sequential_download() && handle.first_last_piece_priority())
                .then_some(())
        })
    };
    piece_order(&backend, "依順序下載設進引擎");

    // 連線協定：預設 TCP 和 μTP；改成只用 TCP，下次啟動才生效（下面重新啟動時檢查）。
    assert_eq!(backend.peer_protocol(), Some(PeerProtocol::TcpAndUtp));
    backend.execute(Command::SetPeerProtocol(PeerProtocol::TcpOnly)).unwrap();
    assert_eq!(backend.encryption(), Some(EncryptionMode::Allow), "預設同 qBittorrent：允許加密");
    backend.execute(Command::SetEncryption(EncryptionMode::Require)).unwrap();

    // 「至少要下載一個檔案」。
    assert!(backend
        .execute(Command::SetFilePriority {
            id: id.clone(),
            files: vec![one, two],
            priority: DownloadPriority::Ignored
        })
        .is_err());

    // Tracker 分頁的編輯：新增、編輯、移除，馬上交給引擎（重新啟動後檢查還在）。
    let a = "udp://a.example.invalid:6969/announce".to_string();
    let b = "http://b.example.invalid/announce".to_string();
    let c = "https://c.example.invalid/announce".to_string();
    let list = crate::backend::trackers::parse;
    let add = |trackers| backend.execute(Command::AddTrackers { id: id.clone(), trackers });
    add(list(&a)).unwrap();
    // 接在現有的層級之後；下面改了網址，層級不變。
    add(list(&format!("{b}\n\nhttp://d.example.invalid/x"))).unwrap();
    assert!(
        backend
            .execute(Command::EditTracker { id: id.clone(), old: b.clone(), new: a.clone() })
            .unwrap_err()
            .message()
            .contains("已經在清單裡"),
        "改成已經有的網址"
    );
    backend.execute(Command::EditTracker { id: id.clone(), old: b, new: c.clone() }).unwrap();
    let engine_trackers = |backend: &LibrqbitBackend| {
        backend.handle(&id).map(|(_, h)| crate::backend::trackers::to_text(&h.trackers())).unwrap_or_default()
    };
    assert_eq!(engine_trackers(&backend), format!("{a}\n\n{c}\n\nhttp://d.example.invalid/x\n"));
    backend.execute(Command::MoveTrackers { id: id.clone(), urls: vec![c.clone()], up: false }).unwrap();
    backend.execute(Command::RemoveTrackers { id: id.clone(), urls: vec![a] }).unwrap();
    // c 移到 d 那一層；移除 a 之後最上面的一層是空的。
    let edited = format!("\n\n{c}\nhttp://d.example.invalid/x\n");
    assert_eq!(engine_trackers(&backend), edited);
    wait_for("Tracker 分頁顯示新的清單", 10, || {
        snapshot(&backend, &id).filter(|t| {
            t.trackers.iter().map(|e| (e.url.as_str(), e.tier)).eq([(c.as_str(), 2), ("http://d.example.invalid/x", 2)])
        })
    });
    backend.execute(Command::ReannounceTrackers { id: id.clone(), urls: vec![c.clone()] }).unwrap();

    // 關掉引擎（同結束程式：backend.shutdown）、重新啟動：librqbit 從續傳狀態恢復 torrent，
    // 優先度由資料庫補回去。
    let was_stopped = snapshot(&backend, &id).unwrap().stopped;
    drop(guard);
    rt.block_on(backend.shutdown());
    let _ = backend.poll(0);
    let _ = backend.poll(0);
    assert!(
        backend
            .shared
            .engine
            .get()
            .unwrap()
            .session
            .with_torrents(|it| it.map(|(_, h)| h.is_paused()).collect::<Vec<_>>())
            .into_iter()
            .all(|p| p),
        "結束中不再排程：佇列不會把 stop() 暫停的 torrent 又開始"
    );
    drop(backend);
    let guard = rt.enter();
    let backend = LibrqbitBackend::start(config(free_port()));
    wait_ready(&backend);
    check(&backend, "重新啟動後優先度還在");
    wait_for(
        "重新啟動後「停止」的狀態跟結束前一樣（stop() 的暫停不算使用者停止）",
        20,
        || snapshot(&backend, &id).filter(|t| t.stopped == was_stopped),
    );
    wait_for("重新啟動後 tracker 清單是改過的", 20, || (engine_trackers(&backend) == edited).then_some(()));
    piece_order(&backend, "重新啟動後依順序下載還在");
    assert_eq!(backend.peer_protocol(), Some(PeerProtocol::TcpOnly), "連線協定的設定也要保存");
    assert_eq!(backend.encryption(), Some(EncryptionMode::Require), "加密模式的設定也要保存");

    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 搬移儲存位置（fork 的 move_storage），以及新增時的「儲存到」：
/// GUI 的新增對話框一定會填下載資料夾，多檔案的 torrent 仍要放在自己的子資料夾裡，不能散開。
#[test]
fn add_with_save_path_and_move_storage() {
    let root = TempDir::new("engine-move");
    let download_dir = root.0.join("下載");
    let other_dir = root.0.join("另一個硬碟");
    let content = download_dir.join("合集");
    std::fs::create_dir_all(content.join("子資料夾")).unwrap();
    std::fs::write(content.join("一.bin"), vec![7u8; 70 * 1024]).unwrap();
    std::fs::write(content.join("子資料夾").join("二.bin"), vec![9u8; 50 * 1024]).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
        librqbit::create_torrent(&content, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合集.torrent");
    std::fs::write(&torrent_path, &bytes).unwrap();

    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: download_dir.clone(),
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);

    // 和新增對話框一樣，「儲存到」填的是下載資料夾。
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
    let seeding = wait_for("找到現有的檔案並做種", 30, || {
        backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
    });
    let id = seeding.id.clone();
    assert_eq!(seeding.save_path, download_dir.display().to_string(), "儲存路徑不含內容資料夾");
    assert!(!download_dir.join("一.bin").exists(), "多檔案的 torrent 不能散在下載資料夾裡");

    // 相對路徑直接拒絕。
    let error = backend.execute(Command::Move { ids: vec![id.clone()], save_path: "相對/路徑".into() }).unwrap_err();
    assert!(error.message().contains('請'));

    backend.execute(Command::Move { ids: vec![id.clone()], save_path: other_dir.display().to_string() }).unwrap();
    let moved = wait_for("搬移完成並繼續做種", 30, || {
        snapshot(&backend, &id)
            .filter(|t| t.save_path == other_dir.display().to_string() && t.state == TorrentState::StalledUploading)
    });
    assert!(moved.error_message.is_empty());
    assert!(other_dir.join("合集").join("一.bin").exists());
    assert!(other_dir.join("合集").join("子資料夾").join("二.bin").exists());
    assert!(!content.exists(), "原本的內容資料夾搬空後要刪掉");
    assert!(download_dir.exists(), "下載資料夾本身要留著");

    // 目的地已經有同名檔案：不搬，並說明原因。
    let third = root.0.join("第三個");
    std::fs::create_dir_all(third.join("合集")).unwrap();
    std::fs::write(third.join("合集").join("一.bin"), b"user").unwrap();
    backend.execute(Command::Move { ids: vec![id.clone()], save_path: third.display().to_string() }).unwrap();
    let error = wait_for("搬移失敗的訊息", 30, || backend.poll(0).errors.into_iter().next());
    assert!(error.what.contains("同名"), "{error:?}");
    wait_for("失敗後原地繼續做種", 30, || {
        snapshot(&backend, &id)
            .filter(|t| t.save_path == other_dir.display().to_string() && t.state == TorrentState::StalledUploading)
    });
    assert_eq!(std::fs::read(third.join("合集").join("一.bin")).unwrap(), b"user", "不能覆蓋使用者的檔案");

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 新增前選檔案：預覽 .torrent 的檔案清單（不會加入），再只勾兩個檔案新增。
#[test]
fn preview_and_add_only_selected_files() {
    let root = TempDir::new("engine-preview");
    let source = root.0.join("source").join("合輯");
    std::fs::create_dir_all(&source).unwrap();
    for (i, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
        std::fs::write(source.join(name), vec![i as u8 + 1; 40 * 1024]).unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(16 * 1024) };
        librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("合輯.torrent");
    std::fs::write(&torrent_path, &bytes).unwrap();

    let guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("dl"),
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    drop(guard);
    let preview = rt.block_on(backend.preview(AddSource::File(torrent_path.display().to_string()))).unwrap();
    let guard = rt.enter();
    assert_eq!(preview.name, "合輯");
    assert_eq!(preview.files.len(), 3);
    assert_eq!(preview.total_size(), 3 * 40 * 1024);
    assert!(backend.poll(0).changed.is_empty(), "預覽不能把 torrent 加進清單");

    let index = |name: &str| preview.files.iter().find(|f| f.path.ends_with(name)).unwrap().index;
    let keep = vec![index("甲.bin"), index("丙.bin")];
    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: Some(keep.clone()),
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();
    let id = wait_for("加入", 20, || backend.poll(0).changed.into_iter().next().map(|t| t.id));
    let (_, handle) = wait_for("引擎有這個 torrent", 20, || backend.handle(&id).ok());
    let only: HashSet<usize> = wait_for("only_files", 20, || handle.only_files()).into_iter().collect();
    assert_eq!(only, keep.iter().copied().collect());
    let files = wait_for("檔案清單", 20, || Some(backend.files(&id)).filter(|f| f.len() == 3));
    let skipped = files.iter().find(|f| f.path.ends_with("乙.bin")).unwrap();
    assert_eq!(skipped.priority, DownloadPriority::Ignored);

    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 「製作 torrent」做好之後立刻做種：來源的資料夾裡只有一個檔案時，也要找得到（三種格式）。
#[test]
fn a_torrent_made_from_a_folder_with_one_file_is_seeded() {
    use librqbit::torrent_creator::{create_torrent_file, TorrentCreatorOptions, TorrentFormat};
    let root = TempDir::new("engine-one-file");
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
    let formats = [TorrentFormat::V1, TorrentFormat::V2, TorrentFormat::Hybrid];
    // 檔案直接在資料夾裡，或再深一層。
    for (i, (format, inside)) in formats.iter().flat_map(|f| [(*f, "a.bin"), (*f, "b/a.bin")]).enumerate() {
        let folder = root.0.join("來源").join(format!("作品{i}"));
        let file = folder.join(inside);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, vec![i as u8 + 1; 100_000]).unwrap();
        let options = TorrentCreatorOptions { format, ..Default::default() };
        let made = create_torrent_file(&folder, &options, &Default::default(), &Default::default()).unwrap();
        let add = AddRequest {
            source: AddSource::Bytes { name: "x.torrent".into(), data: made.bytes.to_vec() },
            save_path: crate::app::creator::seed_folder(&folder, &made.bytes).display().to_string(),
            auto_managed: None,
            category: String::new(),
            tags: vec![],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        };
        backend.execute(Command::Add(add)).unwrap();
    }
    wait_for("六個都在做種", 30, || {
        assert_eq!(backend.poll(0).errors, vec![]);
        let shared = backend.shared.lock();
        let done = shared.snapshots.values().filter(|(t, _)| t.progress >= 1.0 && !t.stopped).count();
        (done == 6).then_some(())
    });
    assert!(!root.0.join("來源").join("a.bin").exists(), "沒有在上一層多出檔案");
}
