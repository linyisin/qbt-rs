// qbt-rs — librqbit 後端的測試：自動 torrent 管理與分類的路徑（真的引擎、真的檔案，不連網路）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 這裡最重要的是「哪些操作會搬使用者的檔案、哪些不會」：每一項都看檔案實際在哪裡。

use super::*;
use crate::backend::category_paths::{AutoManagement, CategoryDownloadPath, CategoryPaths};

struct Fixture {
    backend: Option<LibrqbitBackend>,
    root: TempDir,
    torrent: Vec<u8>,
    rt: tokio::runtime::Runtime,
}

const FILE: &str = "資料.bin";

impl Fixture {
    fn new(name: &str) -> Fixture {
        Fixture::made_from(name, |file| file.to_path_buf())
    }

    /// `source`：要做成 torrent 的是檔案，還是它所在的資料夾。
    fn made_from(name: &str, source: fn(&std::path::Path) -> PathBuf) -> Fixture {
        let root = TempDir::new(name);
        std::fs::create_dir_all(root.0.join("下載")).unwrap();
        let file = root.0.join("單集").join(FILE);
        let content: Vec<u8> = (0..128 * 1024u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, content).unwrap();
        let source = source(&file);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let torrent = rt.block_on(async {
            let spawner = librqbit::spawn_utils::BlockingSpawner::new(2);
            let options =
                librqbit::CreateTorrentOptions { name: None, trackers: vec![], piece_length: Some(64 * 1024) };
            librqbit::create_torrent(&source, options, &spawner).await.unwrap().as_bytes().unwrap().to_vec()
        });
        let mut fixture = Fixture { backend: None, root, torrent, rt };
        fixture.start();
        fixture
    }

    fn start(&mut self) {
        let _guard = self.rt.enter();
        let backend = LibrqbitBackend::start(EngineConfig {
            download_dir: self.root.0.join("下載"),
            data_dir: self.root.0.join("設定"),
            listen_port: Some(free_port()),
            upnp: false,
            dht: false,
            lsd: false,
        });
        wait_ready(&backend);
        self.backend = Some(backend);
    }

    fn restart(&mut self) {
        let old = self.backend.take().unwrap();
        old.save_before_exit();
        self.rt.block_on(old.shutdown());
        drop(old);
        self.start();
    }

    fn backend(&self) -> &LibrqbitBackend {
        self.backend.as_ref().unwrap()
    }

    fn run(&self, command: Command) {
        self.backend().execute(command).unwrap();
    }

