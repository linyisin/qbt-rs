// qbt-rs — 主程式的測試：列表：篩選、排序、選取、詳細面板
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn boot_loads_everything_sorted_by_queue_position() {
    let app = app(60);
    assert_eq!(app.torrents.len(), 60);
    assert_eq!(app.order.len(), 60);
    assert_eq!(app.counts.total, 60);
    assert_eq!(app.counts.status[0], 60, "「全部」要等於總數");
    // 有佇列位置的排前面且遞增，沒有的（已完成）排後面。
    let positions: Vec<Option<u32>> = app.order.iter().map(|id| app.torrents[id].queue_position).collect();
    let numbered: Vec<u32> = positions.iter().flatten().copied().collect();
    assert!(numbered.windows(2).all(|w| w[0] < w[1]));
    let first_none = positions.iter().position(Option::is_none).unwrap();
    assert!(positions[first_none..].iter().all(Option::is_none));
}

#[test]
fn default_columns_follow_qbittorrent() {
    let app = app(5);
    assert_eq!(app.columns.len(), 38);
    assert_eq!(app.visible_columns().count(), 14);
}

#[test]
fn status_filter_and_counts_agree() {
    let mut app = app(200);
    for (index, status) in StatusFilter::ALL.iter().enumerate() {
        let _ = app.update(Message::StatusFilterSelected(*status));
        assert_eq!(app.order.len(), app.counts.status[index], "{status:?} 的數量要和篩選結果一致");
    }
}

#[test]
fn category_tag_and_tracker_filters_agree_with_counts() {
    let mut app = app(200);
    for (category, count) in app.counts.categories.clone() {
        let _ = app.update(Message::CategorySelected(Some(category.clone())));
        assert_eq!(app.order.len(), count, "分類 {category}");
    }
    let _ = app.update(Message::CategorySelected(Some(String::new())));
    assert_eq!(app.order.len(), app.counts.uncategorized);
    let _ = app.update(Message::CategorySelected(None));

    for (tag, count) in app.counts.tags.clone() {
        let _ = app.update(Message::TagSelected(Some(tag.clone())));
        assert_eq!(app.order.len(), count, "標籤 {tag}");
    }
    let _ = app.update(Message::TagSelected(Some(String::new())));
    assert_eq!(app.order.len(), app.counts.untagged);
    let _ = app.update(Message::TagSelected(None));

    for (host, count) in app.counts.trackers.clone() {
        let _ = app.update(Message::TrackerSelected(Some(host.clone())));
        assert_eq!(app.order.len(), count, "tracker {host}");
    }
    let _ = app.update(Message::TrackerSelected(Some(String::new())));
    assert_eq!(app.order.len(), app.counts.trackerless);
}

#[test]
fn search_filters_by_name_case_insensitively() {
    let mut app = app(60);
    let _ = app.update(Message::SearchChanged("UBUNTU".into()));
    assert!(!app.order.is_empty());
    assert!(app.order.iter().all(|id| app.torrents[id].name.to_lowercase().contains("ubuntu")));
    let _ = app.update(Message::SearchChanged("紅樓夢".into()));
    assert!(app.order.iter().all(|id| app.torrents[id].name.contains("紅樓夢")));
    // Esc 清除篩選文字。
    let _ = app.update(key(Named::Escape));
    assert_eq!(app.order.len(), 60);
}

#[test]
fn clicking_header_toggles_sort() {
    let mut app = app(60);
    let _ = app.update(Message::Sort(Column::Name));
    assert_eq!(app.sort.column, Column::Name);
    assert!(!app.sort.descending);
    let ascending = app.order.clone();
    let _ = app.update(Message::Sort(Column::Name));
    assert!(app.sort.descending);
    let mut reversed = app.order.clone();
    reversed.reverse();
    assert_eq!(ascending, reversed);
}

