// qbt-rs — librqbit 後端的整合測試（真的跑引擎）：做種、佇列、分享限制、統計、v2 與大量 torrent
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 不用檔案就能加入的 torrent：`files` 個 1 KiB 的檔案，內容不存在（檢查後是 0%）。
pub(super) fn made_up_torrent(name: &str, files: usize, trackers: usize) -> Vec<u8> {
    let length = files * 1024;
    let mut out = b"d13:announce-listl".to_vec();
    for t in 0..trackers {
        let url = format!("http://127.0.0.1:9/{t}/announce");
        out.extend_from_slice(format!("l{}:{url}e", url.len()).as_bytes());
    }
    out.extend_from_slice(b"e4:infod5:filesl");
    for f in 0..files {
        let file = format!("f{f:06}");
        out.extend_from_slice(format!("d6:lengthi1024e4:pathl{}:{file}ee", file.len()).as_bytes());
    }
    out.extend_from_slice(format!("e4:name{}:{name}12:piece lengthi16384e6:pieces", name.len()).as_bytes());
    let hashes = vec![b'x'; length.div_ceil(16384) * 20];
    out.extend_from_slice(format!("{}:", hashes.len()).as_bytes());
    out.extend_from_slice(&hashes);
    out.extend_from_slice(b"ee");
    out
}

fn proc_field(file: &str, pick: impl Fn(&str) -> Option<f64>) -> f64 {
    std::fs::read_to_string(file).ok().and_then(|t| pick(&t)).unwrap_or(0.0)
}

/// 這個程序用的實體記憶體（只有 Linux 量得到）。
fn resident_mib() -> u64 {
    proc_field("/proc/self/statm", |t| t.split(' ').nth(1)?.parse::<f64>().ok().map(|p| p * 4096.0 / 1048576.0)) as u64
}

/// 這個程序用掉的 CPU 時間（秒；只有 Linux 量得到）。
fn cpu_seconds() -> f64 {
    proc_field("/proc/self/stat", |t| {
        let fields: Vec<&str> = t.rsplit_once(')')?.1.split_whitespace().collect();
        Some((fields.get(11)?.parse::<f64>().ok()? + fields.get(12)?.parse::<f64>().ok()?) / 100.0)
    })
}

/// 量測大量 torrent 時的成本（不是檢查對錯，平常不跑）：
/// `cargo test --release many_torrents -- --ignored --nocapture`
#[test]
#[ignore = "只是量測"]
fn many_torrents_cost() {
    const TORRENTS: usize = 1000;
    let root = TempDir::new("engine-many");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let config = || EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir: root.0.join("資料"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    };
    let backend = LibrqbitBackend::start(config());
    wait_ready(&backend);
    let started = Instant::now();
    for i in 0..TORRENTS {
        let bytes = made_up_torrent(&format!("t{i}"), if i == 0 { 50_000 } else { 20 }, 5);
        let source = AddSource::Bytes { name: format!("t{i}"), data: bytes };
        backend
            .execute(Command::Add(AddRequest {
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
                merge_trackers: MergeTrackers::Auto,
            }))
            .unwrap();
    }
    wait_for("全部加入並檢查完", 300, || {
        let d = backend.poll(0);
        assert!(d.errors.is_empty(), "{:?}", d.errors);
        (d.changed.len() == TORRENTS && d.changed.iter().all(|t| !t.state.is_checking())).then_some(())
    });
    println!("加入 {TORRENTS} 個：{:?}", started.elapsed());
    let mut revision = backend.poll(0).revision;
    let started = Instant::now();
    const POLLS: u32 = 50;
    for _ in 0..POLLS {
        revision = backend.poll(revision).revision;
    }
    println!("輪詢一次：{:?}", started.elapsed() / POLLS);
    println!("記憶體（全部停止）：{} MiB", resident_mib());
    let all = QueueSettings { enabled: false, ..QueueSettings::default() };
    backend.execute(Command::SetQueueSettings(all)).unwrap();
    let ids: Vec<TorrentId> = backend.poll(0).changed.into_iter().map(|t| t.id).collect();
    backend.execute(Command::Start(ids)).unwrap();
    wait_for("全部開始", 60, || {
        backend.poll(0).changed.iter().all(|t| !t.stopped && !t.state.is_checking()).then_some(())
    });
    std::thread::sleep(Duration::from_secs(3));
    let (cpu, wall) = (cpu_seconds(), Instant::now());
    std::thread::sleep(Duration::from_secs(5));
    let used = (cpu_seconds() - cpu) / wall.elapsed().as_secs_f64() * 100.0;
    println!("全部執行中（沒有 peer）：記憶體 {} MiB，CPU {used:.1}%", resident_mib());
    rt.block_on(backend.shutdown());
    drop(backend);
    let started = Instant::now();
    let backend = LibrqbitBackend::start(config());
    wait_ready(&backend);
    println!("重新啟動：{:?}", started.elapsed());
    rt.block_on(backend.shutdown());
}