    /// 「下載/影片」→ 完整路徑，用這個平台的分隔符號。
    fn path(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.root.0.clone(), |path, name| path.join(name))
    }

    fn text(&self, rel: &str) -> String {
        self.path(rel).display().to_string()
    }

    /// 把內容先放在那個資料夾，加入之後檢查完就是下載好的。
    fn put_content(&self, folder: &str) {
        std::fs::create_dir_all(self.path(folder)).unwrap();
        std::fs::copy(self.path("單集").join(FILE), self.path(folder).join(FILE)).unwrap();
    }

    fn add(&self, category: &str, auto_managed: Option<bool>, save_path: &str) -> TorrentId {
        self.run(Command::Add(AddRequest {
            source: AddSource::Bytes { name: "資料".into(), data: self.torrent.clone() },
            save_path: save_path.into(),
            auto_managed,
            category: category.into(),
            tags: vec![],
            stopped: true,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: MergeTrackers::Auto,
        }));
        // 還沒做完的移除會先做完才加入；一直輪詢（介面也是），清單裡的舊的不算。
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.backend().shared.lock().adding > 0 {
            assert!(Instant::now() < deadline, "等太久：加入");
            self.torrent();
            std::thread::yield_now();
        }
        self.settled().id
    }

    /// 輪詢一次；引擎說的任何錯誤都讓測試失敗（預期會出錯的地方自己呼叫 `poll`）。
    fn torrent(&self) -> Option<TorrentSnapshot> {
        assert_eq!(self.backend().poll(0).errors, vec![]);
        self.backend().shared.lock().snapshots.values().next().map(|(t, _)| t.clone())
    }

    /// 等到檢查完，也沒有等著搬或正在搬的。
    fn settled(&self) -> TorrentSnapshot {
        wait_for("檢查與搬移都做完", 30, || {
            // 看引擎的狀態：停止的 torrent 在檢查時，快照顯示的是「停止」。
            let ready = || {
                let id = self.torrent()?.id;
                let waiting = !self.backend().shared.lock().moves.is_empty();
                let (_, handle) = self.backend().handle(&id).ok()?;
                let checking = matches!(handle.stats().state, TorrentStatsState::Initializing { .. });
                (!waiting && !checking && !handle.is_moving()).then_some(())
            };
            ready()?;
            // 準備好之後再讀一次，才是最新的內容。
            self.torrent()
        })
    }

    /// 檔案在哪個資料夾（相對於測試的根目錄）；只能有一份。
    fn file_is_in(&self) -> String {
        fn find(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().filter_map(Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    find(&path, out);
                } else if entry.file_name() == FILE {
                    out.push(dir.to_path_buf());
                }
            }
        }
        let mut found = Vec::new();
        find(&self.root.0, &mut found);
        // 做成 torrent 的原始檔不算。
        found.retain(|p| p != &self.path("單集"));
        assert_eq!(found.len(), 1, "檔案要剛好有一份：{found:?}");
        found[0].strip_prefix(&self.root.0).unwrap().to_string_lossy().replace('\\', "/")
    }

    /// (檔案在哪裡, 是不是自動管理)。
    fn now(&self) -> (String, bool) {
        let t = self.settled();
        let place = self.file_is_in();
        assert_eq!(std::path::Path::new(&t.save_path), self.path(&place), "顯示的儲存路徑和實際的一樣");
        (place, t.auto_managed)
    }

    fn set_auto(&self, change: impl FnOnce(&mut AutoManagement)) {
        self.set_downloads(|d| change(&mut d.auto));
    }

    fn set_downloads(&self, change: impl FnOnce(&mut DownloadSettings)) {
        let mut settings = self.backend().download_settings().unwrap();
        change(&mut settings);
        self.run(Command::SetDownloadSettings(settings));
    }

    fn set_category_path(&self, category: &str, save_path: &str) {
        self.run(Command::SetCategoryPaths {
            category: category.into(),
            paths: CategoryPaths { save_path: save_path.into(), download_path: CategoryDownloadPath::Default },
        });
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(backend) = self.backend.take() {
            self.rt.block_on(backend.shutdown());
        }
    }
}

fn at(place: &str, auto: bool) -> (String, bool) {
    (place.to_string(), auto)
}

/// 手動管理（預設）：換分類、改分類的路徑、改預設路徑，檔案都不動。
#[test]
fn manual_torrents_stay_where_they_are() {
    let f = Fixture::new("auto-manual");
    f.put_content("下載");
    let id = f.add("", None, "");
    assert_eq!(f.now(), at("下載", false), "預設是手動");

    f.set_auto(|a| {
        a.manual_on_default_path_change = false;
        a.manual_on_category_path_change = false;
    });
    f.run(Command::SetCategory { ids: vec![id.clone()], category: "影片".into() });
    assert_eq!(f.now(), at("下載", false), "換分類");
    f.set_category_path("影片", &f.text("影片庫"));
    assert_eq!(f.now(), at("下載", false), "改分類的路徑");
    f.set_downloads(|d| d.save_path = f.text("新的下載"));
    assert_eq!(f.now(), at("下載", false), "改預設路徑");
    f.set_downloads(|d| d.use_download_path = true);
    assert_eq!(f.now(), at("下載", false), "開啟未完成的路徑");
    f.run(Command::RemoveCategory("影片".into()));
    assert_eq!(f.now(), at("下載", false), "移除分類");
}