#[test]
fn mouse_selection_with_modifiers() {
    let mut app = app(60);
    let (a, b, c) = (app.order[2].clone(), app.order[5].clone(), app.order[8].clone());

    let _ = app.update(Message::RowPressed(a.clone()));
    assert_eq!(app.selected_ids(), vec![a]);

    // Shift：從起點選到這一列。
    app.modifiers = Modifiers::SHIFT;
    let _ = app.update(Message::RowPressed(b));
    assert_eq!(app.selected_ids(), app.order[2..=5].to_vec());

    // Ctrl：切換單一列。
    app.modifiers = Modifiers::COMMAND;
    let _ = app.update(Message::RowPressed(c.clone()));
    assert_eq!(app.selection.len(), 5);
    let _ = app.update(Message::RowPressed(c.clone()));
    assert_eq!(app.selection.len(), 4);

    app.modifiers = Modifiers::default();
    let _ = app.update(Message::RowPressed(c.clone()));
    assert_eq!(app.selected_ids(), vec![c]);
}

#[test]
fn right_click_keeps_multi_selection_only_on_selected_rows() {
    let mut app = app(60);
    let _ = app.update(ctrl("a"));
    assert_eq!(app.selection.len(), 60);
    let _ = app.update(Message::RowRightPressed(app.order[3].clone()));
    assert_eq!(app.selection.len(), 60, "在已選取的列上按右鍵要保留多選");

    // 放開 Ctrl（實際執行時 iced 會送 ModifiersChanged）之後再單擊。
    let _ = app.update(Message::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::default())));
    let _ = app.update(Message::RowPressed(app.order[0].clone()));
    let _ = app.update(Message::RowRightPressed(app.order[7].clone()));
    assert_eq!(app.selected_ids(), vec![app.order[7].clone()]);
}

#[test]
fn keyboard_navigation_moves_and_extends_selection() {
    let mut app = app(60);
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.cursor, Some(app.order[0].clone()));
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.selected_ids(), vec![app.order[2].clone()]);

    let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
    let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
    assert_eq!(app.selected_ids(), app.order[2..=4].to_vec());

    let _ = app.update(key(Named::End));
    assert_eq!(app.cursor, Some(app.order[59].clone()));
    let _ = app.update(key(Named::Home));
    assert_eq!(app.cursor, Some(app.order[0].clone()));
    let _ = app.update(key(Named::ArrowUp));
    assert_eq!(app.cursor, Some(app.order[0].clone()), "已經在第一列時不再往上");
}

#[test]
fn details_follow_selection_and_tab() {
    let mut app = app(60);
    assert!(app.current().is_none());
    assert!(app.detail.id.is_none());

    let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
    let _ = app.update(Message::RowPressed(id.clone()));
    assert_eq!(app.detail.id, Some(id.clone()));
    assert!(app.detail.details.is_some());
    assert!(app.detail.files.is_empty(), "不是目前分頁的資料不用取");

    let _ = app.update(Message::TabSelected(DetailTab::Content));
    assert!(!app.detail.files.is_empty());
    let _ = app.update(Message::TabSelected(DetailTab::Peers));
    assert_eq!(app.detail.peers.len() as u32, app.torrents[&id].seeds_connected + app.torrents[&id].leechers_connected);
}

#[test]
fn content_tab_is_sorted_and_stays_sorted() {
    let mut app = app(60);
    let files = |app: &App| app.detail.files.iter().map(|f| (f.path.clone(), f.size)).collect::<Vec<_>>();
    let id = app.order.iter().max_by_key(|id| app.backend.files(id).len()).unwrap().clone();
    let _ = app.update(Message::RowPressed(id));
    let _ = app.update(Message::TabSelected(DetailTab::Content));
    let by_name = files(&app);
    assert!(by_name.len() > 2);

    let _ = app.update(Message::SortFiles(FileColumn::Size));
    let _ = app.update(Message::SortFiles(FileColumn::Size));
    let by_size = files(&app);
    assert!(by_size.is_sorted_by_key(|(_, size)| std::cmp::Reverse(*size)));
    assert_ne!(by_name, by_size);
    // 每秒更新時重新取資料，順序不能跳回去。
    let _ = app.update(Message::Tick);
    assert_eq!(files(&app), by_size);

    // 改優先度認的是檔案編號，不是第幾列。
    let first = app.detail.files[0].clone();
    let _ = app.update(Message::FilePriority(first.index, DownloadPriority::Maximum));
    let changed = app.detail.files.iter().find(|f| f.path == first.path).unwrap();
    assert_eq!(changed.priority, DownloadPriority::Maximum);

    let _ = app.update(Message::SortFiles(FileColumn::Name));
    assert_eq!(files(&app), by_name);
}