/// 統計：歷來的量從資料庫讀回來（上次存的）再加上這次的。
#[test]
fn statistics_continue_all_time_totals() {
    let root = TempDir::new("engine-stats");
    let data_dir = root.0.join("資料");
    let db = data_dir.join("qbt-rs.sqlite");
    {
        let mut store = MetadataStore::open(&db).unwrap();
        store.set_setting("alltime_ul", 5_000_000u64).unwrap();
        store.set_setting("alltime_dl", 9_000_000u64).unwrap();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir,
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let s = backend.statistics().unwrap();
    assert_eq!((s.all_time_upload, s.all_time_download), (5_000_000, 9_000_000), "這次還沒有傳輸");
    assert_eq!((s.session_waste, s.connected_peers, s.queued_tracker_announces), (0, 0, 0));

    // 沒有傳輸就不寫資料庫：外面改掉的值不會被蓋回去。
    let saved = || MetadataStore::open(&db).unwrap().setting::<u64>("alltime_ul");
    MetadataStore::open(&db).unwrap().set_setting("alltime_ul", 1u64).unwrap();
    backend.save_before_exit();
    assert_eq!(saved(), Some(1), "沒有變也寫了");
    backend.shared.lock().previously_uploaded += 7;
    backend.save_before_exit();
    assert_eq!(saved(), Some(5_000_007));
}

/// 不連網路：用本機檔案做一個 torrent，加進引擎，確認它會檢查現有的檔案並開始做種，
/// 再走過重新命名、停止／開始、分類與標籤、移除，以及資料庫的保存。
#[test]
fn seeds_a_local_torrent_without_network() {
    let root = TempDir::new("engine");
    let download_dir = root.0.join("下載");
    let data_dir = root.0.join("資料");
    std::fs::create_dir_all(&download_dir).unwrap();

    // 3 MiB 的假資料（每個位元組都不一樣，分塊雜湊才不會全部相同）。
    let content: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    let file = download_dir.join("範例.bin");
    std::fs::write(&file, &content).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let torrent_bytes = rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(256 * 1024) };
        librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
    });
    let torrent_path = root.0.join("範例.torrent");
    std::fs::write(&torrent_path, &torrent_bytes).unwrap();

    let _guard = rt.enter();
    let config = EngineConfig {
        download_dir: download_dir.clone(),
        data_dir: data_dir.clone(),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    };
    let backend = LibrqbitBackend::start(config);
    wait_ready(&backend);
    assert!(backend.listen_port().is_some(), "一定要有監聽埠，否則不能做種");

    // 錯誤的輸入要馬上回報，而且說明怎麼處理。
    let bad = backend.execute(Command::Add(AddRequest {
        source: AddSource::Url("不是連結".into()),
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
    }));
    assert!(bad.unwrap_err().message().contains('請'));

    backend
        .execute(Command::Add(AddRequest {
            source: AddSource::File(torrent_path.display().to_string()),
            save_path: download_dir.display().to_string(),
            auto_managed: None,
            category: "測試/引擎".into(),
            tags: vec!["整合測試".into()],
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Auto,
        }))
        .unwrap();

    // 檔案已經在下載資料夾裡：檢查完應該直接變成做種（沒有其他 peer，所以是「停滯（上傳）」）。
    let seeding = wait_for("檢查完成並開始做種", 30, || {
        let delta = backend.poll(0);
        assert!(delta.errors.is_empty(), "不應該有錯誤：{:?}", delta.errors);
        delta.changed.into_iter().find(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
    });
    let id = seeding.id.clone();
    assert_eq!(seeding.name, "範例.bin");
    assert_eq!(seeding.total_size, content.len() as u64);
    assert_eq!(seeding.category, "測試/引擎");
    assert!(seeding.tags.contains("整合測試"));
    assert!(seeding.added_on.is_some() && seeding.completed_on.is_some());
    assert!(backend.categories().contains(&"測試".to_string()), "父分類也要建立");

    let files = backend.files(&id);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "範例.bin");
    assert_eq!(files[0].progress, 1.0);
    let details = backend.details(&id).unwrap();
    assert_eq!(details.piece_count, 12, "3 MiB ÷ 256 KiB");
    assert_eq!(details.pieces_have, 12);
    assert!(details.pieces.iter().all(|p| *p));

    // 單一檔案也可以設優先度（fork 補上的功能）。
    backend
        .execute(Command::SetFilePriority { id: id.clone(), files: vec![0], priority: DownloadPriority::High })
        .unwrap();
    wait_for("優先度生效", 10, || (backend.files(&id)[0].priority == DownloadPriority::High).then_some(()));

    // 強制重新檢查（fork 補上的功能）：在引擎不知情的情況下弄壞第一個分塊，重新檢查要發現。
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).open(&file).unwrap();
        f.write_all(&[0u8; 1024]).unwrap();
        f.sync_all().unwrap();
    }
    backend.execute(Command::Recheck(vec![id.clone()])).unwrap();
    let damaged = wait_for("重新檢查後發現少了一個分塊", 30, || {
        snapshot(&backend, &id)
            .filter(|t| t.completed_size == (content.len() - 256 * 1024) as u64 && !t.state.is_checking())
    });
    assert_eq!(damaged.state, TorrentState::StalledDownloading, "少了一塊又沒有其他 peer：停滯（下載）");
    // 修好檔案再檢查一次，回到做種。
    std::fs::write(&file, &content).unwrap();
    backend.execute(Command::Recheck(vec![id.clone()])).unwrap();
    wait_for("修好後重新檢查回到做種", 30, || {
        snapshot(&backend, &id).filter(|t| t.progress >= 1.0 && t.state == TorrentState::StalledUploading)
    });

    // 重新命名只改顯示名稱。
    backend.execute(Command::Rename { id: id.clone(), name: "改過的名字".into() }).unwrap();
    assert_eq!(snapshot(&backend, &id).unwrap().name, "改過的名字");

    // 停止／開始。
    backend.execute(Command::Stop(vec![id.clone()])).unwrap();
    wait_for("停止", 10, || snapshot(&backend, &id).filter(|t| t.state == TorrentState::StoppedUploading));
    backend.execute(Command::Start(vec![id.clone()])).unwrap();
    wait_for("重新開始做種", 20, || {
        snapshot(&backend, &id).filter(|t| t.state == TorrentState::StalledUploading)
    });

    // 全域限速與替代速率。
    backend.execute(Command::SetGlobalDownloadLimit(512 * 1024)).unwrap();
    backend.execute(Command::SetAltSpeed(true)).unwrap();
    let session = backend.poll(0).session;
    assert!(session.alt_speed_enabled);
    assert_eq!(session.download_limit, DEFAULT_ALT_LIMIT, "開著替代速率時顯示替代那一組");

    // 沒有動靜的 torrent 不會每次都重讀，詳細面板正在看的（不管哪個分頁）會。
    wait_for("安靜下來", 20, || {
        backend.poll(0);
        backend.is_quiet().then_some(())
    });
    let active = |t: Option<TorrentSnapshot>| t.unwrap().active_time_secs;
    let before = active(snapshot(&backend, &id));
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(active(snapshot(&backend, &id)), before);
    backend.watch(&id);
    assert!(!backend.is_quiet());
    assert!(active(snapshot(&backend, &id)) > before);

    // 資料庫裡要有分類、標籤、重新命名與設定。
    {
        let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
        let meta = &store.load_all().unwrap()[id.as_str()];
        assert_eq!(meta.name_override.as_deref(), Some("改過的名字"));
        assert_eq!(meta.category, "測試/引擎");
        assert_eq!(store.setting::<u64>("download_limit"), Some(512 * 1024));
        assert_eq!(store.setting::<u8>("alt_speed_enabled"), Some(1));
    }

    // 移除（不刪檔案）：清單與資料庫都要清掉，檔案留著。
    let before = backend.poll(0).revision;
    backend.execute(Command::Remove { ids: vec![id.clone()], delete_files: false }).unwrap();
    wait_for("移除", 10, || backend.poll(before).removed.contains(&id).then_some(()));
    assert!(file.exists(), "沒有勾選刪除檔案時，檔案要留著");
    wait_for("資料庫移除", 5, || {
        let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
        (!store.load_all().unwrap().contains_key(id.as_str())).then_some(())
    });

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// torrent 交給引擎之後、設定寫進來之前不顯示：不然使用者馬上做的事會被初始設定蓋掉。
#[test]
fn arriving_torrents_are_not_shown_yet() {
    let root = TempDir::new("engine-arriving");
    let file = root.0.join("甲.bin");
    std::fs::write(&file, vec![7u8; 64 * 1024]).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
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
    backend.shared.lock().adding = 1;
    drop(guard);
    rt.block_on(async {
        let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
        let options = librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(32 * 1024) };
        let bytes = librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap();
        let options = AddTorrentOptions { paused: true, ..AddTorrentOptions::default() };
        let session = &backend.shared.engine.get().unwrap().session;
        session.add_torrent(AddTorrent::from_bytes(bytes), Some(options)).await.unwrap();
    });
    let guard = rt.enter();
    assert!(backend.poll(0).changed.is_empty(), "設定還沒寫進來");
    backend.shared.lock().adding = 0;
    assert_eq!(backend.poll(0).changed.len(), 1);
    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 佇列（App 層實作）：上限 1 個下載時只有排在最前面的在跑，其餘「佇列中」；