/// 開關自動管理、換分類、移除分類（預設的設定）。
#[test]
fn automatic_torrents_follow_their_category() {
    let mut f = Fixture::new("auto-category");
    f.put_content("下載");
    let id = f.add("", None, "");
    let ids = || vec![id.clone()];
    let category = |name: &str| f.run(Command::SetCategory { ids: vec![id.clone()], category: name.into() });

    category("影片/電影");
    assert_eq!(f.now(), at("下載", false));
    f.run(Command::SetAutoManaged { ids: ids(), enabled: true });
    assert_eq!(f.now(), at("下載/影片/電影", true), "開啟時搬到分類的位置");
    category("書");
    assert_eq!(f.now(), at("下載/書", true), "換分類");
    // 連續換好幾次，最後在最後一個的位置。
    for name in ["甲", "乙", "丙"] {
        category(name);
        f.backend().poll(0);
    }
    assert_eq!(f.now(), at("下載/丙", true), "連續換分類");
    category("影片/電影");
    f.run(Command::RemoveCategory("影片/電影".into()));
    assert_eq!(f.now(), at("下載/影片", true), "移除分類：到上層分類的位置");

    f.run(Command::SetAutoManaged { ids: ids(), enabled: false });
    assert_eq!(f.now(), at("下載/影片", false), "關閉時留在原處");
    f.run(Command::SetAutoManaged { ids: ids(), enabled: true });
    f.set_auto(|a| a.manual_on_category_change = true);
    f.run(Command::SetCategory { ids: ids(), category: "書".into() });
    assert_eq!(f.now(), at("下載/影片", false), "設定成換分類時改成手動");

    // 重新啟動不搬檔，自動管理的狀態還在。
    f.run(Command::SetAutoManaged { ids: ids(), enabled: true });
    assert_eq!(f.now(), at("下載/書", true));
    f.restart();
    assert_eq!(f.now(), at("下載/書", true), "重新啟動");
}

/// 改路徑的設定：預設改成手動、不搬檔；設定成搬移時才搬。路徑沒變的不受影響。
#[test]
fn changed_paths_move_files_only_when_asked_to() {
    let f = Fixture::new("auto-paths");
    f.put_content("下載/影片/電影");
    let id = f.add("影片/電影", Some(true), "");
    assert_eq!(f.now(), at("下載/影片/電影", true));
    let auto = || f.run(Command::SetAutoManaged { ids: vec![id.clone()], enabled: true });

    f.set_category_path("書", &f.text("書庫"));
    assert_eq!(f.now(), at("下載/影片/電影", true), "別的分類");
    f.set_category_path("影片", &f.text("影片庫"));
    assert_eq!(f.now(), at("下載/影片/電影", false), "上層分類的路徑：預設改成手動，不搬");
    auto();
    assert_eq!(f.now(), at("影片庫/電影", true));
    f.set_downloads(|d| d.save_path = f.text("新的下載"));
    assert_eq!(f.now(), at("影片庫/電影", true), "分類有自己的路徑，改預設路徑不受影響");
    f.set_category_path("影片", "");
    assert_eq!(f.now(), at("影片庫/電影", false));
    auto();
    assert_eq!(f.now(), at("新的下載/影片/電影", true));
    f.set_downloads(|d| d.save_path = f.text("下載"));
    assert_eq!(f.now(), at("新的下載/影片/電影", false), "預設路徑：預設改成手動，不搬");
    auto();
    assert_eq!(f.now(), at("下載/影片/電影", true));

    f.set_auto(|a| {
        a.manual_on_default_path_change = false;
        a.manual_on_category_path_change = false;
    });
    assert_eq!(f.now(), at("下載/影片/電影", true), "只改這些選項不會搬");
    f.set_downloads(|d| d.save_path = f.text("新的下載"));
    assert_eq!(f.now(), at("新的下載/影片/電影", true), "設定成搬移：預設路徑");
    f.set_category_path("影片", &f.text("影片庫"));
    assert_eq!(f.now(), at("影片庫/電影", true), "設定成搬移：分類的路徑");
    // 已經下載完的不會搬去未完成的資料夾。
    f.set_downloads(|d| d.use_download_path = true);
    assert_eq!(f.now(), at("影片庫/電影", true), "開啟未完成的路徑");
}