// iced 的選單留在原來的那一列：開著的時候那一列不能換成別的檔案。
#[test]
fn files_keep_their_place_while_a_priority_menu_is_open() {
    let mut app = app(60);
    let id = app.order.iter().max_by_key(|id| app.backend.files(id).len()).unwrap().clone();
    let _ = app.update(Message::RowPressed(id.clone()));
    let _ = app.update(Message::TabSelected(DetailTab::Content));
    let _ = app.update(Message::SortFiles(FileColumn::Priority));
    let shown = |app: &App| app.detail.files.iter().map(|f| f.index).collect::<Vec<_>>();
    let before = shown(&app);
    let raise = |app: &App| {
        let files = vec![app.detail.files[0].index];
        app.backend
            .execute(Command::SetFilePriority { id: id.clone(), files, priority: DownloadPriority::Maximum })
            .unwrap();
    };

    let _ = app.update(Message::FileMenu(true));
    raise(&app);
    let _ = app.update(Message::Tick);
    assert_eq!(shown(&app), before, "選單開著：順序不變");
    assert_eq!(app.detail.files[0].priority, DownloadPriority::Maximum, "內容照樣更新");
    let _ = app.update(Message::FileMenu(false));
    assert_eq!(shown(&app).last(), before.first(), "關掉之後才重新排");
}

#[test]
fn web_seeds_can_be_added_edited_and_removed() {
    let mut app = app(60);
    let id = app.order[0].clone();
    let _ = app.update(Message::RowPressed(id.clone()));
    let _ = app.update(alt("b"));
    let before: Vec<String> = app.backend.web_seeds(&id).into_iter().map(|s| s.url).collect();

    // 不是 http 網址：不新增，顯示怎麼處理。
    let _ = app.update(Message::WebSeed(WebSeedMessage::Input("ftp://example.org/a".into())));
    let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("http://")), "{:?}", app.notice);
    assert_eq!(app.backend.web_seeds(&id).len(), before.len());

    let _ = app.update(Message::WebSeed(WebSeedMessage::Input(" https://new.example.org/pub/ ".into())));
    let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
    let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
    assert!(urls.contains(&"https://new.example.org/pub/".to_string()), "{urls:?}");
    assert_eq!(app.web_seed_form, WebSeedForm::default(), "送出後清空輸入框");

    // 編輯：換成新網址，舊的不見。
    let _ = app.update(Message::WebSeed(WebSeedMessage::Edit("https://new.example.org/pub/".into())));
    assert_eq!(app.web_seed_form.editing.as_deref(), Some("https://new.example.org/pub/"));
    let _ = app.update(Message::WebSeed(WebSeedMessage::Input("https://other.example.org/".into())));
    let _ = app.update(Message::WebSeed(WebSeedMessage::Submit));
    let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
    assert!(urls.contains(&"https://other.example.org/".to_string()));
    assert!(!urls.contains(&"https://new.example.org/pub/".to_string()));

    let _ = app.update(Message::WebSeed(WebSeedMessage::Remove("https://other.example.org/".into())));
    let urls: Vec<String> = app.detail.web_seeds.iter().map(|s| s.url.clone()).collect();
    assert_eq!(urls, before);
}

#[test]
fn http_sources_tab_with_alt_b() {
    let mut app = app(60);
    // 假資料裡大約四分之一的 torrent 有 HTTP 來源：找一個有的。
    let id = app.order.iter().find(|id| !app.backend.web_seeds(id).is_empty()).expect("要有 HTTP 來源").clone();
    let _ = app.update(Message::RowPressed(id.clone()));
    assert!(app.detail.web_seeds.is_empty(), "不是目前分頁的資料不用取");
    let _ = app.update(alt("b"));
    assert_eq!(app.active_tab, DetailTab::HttpSources);
    assert_eq!(app.detail.web_seeds, app.backend.web_seeds(&id));
    assert_eq!(DetailTab::ALL[3], DetailTab::HttpSources, "順序同 qBittorrent：使用者之後、內容之前");
}