/// 調整順序、強制開始、停止都會即時重新分配名額，設定也會存進資料庫。
#[test]
fn queue_limits_which_torrents_run() {
    let root = TempDir::new("engine-queue");
    let source_dir = root.0.join("source");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::create_dir_all(&download_dir).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();

    // 三個 torrent 的檔案都不在下載資料夾裡：檢查完會是「下載中」，但沒有 peer，所以停滯。
    let mut paths = Vec::new();
    for (index, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
        let file = source_dir.join(name);
        let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(31 + index as u32) >> 2) as u8).collect();
        std::fs::write(&file, &content).unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(32 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let path = root.0.join(format!("{index}.torrent"));
        std::fs::write(&path, &bytes).unwrap();
        paths.push(path);
    }

    let _guard = rt.enter();
    let data_dir = root.0.join("data");
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: data_dir.clone(),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    assert_eq!(backend.queue_settings(), Some(QueueSettings::default()), "預設同 qBittorrent：佇列關閉");
    backend
        .execute(Command::SetQueueSettings(QueueSettings {
            enabled: true,
            max_downloads: Some(1),
            max_uploads: Some(1),
            max_active: Some(5),
        }))
        .unwrap();

    // 依序加入（等前一個出現再加下一個，佇列位置才是固定的順序）。
    let mut ids = Vec::new();
    for path in &paths {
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
        let id =
            wait_for("加入", 20, || backend.poll(0).changed.into_iter().map(|t| t.id).find(|id| !ids.contains(id)));
        ids.push(id);
    }
    let state_of = |id: &TorrentId| snapshot(&backend, id).map(|t| (t.state, t.queue_position));
    let expect = |what: &str, wanted: [(TorrentState, Option<u32>); 3]| {
        wait_for(what, 20, || {
            let now: Vec<_> = ids.iter().map(&state_of).collect();
            (now == wanted.iter().map(|w| Some(*w)).collect::<Vec<_>>()).then_some(())
        })
    };
    use TorrentState::{
        ForcedDownloading as F, QueuedDownloading as Q, StalledDownloading as R, StoppedDownloading as S,
    };

    expect("只有第一個在跑", [(R, Some(0)), (Q, Some(1)), (Q, Some(2))]);

    // 把第三個移到最上面：它拿到名額，第一個改排隊。
    backend.execute(Command::QueueTop(vec![ids[2].clone()])).unwrap();
    expect("移到頂端", [(Q, Some(1)), (Q, Some(2)), (R, Some(0))]);

    // 強制開始不受限制、也不佔名額。
    backend.execute(Command::ForceStart(vec![ids[1].clone()])).unwrap();
    expect("強制開始", [(Q, Some(1)), (F, Some(2)), (R, Some(0))]);

    // 停止正在跑的那個：名額讓給下一個。
    backend.execute(Command::Stop(vec![ids[2].clone()])).unwrap();
    expect("停止後讓出名額", [(R, Some(1)), (F, Some(2)), (S, Some(0))]);

    // 關掉佇列：沒停止的都跑。
    backend.execute(Command::SetQueueSettings(QueueSettings { enabled: false, ..QueueSettings::default() })).unwrap();
    wait_for("關閉佇列", 20, || {
        let now: Vec<_> = ids.iter().filter_map(&state_of).map(|s| s.0).collect();
        (now == vec![R, F, S]).then_some(())
    });

    // 設定與使用者的意圖都要存進資料庫。
    {
        let store = MetadataStore::open(&data_dir.join("qbt-rs.sqlite")).unwrap();
        assert_eq!(store.setting::<u8>("queue_enabled"), Some(0));
        assert_eq!(store.setting::<i64>("max_active_downloads"), Some(3));
        let all = store.load_all().unwrap();
        assert_eq!(all[ids[2].as_str()].user_stopped, Some(true));
        assert!(all[ids[1].as_str()].forced);
        assert_eq!(all[ids[2].as_str()].queue_position, Some(0));
    }

    drop(backend);
    drop(_guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 分享限制（App 層，規則同 qBittorrent）：全域的分享率上限達到後開啟超級做種；個別設定的
/// 動作優先於全域（停止、移除但保留檔案）；全域設定重新啟動後還在。不連網路。
#[test]
fn share_limits_act_like_qbittorrent() {
    let root = TempDir::new("share-limits");
    let download_dir = root.0.join("下載");
    let data_dir = root.0.join("資料");
    std::fs::create_dir_all(&download_dir).unwrap();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let mut torrents = Vec::new();
    for (i, name) in ["甲.bin", "乙.bin", "丙.bin"].iter().enumerate() {
        let content: Vec<u8> =
            (0..512 * 1024u32).map(|n| (n.wrapping_mul(2_654_435_761 + i as u32) >> 11) as u8).collect();
        let file = download_dir.join(name);
        std::fs::write(&file, &content).unwrap();
        let bytes = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&file, options, &spawner).await.unwrap().as_bytes().unwrap()
        });
        let path = root.0.join(format!("{i}.torrent"));
        std::fs::write(&path, &bytes).unwrap();
        torrents.push((name.to_string(), path, file));
    }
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
    assert_eq!(backend.global_share_limits(), Some(ShareLimits::GLOBAL_DEFAULT));
    for (_, path, _) in &torrents {
        backend
            .execute(Command::Add(AddRequest {
                source: AddSource::File(path.display().to_string()),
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
    }
    let ids: Vec<TorrentId> = torrents
        .iter()
        .map(|(name, _, _)| {
            wait_for("檢查完成並開始做種", 30, || {
                backend.poll(0).changed.into_iter().find(|t| &t.name == name && t.progress >= 1.0).map(|t| t.id)
            })
        })
        .collect();
    let (a, b, c) = (&ids[0], &ids[1], &ids[2]);
    // 沒有限制時什麼都不做；新的 torrent 每一項都是「預設」。
    let t = snapshot(&backend, a).unwrap();
    assert_eq!((t.share_limits, t.ratio_limit, t.super_seeding), (ShareLimits::default(), None, false));

    // 乙：自己的動作是停止；丙：移除（保留檔案）。分享率上限還是用全域的（目前不限制）。
    let own = |action| ShareLimits { action, ..ShareLimits::default() };
    backend.execute(Command::SetShareLimits { ids: vec![b.clone()], limits: own(ShareLimitAction::Stop) }).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!snapshot(&backend, b).unwrap().stopped, "全域不限制時，個別的動作不會觸發");

    let before = backend.poll(0).revision;
    let global = ShareLimits {
        ratio: Limit::Set(0.0),
        action: ShareLimitAction::EnableSuperSeeding,
        ..ShareLimits::GLOBAL_DEFAULT
    };
    backend.execute(Command::SetShareLimits { ids: vec![c.clone()], limits: own(ShareLimitAction::Remove) }).unwrap();
    backend.execute(Command::SetGlobalShareLimits(global)).unwrap();
    // 分享率 0 ≥ 上限 0：都達到了。
    let t = wait_for("甲開啟超級做種", 10, || snapshot(&backend, a).filter(|t| t.super_seeding));
    assert_eq!(t.ratio_limit, Some(0.0), "分享率上限欄顯示生效的值");
    assert!(!t.stopped);
    assert!(backend.handle(a).unwrap().1.super_seeding(), "引擎也要開啟");
    wait_for("乙停止", 10, || {
        snapshot(&backend, b).filter(|t| t.stopped && t.state == TorrentState::StoppedUploading)
    });
    wait_for("丙移除", 10, || backend.poll(before).removed.contains(c).then_some(()));
    assert!(torrents[2].2.exists(), "「移除 torrent」不刪除檔案");

    // 手動關掉超級做種：限制仍然達到，下一次檢查又會開啟（qBittorrent 每 10 秒檢查一次，也一樣）。
    backend.execute(Command::SetSuperSeeding { ids: vec![a.clone()], enabled: false }).unwrap();
    wait_for("又開啟超級做種", 10, || snapshot(&backend, a).filter(|t| t.super_seeding));

    // 分類的分享限制：甲在「影片/電影」，「影片」的動作是停止，其他（分享率上限 0）沿用全域。
    // 甲自己每一項都是「預設」，所以用分類的，分類沒設定的再往上找（同 qBittorrent）。
    backend.execute(Command::SetCategory { ids: vec![a.clone()], category: "影片/電影".into() }).unwrap();
    let movies = ShareLimits { action: ShareLimitAction::Stop, ..ShareLimits::default() };
    backend.execute(Command::SetCategoryShareLimits { category: "影片".into(), limits: movies }).unwrap();
    wait_for("甲依分類的設定停止", 10, || snapshot(&backend, a).filter(|t| t.stopped));
    assert!(backend.categories().contains(&"影片".to_string()));

    // 上傳名額交給 fork 的 choker（預設同 qBittorrent 20／4；0 等於不限制）。
    let engine_slots = |backend: &LibrqbitBackend| backend.shared.engine.get().unwrap().session.upload_slots();
    assert_eq!(engine_slots(&backend), (Some(20), Some(4)));
    backend.execute(Command::SetUploadSlots(UploadSlots { global: Some(8), per_torrent: Some(0) })).unwrap();
    assert_eq!(engine_slots(&backend), (Some(8), None));
    // 連線數上限（預設同 qBittorrent 500／100），馬上交給 fork。
    let engine_connections =
        |backend: &LibrqbitBackend| backend.shared.engine.get().unwrap().session.connection_limits();
    assert_eq!(engine_connections(&backend), (Some(500), Some(100)));
    backend.execute(Command::SetConnectionLimits(ConnectionLimits { global: Some(50), per_torrent: None })).unwrap();
    assert_eq!(engine_connections(&backend), (Some(50), None));

    // 重新啟動：全域設定和個別設定都還在。
    let session = Arc::clone(&backend.shared.engine.get().unwrap().session);
    drop(guard);
    rt.block_on(session.stop());
    drop(session);
    drop(backend);
    let guard = rt.enter();
    let backend = LibrqbitBackend::start(config(free_port()));
    wait_ready(&backend);
    assert_eq!(backend.global_share_limits(), Some(global));
    assert_eq!(backend.upload_slots(), Some(UploadSlots { global: Some(8), per_torrent: None }));
    assert_eq!(backend.category_share_limits().unwrap().get("影片"), Some(&movies), "分類的設定也要保存");
    assert_eq!(engine_connections(&backend), (Some(50), None), "連線數上限也要保存");
    assert_eq!(engine_slots(&backend), (Some(8), None));
    let t = wait_for("重新啟動後的乙", 30, || snapshot(&backend, b));
    assert_eq!(t.share_limits, own(ShareLimitAction::Stop));
    assert!(t.stopped);
    let t = wait_for("重新啟動後的甲", 30, || snapshot(&backend, a).filter(|t| t.super_seeding));
    assert!(t.time_since_activity_secs.is_none(), "沒有 peer，從來沒有傳輸過");

    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 一個純 BitTorrent v2（BEP 52）torrent：單一檔案、小於一個 piece，所以不需要 piece layers，
/// 檔案的 pieces root 就是唯一一個 piece 的雜湊值。`broken` 時把 piece 改小，檔案就比 piece
/// 大，卻沒有 piece layers（不完整的 torrent）。
fn v2_torrent(name: &str, data: &[u8], broken: bool) -> Vec<u8> {
    use librqbit::merkle::{merkle_root, num_leafs, sha256, BLOCK_SIZE, ZERO};
    let leaves: Vec<_> = data.chunks(BLOCK_SIZE as usize).map(sha256).collect();
    let root = merkle_root(&leaves, num_leafs(leaves.len() as u64), ZERO);
    let piece_length = if broken { 16 * 1024 } else { 64 * 1024 };
    let bstr = |b: &[u8]| {
        let mut v = format!("{}:", b.len()).into_bytes();
        v.extend_from_slice(b);
        v
    };
    let mut info = b"d9:file treed".to_vec();
    info.extend_from_slice(&bstr(name.as_bytes()));
    info.extend_from_slice(format!("d0:d6:lengthi{}e11:pieces root", data.len()).as_bytes());
    info.extend_from_slice(&bstr(&root));
    info.extend_from_slice(b"eee12:meta versioni2e4:name");
    info.extend_from_slice(&bstr(name.as_bytes()));
    info.extend_from_slice(format!("12:piece lengthi{piece_length}ee").as_bytes());
    let mut torrent = b"d4:info".to_vec();
    torrent.extend_from_slice(&info);
    torrent.push(b'e');
    torrent
}

/// 純 v2 torrent：已經在磁碟上的檔案通過 v2（SHA-256 merkle）檢查，直接是完成狀態；
/// 一般分頁只有 v2 雜湊值。缺少 piece layers 的 torrent 要有看得懂的錯誤。
#[test]
fn v2_only_torrent_is_checked_and_shows_its_hash() {
    let root = TempDir::new("engine-v2");
    let download_dir = root.0.join("dl");
    std::fs::create_dir_all(&download_dir).unwrap();
    let content: Vec<u8> = (0..40_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(download_dir.join("v2 測試.bin"), &content).unwrap();
    let torrent = v2_torrent("v2 測試.bin", &content, false);
    let parsed = librqbit::torrent_from_bytes(&torrent).unwrap();
    let v2_hash = parsed.info_hash_v2.unwrap().as_string();
    let torrent_path = root.0.join("v2.torrent");
    std::fs::write(&torrent_path, &torrent).unwrap();
    let broken_path = root.0.join("v2-broken.torrent");
    std::fs::write(&broken_path, v2_torrent("大檔.bin", &content, true)).unwrap();

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir,
        data_dir: root.0.join("data"),
        listen_port: Some(free_port()),
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    let add = |path: &std::path::Path| {
        backend.execute(Command::Add(AddRequest {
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
    };
    add(&torrent_path).unwrap();
    let done = wait_for("v2 檢查完成", 30, || backend.poll(0).changed.into_iter().find(|t| t.progress >= 1.0));
    assert_eq!(done.info_hash_v2.as_deref(), Some(v2_hash.as_str()));
    assert_eq!(done.info_hash_v1, None, "純 v2 torrent 沒有 v1 雜湊值");
    assert_eq!(done.total_downloaded, 0, "檔案本來就在，不必下載");

    // 錯誤從背景工作回報，用 poll 的錯誤清單看。
    add(&broken_path).unwrap();
    let error = wait_for("缺少 piece layers 的錯誤", 20, || backend.poll(0).errors.into_iter().next());
    assert!(error.what.contains("piece layers"), "{error:?}");
    assert!(error.how.contains(".torrent"), "{error:?}");

    drop(backend);
    drop(guard);
    rt.shutdown_timeout(Duration::from_secs(2));
}

/// 網頁介面（`peek`）先讀到變動時，桌面還沒有：不能說沒有動靜，不然桌面要等好幾秒才更新。
#[test]
fn not_quiet_until_the_desktop_has_seen_the_changes() {
    let root = TempDir::new("安靜");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let backend = LibrqbitBackend::start(EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir: root.0.join("資料"),
        listen_port: None,
        upnp: false,
        dht: false,
        lsd: false,
    });
    wait_ready(&backend);
    wait_for("沒有動靜", 10, || {
        backend.poll(0);
        backend.is_quiet().then_some(())
    });
    backend.shared.lock().bump();
    backend.peek(0);
    assert!(!backend.is_quiet());
    backend.poll(0);
    assert!(backend.is_quiet());
}

/// 清單的檔案損壞時說明是哪個檔案，不是叫人換連接埠。
#[test]
fn a_broken_session_file_is_explained() {
    let root = TempDir::new("壞掉的清單");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _guard = rt.enter();
    let config = || EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir: root.0.join("資料"),
        listen_port: None,
        upnp: false,
        dht: false,
        lsd: false,
    };
    let folder = config().data_dir.join("session");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("session.json"), "").unwrap();
    let backend = LibrqbitBackend::start(config());
    let error = wait_for("說明", 20, || backend.peek_startup_error());
    assert!(error.message().contains("session.json"), "{}", error.message());
}