/// 使用者自己指定位置就變成手動；目的地有同名的檔案時不覆蓋，也不刪原來的。
#[test]
fn choosing_a_location_and_name_conflicts() {
    let f = Fixture::new("auto-location");
    f.put_content("下載/書");
    let id = f.add("書", Some(true), "");
    f.run(Command::Move { ids: vec![id.clone()], save_path: f.text("別的地方") });
    assert_eq!(f.now(), at("別的地方", false), "搬移儲存位置");
    f.run(Command::SetAutoManaged { ids: vec![id.clone()], enabled: true });
    assert_eq!(f.now(), at("下載/書", true));
    f.run(Command::SetLocation { ids: vec![id.clone()], save_path: f.text("第三個"), download_path: None });
    assert_eq!(f.now(), at("第三個", false), "Torrent 選項");

    // 一個接一個，不等前一個檢查完、搬完：最後在最後指定的位置，中間不會被拒絕。
    for place in ["甲", "乙", "丙", "第三個"] {
        f.run(Command::Move { ids: vec![id.clone()], save_path: f.text(place) });
        assert_eq!(f.backend().poll(0).errors, vec![]);
    }
    assert_eq!(f.now(), at("第三個", false), "連續搬移");

    std::fs::create_dir_all(f.path("下載/書")).unwrap();
    std::fs::write(f.path("下載/書").join(FILE), "使用者的另一個檔案").unwrap();
    f.run(Command::SetAutoManaged { ids: vec![id], enabled: true });
    let error = wait_for("說明為什麼沒搬", 20, || f.backend().poll(0).errors.into_iter().next());
    assert!(error.what.contains("同名的檔案"), "{error:?}");
    assert_eq!(std::fs::read(f.path("下載/書").join(FILE)).unwrap(), "使用者的另一個檔案".as_bytes(), "沒有覆蓋");
    assert_eq!(
        std::fs::read(f.path("第三個").join(FILE)).unwrap(),
        std::fs::read(f.path("單集").join(FILE)).unwrap(),
        "還在"
    );
}

/// 新增時的位置：自動、手動、照設定，以及未完成的路徑。
#[test]
fn where_new_torrents_go() {
    let f = Fixture::new("auto-add");
    f.set_category_path("影片", &f.text("影片庫"));
    let place = |category: &str, auto, save_path: &str| {
        let id = f.add(category, auto, save_path);
        let t = f.settled();
        f.run(Command::Remove { ids: vec![id], delete_files: true });
        wait_for("移除", 20, || f.torrent().is_none().then_some(()));
        let rel = |p: &str| {
            let path = std::path::Path::new(p);
            path.strip_prefix(&f.root.0).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default()
        };
        (rel(&t.save_path), rel(&t.download_path), t.auto_managed)
    };
    let expect = |save: &str, download: &str, auto: bool| (save.to_string(), download.to_string(), auto);

    assert_eq!(place("影片", None, ""), expect("下載", "", false), "預設是手動，不看分類");
    assert_eq!(place("影片", Some(true), ""), expect("影片庫", "", true));
    assert_eq!(place("影片", None, &f.text("自己選的")), expect("自己選的", "", false));
    f.set_auto(|a| a.category_paths_in_manual = true);
    assert_eq!(place("影片", None, ""), expect("影片庫", "", false), "手動也用分類的路徑");
    assert_eq!(place("影片", None, "動畫"), expect("影片庫/動畫", "", false), "相對路徑接在分類的路徑後面");
    f.set_auto(|a| {
        a.category_paths_in_manual = false;
        a.by_default = true;
    });
    assert_eq!(place("影片", None, ""), expect("影片庫", "", true), "預設自動");
    assert_eq!(place("影片", None, &f.text("自己選的")), expect("自己選的", "", false), "選了路徑就是手動");

    f.set_downloads(|d| {
        d.use_download_path = true;
        d.download_path = f.text("未完成");
    });
    assert_eq!(place("影片", Some(true), ""), expect("影片庫", "未完成/影片", true));
    assert_eq!(place("影片", Some(false), ""), expect("下載", "未完成", false));
}

/// 還沒下載完的在未完成的資料夾；換分類時跟著換，手動改位置時只改完成後要去的地方。
#[test]
fn unfinished_torrents() {
    let f = Fixture::new("auto-unfinished");
    f.set_downloads(|d| {
        d.use_download_path = true;
        d.download_path = f.text("未完成");
    });
    let id = f.add("影片", Some(true), "");
    let paths = || {
        let t = f.settled();
        (t.save_path, t.download_path, t.auto_managed)
    };
    assert_eq!(paths(), (f.text("下載/影片"), f.text("未完成/影片"), true));
    f.run(Command::SetCategory { ids: vec![id.clone()], category: "書".into() });
    assert_eq!(paths(), (f.text("下載/書"), f.text("未完成/書"), true));
    f.run(Command::Move { ids: vec![id.clone()], save_path: f.text("別的地方") });
    assert_eq!(paths(), (f.text("別的地方"), f.text("未完成/書"), false));
}