#[test]
fn column_visibility_and_resize() {
    let mut app = app(5);
    let _ = app.update(Message::ToggleColumn(Column::Tracker));
    assert_eq!(app.visible_columns().count(), 15);
    let _ = app.update(Message::ToggleColumn(Column::Name));
    assert!(app.columns.iter().any(|c| c.column == Column::Name && c.visible), "名稱欄不能隱藏");

    let before = app.columns.iter().find(|c| c.column == Column::Size).unwrap().width;
    let _ = app.update(Message::ColumnResizeStart(Column::Size));
    let _ = app.update(Message::PointerMoved(Point::new(500.0, 0.0)));
    let _ = app.update(Message::PointerMoved(Point::new(540.0, 0.0)));
    assert_eq!(app.columns.iter().find(|c| c.column == Column::Size).unwrap().width, before + 40.0);
    let _ = app.update(Message::PointerMoved(Point::new(0.0, 0.0)));
    assert_eq!(app.columns.iter().find(|c| c.column == Column::Size).unwrap().width, size::COLUMN_MIN_WIDTH);
    let _ = app.update(Message::PointerReleased);
    assert!(app.resizing.is_none());
}

#[test]
fn reduce_motion_disables_fades() {
    let mut app = app(60);
    let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
    let _ = app.update(Message::RowPressed(id.clone()));
    let _ = app.update(Message::Do(Action::Stop));
    assert!(app.flash.contains_key(&id), "狀態群組改變時要有淡入");
    assert!(app.fade(&id) < 1.0);

    let _ = app.update(Message::SetReduceMotion(true));
    assert!(app.flash.is_empty());
    assert_eq!(app.fade(&id), 1.0);
    let _ = app.update(Message::Do(Action::Start));
    assert!(app.flash.is_empty(), "開啟「減少動態效果」後不再產生動畫");
}

#[test]
fn only_visible_rows_are_rendered() {
    assert_eq!(visible_range(0.0, 280.0, 5_000), 0..17);
    let range = visible_range(28_000.0, 280.0, 5_000);
    assert_eq!(range, 994..1_017);
    assert!(range.len() < 30, "5000 筆也只畫看得見的那幾列");
    assert_eq!(visible_range(0.0, 800.0, 3), 0..3);
    assert_eq!(visible_range(999_999.0, 800.0, 3), 3..3);
    assert_eq!(visible_range(-5.0, 0.0, 0), 0..0);

    let mut app = app(5_000);
    assert!(app.visible_rows().len() < 60);
    let _ = app.update(key(Named::End));
    assert_eq!(app.cursor, Some(app.order[4_999].clone()));
}

#[test]
fn scroll_target_keeps_cursor_visible() {
    assert_eq!(scroll_target(0, 0.0, 280.0), None);
    assert_eq!(scroll_target(9, 0.0, 280.0), None);
    assert_eq!(scroll_target(10, 0.0, 280.0), Some(28.0));
    assert_eq!(scroll_target(2, 280.0, 280.0), Some(56.0));
}

#[test]
fn speed_history_is_bounded() {
    let mut app = app(10);
    for _ in 0..(size::SPEED_HISTORY_SECS + 50) {
        app.push_speed_sample((1, 1));
    }
    assert_eq!(app.speed_history.len(), size::SPEED_HISTORY_SECS);
}

#[test]
fn peer_countries_follow_the_setting_and_database() {
    use crate::geoip::database::writer::{build, v4};
    let peer = |ip: &str| PeerInfo {
        country: "ZZ".into(),
        ip: ip.into(),
        port: 6881,
        connection: "BT".into(),
        flags: String::new(),
        flags_description: String::new(),
        client: String::new(),
        peer_id_client: String::new(),
        progress: None,
        download_rate: 0,
        upload_rate: 0,
        total_downloaded: 0,
        total_uploaded: 0,
        relevance: None,
    };
    let mut app = app(5);
    assert!(app.resolve_countries, "mock 模式顯示範例國家");
    // 沒有資料庫（mock）：保留後端給的國家。
    let mut peers = vec![peer("61.216.1.1")];
    app.resolve_peer_countries(&mut peers);
    assert_eq!(peers[0].country, "ZZ");

    // 資料夾裡有這個月的資料庫：開啟設定時直接讀檔，不下載。
    let dir = std::env::temp_dir().join(format!("qbt-rs-app-geoip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let raw = build(&[(v4([61, 216, 0, 0]), 112, "TW")], 24, chrono::Utc::now().timestamp() as u64);
    std::fs::create_dir_all(dir.join("GeoDB")).unwrap();
    std::fs::write(crate::geoip::database_path(&dir), raw).unwrap();
    app.geoip_dir = Some(dir.clone());
    app.resolve_countries = false;
    let _ = app.update(alt("o"));
    let _ = app.update(Message::Settings(SettingsMessage::ResolveCountries(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert!(app.resolve_countries);
    assert!(app.geoip.is_some(), "讀到資料夾裡的資料庫");
    assert!(!app.geoip_updating, "資料庫是這個月的，不用下載");
    assert!(crate::geoip::load_setting(&dir), "設定要存起來");
    let mut peers = vec![peer("61.216.1.1"), peer("::ffff:61.216.9.9"), peer("192.168.1.2"), peer("not an ip")];
    app.resolve_peer_countries(&mut peers);
    let countries: Vec<&str> = peers.iter().map(|p| p.country.as_str()).collect();
    assert_eq!(countries, ["TW", "TW", "", ""]);

    // 關閉：釋放資料庫、清空國家。
    let _ = app.update(alt("o"));
    let _ = app.update(Message::Settings(SettingsMessage::ResolveCountries(false)));
    let _ = app.update(Message::DialogSubmit);
    assert!(!app.resolve_countries && app.geoip.is_none());
    assert!(!crate::geoip::load_setting(&dir));
    app.resolve_peer_countries(&mut peers);
    assert!(peers.iter().all(|p| p.country.is_empty()));

    // 下載失敗：使用者剛開啟時要顯示說明。
    app.notice = None;
    let error = crate::geoip::UpdateError { message: "無法下載".into(), detail: "x".into() };
    app.geoip_updating = true;
    let _ = app.update(Message::GeoIpUpdated(Err(error.clone()), true));
    assert!(!app.geoip_updating);
    assert_eq!(app.notice.as_deref(), Some("無法下載"));
    app.notice = None;
    let _ = app.update(Message::GeoIpUpdated(Err(error), false));
    assert!(app.notice.is_none(), "背景更新失敗只寫記錄");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn execution_log_page() {
    let mut app = app(5);
    // 預設關閉（同 qBittorrent）：Alt+4 沒有作用，「檢視 → 執行紀錄」的類型選項停用。
    let _ = app.update(key_with(Key::Character("4".into()), Modifiers::ALT));
    assert_eq!(app.page, Page::Transfers);
    let view = menu_bar::entries(&app, MenuId::View);
    let Some(Entry::Submenu { entries: log_menu, .. }) =
        view.iter().find(|e| matches!(e, Entry::Submenu { title: "執行紀錄", .. }))
    else {
        panic!("檢視選單要有「執行紀錄」")
    };
    assert!(log_menu.iter().skip(2).all(|e| matches!(e, Entry::Action { message: None, .. })));

    let _ = app.update(Message::Log(LogMessage::Toggle));
    let _ = app.update(key_with(Key::Character("4".into()), Modifiers::ALT));
    assert_eq!(app.page, Page::Log);
    crate::log::log_msg("執行紀錄測試：警告", crate::log::MsgType::Warning);
    crate::log::add_peer("192.0.2.200", true, "IP 過濾（連入）");
    app.refresh();
    let mine = |app: &App| app.log_page.rows().into_iter().filter(|r| r.text.starts_with("執行紀錄測試")).count();
    assert_eq!(mine(&app), 1, "輪詢時取得新的紀錄");
    // 最新的在最上面（紀錄是全域的，同時執行的其他測試也會寫，所以只檢查順序）。
    let ids: Vec<u64> = app.log_page.rows().iter().map(|r| r.id).collect();
    assert!(ids.windows(2).all(|w| w[0] > w[1]), "最新的在最上面");

    // 篩選掉警告。
    let _ = app.update(Message::Log(LogMessage::ToggleType(crate::log::MsgType::Warning)));
    assert_eq!(mine(&app), 0);
    let _ = app.update(Message::Log(LogMessage::ToggleType(crate::log::MsgType::Warning)));

    // 鍵盤選取，Menu 鍵開選單，有選取時才有「複製」。
    let _ = app.update(key(Named::Home));
    assert_eq!(app.log_page.selection.len(), 1);
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Log));
    assert!(menu_bar::entries(&app, MenuId::Log).iter().any(|e| matches!(e, Entry::Action { title: "複製", .. })));
    let _ = app.update(key(Named::Escape));

    // 封鎖的 IP 分頁（→ 鍵），再清除：只清畫面上的，紀錄本身還在。
    let _ = app.update(key(Named::ArrowRight));
    assert_eq!(app.log_page.tab, LogTab::Blocked);
    assert!(app.log_page.selection.is_empty(), "換分頁清掉選取");
    assert!(app.log_page.rows().iter().any(|r| r.text == "192.0.2.200 被擋下了，原因：IP 過濾（連入）。"));
    let _ = app.update(Message::Log(LogMessage::Clear));
    assert!(app.log_page.rows().is_empty());
    assert!(crate::log::peers(None).iter().any(|p| p.ip == "192.0.2.200"));

    // 關閉分頁：回到傳輸。
    let _ = app.update(Message::Log(LogMessage::Toggle));
    assert_eq!(app.page, Page::Transfers);
}

#[test]
fn tracker_list_menu_add_edit_remove() {
    let mut app = app(30);
    let id = app
        .order
        .iter()
        .find(|id| app.torrents[*id].trackers.len() >= 2 && !app.torrents[*id].stopped)
        .cloned()
        .expect("假資料裡要有兩個以上 tracker 的執行中 torrent");
    let _ = app.update(Message::RowPressed(id));
    let _ = app.update(Message::TabSelected(DetailTab::Trackers));
    let titles = |app: &App| -> Vec<&'static str> {
        menu_bar::entries(app, MenuId::Trackers)
            .iter()
            .filter_map(|e| match e {
                Entry::Action { title, .. } => Some(*title),
                _ => None,
            })
            .collect()
    };
    assert_eq!(titles(&app), vec!["新增 tracker…", "對全部強制重新宣告"], "沒有選取時");

    // 選取：鍵盤 ↓ 選第一個，Shift+↓ 加選下一個。
    let _ = app.update(Message::TrackerPressed(app.tracker_keys()[0].clone()));
    assert_eq!(app.focus, FocusArea::Details);
    let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
    assert_eq!(app.tracker_list.selected.len(), 2);
    assert_eq!(app.active_tab, DetailTab::Trackers, "↑↓ 不換分頁");
    assert!(titles(&app).contains(&"對選取的 tracker 強制重新宣告"));
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Trackers));
    let _ = app.update(key(Named::Escape));

    // 換層：第一個在最上面一層，第二個可以往上移到同一層；全部都在最上面時不能再往上。
    let tiers = |app: &App| -> Vec<u32> { app.current().unwrap().trackers.iter().map(|t| t.tier).collect() };
    let up = |app: &App| {
        menu_bar::entries(app, MenuId::Trackers).into_iter().find_map(|e| match e {
            Entry::Action { title: "往上移一層（先使用）", message, .. } => Some(message),
            _ => None,
        })
    };
    assert_eq!(tiers(&app)[..2], [0, 1]);
    let _ = app.update(up(&app).unwrap().expect("第二個可以往上"));
    app.refresh();
    assert_eq!(tiers(&app)[..2], [0, 0]);
    assert_eq!(app.tracker_list.selected.len(), 2, "選取不變，可以連續移動");
    assert!(up(&app).unwrap().is_none(), "都在最上面");
    let _ = app.update(Message::Trackers(TrackerCommand::MoveTier { up: false }));
    app.refresh();
    assert_eq!(tiers(&app)[..2], [1, 1]);

    // F2：編輯鍵盤所在的那一個。
    let second = app.tracker_keys()[1].clone();
    let _ = app.update(key(Named::F2));
    assert!(matches!(&app.dialog, Some(Dialog::EditTracker { old, .. }) if *old == second));
    let _ = app.update(Message::EditTrackerValue("不是網址".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "格式錯誤：留在對話框");
    let _ = app.update(Message::EditTrackerValue("udp://new.example.org:6969/announce".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    assert!(app.tracker_keys().contains(&"udp://new.example.org:6969/announce".to_string()));
    assert!(!app.tracker_keys().contains(&second));

    // Delete：移除選取的（同 qBittorrent 不另外確認）。
    let before = app.tracker_keys().len();
    let _ = app.update(Message::TrackerPressed(app.tracker_keys()[0].clone()));
    let _ = app.update(key(Named::Delete));
    app.refresh();
    assert_eq!(app.tracker_keys().len(), before - 1);
    assert!(app.tracker_list.selected.is_empty());

    // 新增：空的、格式錯誤的留在對話框；重複的不重複加入。
    let _ = app.update(Message::Trackers(TrackerCommand::Add));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::AddTrackers { .. })), "沒有輸入");
    let existing = app.tracker_keys()[0].clone();
    if let Some(Dialog::AddTrackers { text, .. }) = &mut app.dialog {
        *text = creator::EditorText(iced::widget::text_editor::Content::with_text(&format!(
            "https://add.example.org/announce\n\n{existing}\n"
        )));
    }
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    let keys = app.tracker_keys();
    assert!(keys.contains(&"https://add.example.org/announce".to_string()));
    assert_eq!(keys.iter().filter(|k| **k == existing).count(), 1);
    let t = app.current().unwrap();
    let last = t.trackers.last().unwrap();
    assert_eq!(last.url, "https://add.example.org/announce");
    assert!(t.trackers.iter().rev().skip(1).all(|t| t.tier < last.tier), "排在現有的層級之後");

    // 下載清單：結果接在後面。
    let _ = app.update(Message::Trackers(TrackerCommand::Add));
    let _ = app.update(Message::AddTrackersDownloaded(Ok(
        "udp://x.example.org:1/announce\nudp://y.example.org:2/announce".into(),
    )));
    let Some(Dialog::AddTrackers { text, downloading, .. }) = &app.dialog else { panic!() };
    assert!(!downloading);
    assert_eq!(text.text().lines().filter(|l| !l.is_empty()).count(), 2);
    let _ = app.update(Message::CloseDialog);

    // 停止的 torrent：沒有重新宣告。
    let _ = app.update(Message::Do(Action::Stop));
    app.refresh();
    assert!(!titles(&app).iter().any(|t| t.contains("重新宣告")));
}

#[test]
fn peer_list_menu_ban_copy_and_add() {
    let mut app = app(30);
    // 一個有使用者、可以新增使用者的 torrent。
    let id = app
        .order
        .iter()
        .find(|id| {
            let t = &app.torrents[*id];
            t.seeds_connected + t.leechers_connected >= 3
                && !t.is_private
                && !t.stopped
                && !t.state.is_checking()
                && !t.state.is_queued()
        })
        .cloned()
        .expect("假資料裡要有連線中的 torrent");
    let _ = app.update(Message::RowPressed(id.clone()));
    let _ = app.update(Message::TabSelected(DetailTab::Peers));
    let keys: Vec<String> = app.detail.peers.iter().map(PeerInfo::address).collect();
    assert!(keys.len() >= 3);
    let entries = |app: &App| menu_bar::entries(app, MenuId::Peers);
    let enabled = |list: &[Entry]| list.iter().filter(|e| matches!(e, Entry::Action { message: Some(_), .. })).count();
    assert_eq!(enabled(&entries(&app)), 1, "沒有選取：只能新增使用者");

    // 滑鼠：點一個、Ctrl 加一個、Shift 範圍。
    let _ = app.update(Message::PeerPressed(keys[0].clone()));
    assert_eq!(app.focus, FocusArea::Details);
    app.modifiers = Modifiers::COMMAND;
    let _ = app.update(Message::PeerPressed(keys[2].clone()));
    assert_eq!(app.peer_list.selected.len(), 2);
    app.modifiers = Modifiers::SHIFT;
    let _ = app.update(Message::PeerPressed(keys[0].clone()));
    assert_eq!(app.peer_list.selected.len(), 3, "從 keys[2] 選到 keys[0]");
    app.modifiers = Modifiers::default();
    // 右鍵在已選取的列上：保留多選；在未選取的列上：只選它。
    let _ = app.update(Message::PeerRightPressed(keys[1].clone()));
    assert_eq!(app.peer_list.selected.len(), 3);
    assert_eq!(enabled(&entries(&app)), 3);

    // 鍵盤：↑↓ 移動選取（不會換分頁），Shift 延伸。
    let _ = app.update(Message::PeerPressed(keys[0].clone()));
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.active_tab, DetailTab::Peers);
    assert_eq!(app.peer_list.selected, BTreeSet::from([keys[1].clone()]));
    let _ = app.update(key_with(Key::Named(Named::ArrowDown), Modifiers::SHIFT));
    assert_eq!(app.peer_list.selected.len(), 2);
    // Menu 鍵開啟使用者的選單。
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Peers));
    let _ = app.update(key(Named::Escape));

    // Delete：確認後永久封鎖（加到手動封鎖的清單，列表裡不再出現）。
    let ips: Vec<String> = app
        .detail
        .peers
        .iter()
        .filter(|p| app.peer_list.selected.contains(&p.address()))
        .map(|p| p.ip.clone())
        .collect();
    let _ = app.update(key(Named::Delete));
    assert!(matches!(&app.dialog, Some(Dialog::ConfirmBanPeers { ips: shown }) if *shown == ips));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let banned = app.backend.ip_filter().unwrap().banned;
    assert!(ips.iter().all(|ip| banned.contains(ip)));
    assert!(app.detail.peers.iter().all(|p| !ips.contains(&p.ip)));
    assert!(app.peer_list.selected.is_empty());

    // 新增使用者：格式錯誤時留在對話框。
    let _ = app.update(Message::Peers(PeerCommand::Add));
    assert!(matches!(app.dialog, Some(Dialog::AddPeers { .. })));
    if let Some(Dialog::AddPeers { text, .. }) = &mut app.dialog {
        *text = creator::EditorText(iced::widget::text_editor::Content::with_text("192.0.2.9:6881\n不是位址"));
    }
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::AddPeers { .. })), "有錯誤：不送出");
    if let Some(Dialog::AddPeers { text, .. }) = &mut app.dialog {
        *text =
            creator::EditorText(iced::widget::text_editor::Content::with_text("192.0.2.9:6881\n\n[2001:db8::9]:6881"));
    }
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert!(app.notice.as_deref().is_some_and(|n| n.contains('2')));

    // 換 torrent：選取清掉。
    let _ = app.update(Message::PeerPressed(app.detail.peers[0].address()));
    let other = app.order.iter().find(|x| **x != id).cloned().unwrap();
    let _ = app.update(Message::RowPressed(other));
    assert!(app.peer_list.selected.is_empty());
}