/// 等著搬的時候移除，再用手動管理加入同一個：舊的搬移不能動到新的。
#[test]
fn a_waiting_move_does_not_outlive_its_torrent() {
    let f = Fixture::new("auto-leftover");
    f.put_content("自己選的");
    let id = f.add("影片", Some(false), &f.text("自己選的"));
    // 輪詢之間：開啟自動管理（還沒開始搬）就移除，保留檔案。
    f.run(Command::SetAutoManaged { ids: vec![id.clone()], enabled: true });
    f.run(Command::Remove { ids: vec![id], delete_files: false });
    // 移除還沒做完就輪詢（`add` 裡面）：不能這時候才開始搬。
    f.add("影片", Some(false), &f.text("自己選的"));
    assert_eq!(f.now(), at("自己選的", false));
    assert_eq!(f.torrent().unwrap().progress, 1.0, "原來的資料還在");
}

/// 正在搬的時候移除（保留檔案）：搬完才移除，檔案只在新的位置，馬上重新加入也找得到。
#[test]
fn removing_waits_for_a_running_move() {
    let f = Fixture::new("auto-remove-moving");
    f.put_content("下載");
    let id = f.add("影片", Some(false), "");
    f.run(Command::SetAutoManaged { ids: vec![id.clone()], enabled: true });
    f.torrent();
    f.run(Command::Remove { ids: vec![id], delete_files: false });
    f.add("影片", Some(true), "");
    assert_eq!(f.now(), at("下載/影片", true));
    assert_eq!(f.torrent().unwrap().progress, 1.0, "原來的資料還在");
    let state = f.backend().shared.lock();
    assert!(state.leaving.is_empty() && state.moves.is_empty());
}

/// 換分類之後、還沒處理就下載完成：搬到新分類的位置。
#[test]
fn finishing_uses_the_latest_category() {
    let f = Fixture::new("auto-finish");
    f.set_downloads(|d| {
        d.use_download_path = true;
        d.download_path = f.text("未完成");
    });
    let id = f.add("影片", Some(true), "");
    let hash = id.as_str().to_string();
    f.run(Command::SetCategory { ids: vec![id], category: "書".into() });
    {
        let mut state = f.backend().shared.lock();
        let old = state.meta[&hash].move_on_finish.clone().unwrap();
        assert_eq!(old, f.text("下載/影片"), "還沒處理換分類");
        LibrqbitBackend::move_finished(&mut state, &hash, old, None);
        state.meta.get_mut(&hash).unwrap().completed_on = Some(1);
    }
    assert_eq!(f.settled().save_path, f.text("下載/書"));
}

/// 2027-01-02 以前，「資料夾裡只有一個檔案」的 torrent 沒有自己的資料夾。已經在清單裡的留在原處：重新啟動、
/// 換分類都不搬；自己指定位置時照搬，也不會多出一層資料夾。
#[test]
fn torrents_from_before_the_folder_rule_stay_where_they_are() {
    use crate::backend::ContentLayout;
    let mut f = Fixture::made_from("engine-auto-old-layout", |file| file.parent().unwrap().to_path_buf());
    let layout = |f: &Fixture, content_layout| {
        let settings = f.backend().download_settings().unwrap();
        f.run(Command::SetDownloadSettings(DownloadSettings { content_layout, ..settings }));
    };
    // 舊版留下的樣子：沒有自己的資料夾。
    layout(&f, ContentLayout::NoSubfolder);
    f.put_content("下載");
    let id = f.add("", Some(false), "");
    layout(&f, ContentLayout::Original);
    for step in ["加入後", "重新啟動後"] {
        let t = f.settled();
        assert_eq!((f.file_is_in().as_str(), t.save_path, t.progress), ("下載", f.text("下載"), 1.0), "{step}");
        f.restart();
    }
    f.run(Command::SetCategory { ids: vec![id.clone()], category: "影片".into() });
    assert_eq!((f.settled().progress, f.file_is_in().as_str()), (1.0, "下載"));
    f.run(Command::Move { ids: vec![id.clone()], save_path: f.text("別處") });
    let t = f.settled();
    assert_eq!((f.file_is_in().as_str(), t.save_path, t.progress), ("別處", f.text("別處"), 1.0));

    // 新加入的在自己的資料夾裡。
    f.run(Command::Remove { ids: vec![id], delete_files: true });
    f.put_content("下載/單集");
    f.add("", Some(false), "");
    let t = f.settled();
    assert_eq!((f.file_is_in().as_str(), t.save_path, t.progress), ("下載/單集", f.text("下載"), 1.0));
}