/// 詳細面板看不到時不取資料，再出現時馬上補上。
#[test]
fn hidden_details_are_not_fetched() {
    let mut app = app(20);
    let _ = app.update(Message::TabSelected(DetailTab::Content));
    let ids = app.order.clone();
    app.select_only(ids[0].clone());
    assert!(!app.detail.files.is_empty());
    let _ = app.update(Message::ToggleDetails);
    app.select_only(ids[1].clone());
    assert!(app.detail.files.is_empty() && app.detail.id.as_ref() == Some(&ids[1]));
    let _ = app.update(Message::ToggleDetails);
    assert!(!app.detail.files.is_empty());
}

/// 只在有關的資料變了才重算數量與順序；結果要和每次都重算一樣。
#[test]
fn skipping_unrelated_changes_keeps_the_list_right() {
    let mut app = app(150);
    for status in [StatusFilter::All, StatusFilter::Active, StatusFilter::Downloading] {
        app.filter.status = status;
        for column in Column::ALL {
            app.sort.column = column;
            app.rebuild_order();
            for _ in 0..3 {
                app.refresh();
                let shown = (app.order.clone(), app.counts.clone());
                app.recount();
                app.rebuild_order();
                assert_eq!(shown.1, app.counts, "{column:?}");
                assert_eq!(shown.0, app.order, "{column:?}");
            }
        }
    }
}

/// 量測每秒更新一次的成本（不是檢查對錯，平常不跑）：
/// `cargo test --release tick_cost -- --ignored --nocapture`
#[test]
#[ignore = "只是量測"]
fn tick_cost() {
    let mut app = app(5000);
    let mut time = |what: &str, f: &mut dyn FnMut(&mut App)| {
        let started = Instant::now();
        for _ in 0..50 {
            f(&mut app);
        }
        println!("{what}：{:?}", started.elapsed() / 50);
    };
    time("側欄數量", &mut |a| a.recount());
    time("篩選與排序", &mut |a| a.rebuild_order());
    time("整個更新（含假資料後端）", &mut |a| a.refresh());
    time("畫面", &mut |a| drop(a.view(window::Id::unique())));
}
