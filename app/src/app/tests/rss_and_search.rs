// qbt-rs — 主程式的測試：RSS 與搜尋
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

// ───────────────────────────── RSS 分頁 ─────────────────────────────

#[test]
fn alt_numbers_switch_pages_only_when_the_rss_reader_is_on() {
    let mut app = app(10);
    assert!(app.rss.settings.show_widget, "mock 模式的範例資料開啟了 RSS 閱讀器");
    let _ = app.update(alt("3"));
    assert_eq!(app.page, Page::Rss);
    let _ = app.update(alt("1"));
    assert_eq!(app.page, Page::Transfers);
    let _ = app.update(Message::Rss(RssMessage::ToggleWidget));
    let _ = app.update(alt("3"));
    assert_eq!(app.page, Page::Transfers, "RSS 閱讀器關閉時沒有 RSS 分頁");
}

#[test]
fn rss_keyboard_moves_through_articles_and_feeds() {
    let mut app = app(10);
    let _ = app.update(alt("3"));
    let unread = app.rss.unread_count();
    assert_eq!(app.rss_page.selection, RssSelection::Unread);
    let _ = app.update(key(Named::ArrowDown));
    let first = app.rss_page.article.clone().expect("選了第一篇");
    let _ = app.update(key(Named::ArrowDown));
    assert_ne!(app.rss_page.article.as_ref(), Some(&first));
    assert_eq!(app.rss.unread_count(), unread - 1, "離開的文章標為已讀");

    // F6 換到 feed 列表，上下鍵換選取的項目。
    let _ = app.update(key(Named::F6));
    assert!(app.rss_page.focus_feeds);
    let _ = app.update(key(Named::Home));
    assert_eq!(app.rss_page.selection, RssSelection::All);
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::ArrowDown));
    let first_item = app.rss.session.tree_order()[0].0.clone();
    assert_eq!(app.rss_page.selection, RssSelection::Item(first_item));
}

#[test]
fn rss_new_feed_rename_and_delete() {
    let mut app = app(10);
    let _ = app.update(alt("3"));
    let _ = app.update(Message::Rss(RssMessage::NewFeed));
    assert!(matches!(app.dialog, Some(Dialog::Prompt { kind: PromptKind::RssNewFeed, .. })));
    let _ = app.update(Message::DialogValue("https://new.example/rss".into()));
    let _ = app.update(key(Named::Enter));
    assert!(app.dialog.is_none());
    assert_eq!(app.rss_page.selection, RssSelection::Item("https://new.example/rss".into()));

    // 同一個網址不能訂閱兩次：對話框留著，顯示錯誤。
    let _ = app.update(Message::Rss(RssMessage::NewFeed));
    let _ = app.update(Message::DialogValue("https://new.example/rss".into()));
    let _ = app.update(key(Named::Enter));
    assert!(app.dialog.is_some());
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("已經訂閱過")));
    let _ = app.update(key(Named::Escape));

    let _ = app.update(key(Named::F6)); // 焦點到 feed 列表，F2／Delete 作用在選取的 feed
    let _ = app.update(key(Named::F2));
    let _ = app.update(Message::DialogValue("新訂閱".into()));
    let _ = app.update(key(Named::Enter));
    assert_eq!(app.rss_page.selection, RssSelection::Item("新訂閱".into()));

    let _ = app.update(key(Named::Delete));
    assert!(matches!(app.dialog, Some(Dialog::ConfirmRssRemove { .. })), "刪除前確認");
    let _ = app.update(key(Named::Enter));
    assert!(app.rss.session.node("新訂閱").is_none());
    assert_eq!(app.rss_page.selection, RssSelection::Unread);
}

#[test]
fn rss_context_menus_open_from_the_keyboard() {
    let mut app = app(10);
    let _ = app.update(alt("3"));
    // 文章列表有焦點、還沒選文章：Menu 鍵沒有作用。
    let _ = app.update(key(Named::ContextMenu));
    assert!(app.menu.is_none());
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::ContextMenu));
    // 先查列表的位置（單元測試不會執行 Task，直接送回查到的結果）。
    assert!(app.menu.is_none());
    let _ = app.update(Message::Rss(RssMessage::ListLocated(false, None)));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::RssArticle));
    let _ = app.update(key(Named::Escape));

    // feed 列表：走到「新增訂閱…」按 Enter，開啟新增訂閱對話框。
    let _ = app.update(key(Named::F6));
    let _ = app.update(key_with(Key::Named(Named::F10), Modifiers::SHIFT));
    let _ = app.update(Message::Rss(RssMessage::ListLocated(true, None)));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::RssFeed));
    let list = menu_bar::entries(&app, MenuId::RssFeed);
    let target = list.iter().position(|e| matches!(e, menu_bar::Entry::Action { title: "新增訂閱…", .. })).unwrap();
    for _ in 0..list.len() {
        if app.menu.unwrap().highlight == Some(target) {
            break;
        }
        let _ = app.update(key(Named::ArrowDown));
    }
    let _ = app.update(key(Named::Enter));
    assert!(matches!(app.dialog, Some(Dialog::Prompt { kind: PromptKind::RssNewFeed, .. })));
}

fn editor(app: &App) -> &RuleEditor {
    match &app.dialog {
        Some(Dialog::RssDownloader(e)) => e,
        other => panic!("RSS 下載器應該開著，實際是 {other:?}"),
    }
}

fn rule_msg(m: RuleMessage) -> Message {
    Message::RuleEditor(m)
}

#[test]
fn rule_editor_adds_edits_and_saves_on_close() {
    let mut app = app(10);
    app.rss.set_rules(Vec::new()).unwrap(); // 拿掉範例規則
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    assert!(editor(&app).rules.is_empty());

    // 新增規則：名稱不能重複。
    let _ = app.update(rule_msg(RuleMessage::Add));
    let _ = app.update(rule_msg(RuleMessage::InlineValue("電影".into())));
    let _ = app.update(key(Named::Enter));
    assert_eq!(editor(&app).current().map(|r| r.name.as_str()), Some("電影"));
    assert_eq!(app.rss.rules.len(), 1, "新增後馬上存檔");
    let _ = app.update(rule_msg(RuleMessage::Add));
    let _ = app.update(rule_msg(RuleMessage::InlineValue("電影".into())));
    let _ = app.update(rule_msg(RuleMessage::InlineSubmit));
    assert!(editor(&app).inline_error.is_some(), "同名");
    let _ = app.update(key(Named::Escape));
    assert!(editor(&app).inline.is_none(), "Esc 先關掉輸入列");

    // 編輯：預覽即時更新，關閉時才存檔。
    let films = "https://films.example/atom".to_string();
    let _ = app.update(rule_msg(RuleMessage::MustContain("sintel".into())));
    let _ = app.update(rule_msg(RuleMessage::ToggleFeed(films.clone(), true)));
    assert_eq!(editor(&app).preview, vec![("開放電影".to_string(), vec!["Sintel.2010.1080p".to_string()])]);
    assert!(app.rss.rules[0].must_contain.is_empty(), "還沒存檔");
    let _ = app.update(rule_msg(RuleMessage::MustContain("(".into())));
    let _ = app.update(rule_msg(RuleMessage::UseRegex(true)));
    assert!(editor(&app).preview.is_empty(), "無效的正規表示式不符合任何文章");
    let _ = app.update(rule_msg(RuleMessage::UseRegex(false)));
    let _ = app.update(rule_msg(RuleMessage::MustContain("sintel".into())));
    let _ = app.update(rule_msg(RuleMessage::IgnoreDays("abc".into())));
    assert_eq!(editor(&app).current().unwrap().ignore_days, 0, "不是數字時不改");

    // 開啟自動下載後關閉對話框：存檔並馬上套用到未讀文章。
    app.rss.settings.auto_download = true;
    let unread = app.rss.unread_count();
    let _ = app.update(key(Named::Escape));
    assert!(app.dialog.is_none());
    assert_eq!(app.rss.rules[0].must_contain, "sintel");
    assert_eq!(app.rss.rules[0].feed_urls, vec![films]);
    assert_eq!(app.rss.unread_count(), unread - 1, "符合的文章被下載並標為已讀");
}

#[test]
fn rule_editor_clone_rename_delete_and_keyboard() {
    let mut app = app(10);
    let mut rule = crate::rss::rule::Rule::new("A");
    rule.previously_matched = vec!["1x1".into()];
    rule.last_match = Some(1);
    app.rss.set_rules(vec![rule]).unwrap();
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    assert_eq!(editor(&app).selected, Some(0), "開啟時選第一條");

    let _ = app.update(rule_msg(RuleMessage::Clone));
    let _ = app.update(rule_msg(RuleMessage::InlineValue("B".into())));
    let _ = app.update(rule_msg(RuleMessage::InlineSubmit));
    let clone = editor(&app).current().unwrap().clone();
    assert_eq!(clone.name, "B");
    assert!(
        !clone.enabled && clone.previously_matched.is_empty() && clone.last_match.is_none(),
        "複製的規則停用並清掉紀錄"
    );

    let _ = app.update(key(Named::ArrowUp));
    assert_eq!(editor(&app).current().unwrap().name, "A");
    let _ = app.update(key(Named::F2));
    let _ = app.update(rule_msg(RuleMessage::InlineValue("C".into())));
    let _ = app.update(key(Named::Enter));
    assert_eq!(editor(&app).rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["B", "C"], "依名稱排序");

    let _ = app.update(rule_msg(RuleMessage::ClearEpisodes));
    let _ = app.update(key(Named::Enter));
    assert!(editor(&app).current().unwrap().previously_matched.is_empty());

    let _ = app.update(rule_msg(RuleMessage::Delete));
    assert_eq!(editor(&app).inline, Some(RuleInline::ConfirmDelete));
    let _ = app.update(key(Named::Enter));
    assert_eq!(editor(&app).rules.len(), 1);
    let _ = app.update(Message::CloseDialog);
    assert_eq!(app.rss.rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["B"]);
}

#[test]
fn rule_editor_is_usable_from_the_keyboard() {
    let mut app = app(10);
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    let first = editor(&app).current().unwrap().clone();
    // 空白鍵：切換規則的啟用。
    let _ = app.update(key(Named::Space));
    assert_eq!(editor(&app).current().unwrap().enabled, !first.enabled);
    // → 換到 feed 清單，空白鍵勾選游標所在的 feed。
    let _ = app.update(key(Named::ArrowRight));
    assert!(editor(&app).focus_feeds);
    let feeds = editor_feeds(&app.rss);
    let _ = app.update(key(Named::ArrowDown));
    let url = feeds[1].1.clone();
    let had = editor(&app).current().unwrap().feed_urls.contains(&url);
    let _ = app.update(key(Named::Space));
    assert_eq!(editor(&app).current().unwrap().feed_urls.contains(&url), !had);
    // ← 回到規則清單；Ctrl+N 新增、Delete 刪除。
    let _ = app.update(key(Named::ArrowLeft));
    assert!(!editor(&app).focus_feeds);
    let _ = app.update(key_with(Key::Character("n".into()), Modifiers::COMMAND));
    assert!(matches!(editor(&app).inline, Some(RuleInline::New(_))));
    let _ = app.update(key(Named::Escape));
    let _ = app.update(key(Named::Delete));
    assert_eq!(editor(&app).inline, Some(RuleInline::ConfirmDelete));
}

// ───────────────────────────── 搜尋分頁 ─────────────────────────────

fn search_msg(m: SearchMessage) -> Message {
    Message::Search(m)
}

#[test]
fn search_page_switching_and_results_keyboard() {
    let mut app = app(10);
    assert!(app.search_widget, "mock 模式開啟搜尋分頁");
    let _ = app.update(alt("2"));
    assert_eq!(app.page, Page::Search);
    let job = app.search_page.current().unwrap();
    let visible = job.visible();
    assert_eq!(visible.len(), 4, "範例的四筆名稱都包含「ubuntu」與「26.10」（Kubuntu 也包含 ubuntu）");

    // 上下鍵選結果，Enter 下載（磁力連結直接開新增對話框）。
    let _ = app.update(key(Named::End));
    let last = app.search_page.current().unwrap().selected.unwrap();
    assert_eq!(Some(&last), visible.last());
    let _ = app.update(key(Named::Home));
    let first = app.search_page.current().unwrap().selected.unwrap();
    let _ = app.update(key(Named::Enter));
    match &app.dialog {
        Some(Dialog::AddLink(form)) => {
            assert_eq!(form.source, app.search_page.current().unwrap().results[first].file_url)
        }
        other => panic!("應該開啟新增連結對話框，實際是 {other:?}"),
    }
    let _ = app.update(key(Named::Escape));

    // 排序：點同一欄切換方向；篩選：取消「只看名稱」後全部顯示。
    let _ = app.update(search_msg(SearchMessage::SortBy(SearchColumn::Seeders)));
    assert_eq!(app.search_page.current().unwrap().sort, (SearchColumn::Seeders, false));
    let _ = app.update(search_msg(SearchMessage::NamesOnly(false)));
    let _ = app.update(search_msg(SearchMessage::MinSeeds("500".into())));
    assert_eq!(app.search_page.current().unwrap().visible().len(), 2);

    // Ctrl+W 關閉分頁。
    let _ = app.update(key_with(Key::Character("w".into()), Modifiers::COMMAND));
    assert!(app.search_page.jobs.is_empty());
}

#[test]
fn search_reports_why_it_cannot_start() {
    let mut app = app(10);
    let _ = app.update(alt("2"));
    let _ = app.update(search_msg(SearchMessage::QueryChanged("  ".into())));
    let _ = app.update(search_msg(SearchMessage::Start));
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("關鍵字")), "沒有關鍵字");
    let _ = app.update(search_msg(SearchMessage::QueryChanged("debian".into())));
    let _ = app.update(search_msg(SearchMessage::Start));
    assert!(app.notice.is_some(), "假資料模式不能搜尋：說明原因");
    assert_eq!(app.search_page.jobs.len(), 1, "沒有開新的分頁");

    // 來源對話框：鍵盤移動、停用、移除；內建的不能移除。
    let _ = app.update(search_msg(SearchMessage::OpenSources));
    let message = |app: &App| match &app.dialog {
        Some(Dialog::SearchSources(d)) => d.message.clone(),
        other => panic!("應該是來源對話框，實際是 {other:?}"),
    };
    assert_eq!(message(&app), None);
    let count = app.search_engine.sources.len();
    assert!(app.search_engine.sources[0].built_in);
    let _ = app.update(key(Named::Space));
    assert!(!app.search_engine.sources[0].enabled);
    let _ = app.update(key(Named::Delete));
    assert!(matches!(message(&app), Some(Err(e)) if e.contains("內建")));
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::Delete));
    assert_eq!(app.search_engine.sources.len(), count - 1);
    assert!(matches!(message(&app), Some(Ok(m)) if m.contains("範例搜尋引擎")));

    // 匯入設定檔：寫錯時說明原因，欄位的內容留著；成功後清空。
    let import = |app: &mut App, text: &str| {
        let _ = app.update(search_msg(SearchMessage::ImportFetched(Ok(text.into()))));
    };
    let _ = app.update(search_msg(SearchMessage::ImportPath("a.json".into())));
    import(&mut app, "{}");
    assert!(matches!(message(&app), Some(Err(e)) if e.contains("format")));
    import(&mut app, include_str!("../../../assets/search/internet-archive.json"));
    assert!(matches!(message(&app), Some(Err(e)) if e.contains("內建")));
    let other = include_str!("../../../assets/search/internet-archive.json").replace("internet-archive", "other");
    import(&mut app, &other);
    assert!(matches!(&app.dialog, Some(Dialog::SearchSources(d)) if d.import.is_empty()));
    assert!(app.search_engine.get("other").is_some());

    // 加入 Torznab：沒有取名時用伺服器的名稱。
    let _ = app.update(search_msg(SearchMessage::SourceUrl("http://localhost:9696/1".into())));
    let server = crate::search::Torznab {
        url: "http://localhost:9696/1".into(),
        api_key: "k".into(),
        categories: vec!["movies".into()],
    };
    let _ = app.update(search_msg(SearchMessage::TorznabChecked(Ok((server, "Prowlarr".into())))));
    assert!(matches!(message(&app), Some(Ok(m)) if m.contains("Prowlarr")));
    assert!(matches!(&app.dialog, Some(Dialog::SearchSources(d)) if d.url.is_empty() && d.busy.is_none()));
    let _ = app.update(search_msg(SearchMessage::TorznabChecked(Err("連不上".into()))));
    assert_eq!(message(&app), Some(Err("連不上".into())));
    let _ = app.update(key(Named::Escape));
    let _ = app.update(search_msg(SearchMessage::ToggleWidget));
    assert_eq!(app.page, Page::Transfers, "關閉搜尋分頁時回到傳輸");
}

#[test]
fn rss_article_download_opens_the_add_dialog() {
    let mut app = app(10);
    let _ = app.update(alt("3"));
    let _ = app.update(key(Named::ArrowDown));
    let (feed, article) = app.rss_current_article().map(|(f, a)| (f.uid.clone(), a.torrent_url.clone())).unwrap();
    assert!(!feed.is_empty());
    let _ = app.update(key(Named::Enter));
    match &app.dialog {
        Some(Dialog::AddLink(form)) => assert_eq!(form.source, article),
        other => panic!("應該開啟新增連結對話框，實際是 {other:?}"),
    }
}

#[test]
fn rss_settings_are_validated_and_applied() {
    let mut app = app(10);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let change = |c| Message::Rss(RssMessage::Setting(c));
    let _ = app.update(change(RssSettingChange::RefreshInterval("0".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "0 分鐘不行");
    let _ = app.update(change(RssSettingChange::RefreshInterval("15".into())));
    let _ = app.update(change(RssSettingChange::MaxArticles("1".into())));
    let _ = app.update(change(RssSettingChange::ProcessingEnabled(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.rss.settings.refresh_interval_min, 15);
    assert!(app.rss.settings.processing_enabled);
    assert!(app.rss.session.feeds().all(|(_, f)| f.articles.len() <= 1), "超過上限的舊文章移除");
}

#[test]
fn rule_editor_multi_select_export_and_import() {
    let mut app = app(5);
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    let rss = &app.rss;
    if let Some(Dialog::RssDownloader(editor)) = &mut app.dialog {
        editor.rules = ["甲", "乙", "丙"].iter().map(|n| crate::rss::rule::Rule::new(*n)).collect();
        editor.rules.sort_by(|a, b| a.name.cmp(&b.name));
        editor.marked.clear();
        editor.selected = Some(0);
        let _ = rss;
    }
    let editor = |app: &App| match &app.dialog {
        Some(Dialog::RssDownloader(e)) => (**e).clone(),
        _ => panic!("rule editor closed"),
    };
    let _ = app.update(Message::RuleEditor(RuleMessage::StepExtend(true)));
    assert_eq!(editor(&app).selection(), vec![0, 1]);
    let _ = app.update(Message::RuleEditor(RuleMessage::ToggleMark(2)));
    assert_eq!(editor(&app).selection(), vec![0, 1, 2]);
    // 多選時不能改內容。
    let _ = app.update(Message::RuleEditor(RuleMessage::MustContain("x".into())));
    assert!(editor(&app).rules.iter().all(|r| r.must_contain.is_empty()));

    // 匯出選取的三條，刪掉兩條，再匯入回來。
    let file = std::env::temp_dir().join(format!("qbt-rs-rules-{}.json", std::process::id()));
    let _ = app.update(Message::RuleEditor(RuleMessage::IoPath(file.display().to_string())));
    let _ = app.update(Message::RuleEditor(RuleMessage::Export));
    assert!(matches!(&editor(&app).io_message, Some(Ok(m)) if m.contains("3 條")), "{:?}", editor(&app).io_message);
    let _ = app.update(Message::RuleEditor(RuleMessage::Select(0)));
    let _ = app.update(Message::RuleEditor(RuleMessage::StepExtend(true)));
    let _ = app.update(Message::RuleEditor(RuleMessage::Delete));
    let _ = app.update(Message::RuleEditor(RuleMessage::InlineSubmit));
    assert_eq!(editor(&app).rules.len(), 1);
    let _ = app.update(Message::RuleEditor(RuleMessage::Import));
    assert_eq!(editor(&app).rules.len(), 3, "{:?}", editor(&app).io_message);
    let _ = std::fs::remove_file(&file);
}

#[test]
fn rss_feed_options_dialog() {
    let mut app = app(5);
    let (path, uid) = app.rss.session.feeds().next().map(|(p, f)| (p.to_string(), f.uid.clone())).unwrap();
    app.rss_page.selection = RssSelection::Item(path);
    let _ = app.update(Message::Rss(RssMessage::FeedOptions));
    assert!(matches!(app.dialog, Some(Dialog::RssFeedOptions { .. })));
    let _ = app.update(Message::RssFeedOptionsInterval("abc".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("整數")), "{:?}", app.notice);
    let _ = app.update(Message::Rss(RssMessage::FeedOptions));
    let _ = app.update(Message::RssFeedOptionsInterval("900".into()));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.rss.session.feed(&uid).unwrap().refresh_interval, 900);
}

#[test]
fn search_tabs_and_history_survive_restart() {
    let dir = std::env::temp_dir().join(format!("qbt-rs-search-state-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = app(3);
    assert!(!app.search_page.jobs.is_empty(), "mock 有範例分頁");
    app.search_data_dir = Some(dir.clone());
    let settings =
        crate::search::storage::SearchSettings { store_tabs: true, store_results: true, ..Default::default() };
    app.search_history = vec!["ubuntu".into()];
    app.apply_search_settings(settings).unwrap();
    let pattern = app.search_page.jobs[0].pattern.clone();
    let count = app.search_page.jobs[0].results.len();

    let mut fresh = self::app(3);
    fresh.search_page.jobs.clear();
    fresh.search_data_dir = Some(dir.clone());
    fresh.load_search_state();
    assert_eq!(fresh.search_history, vec!["ubuntu".to_string()]);
    assert_eq!(fresh.search_page.jobs.len(), app.search_page.jobs.len());
    assert_eq!(fresh.search_page.jobs[0].pattern, pattern);
    assert_eq!(fresh.search_page.jobs[0].results.len(), count);
    assert_eq!(fresh.search_page.jobs[0].status, JobStatus::Finished);

    // 關掉「記住分頁」：檔案刪掉，下次不恢復。
    app.apply_search_settings(crate::search::storage::SearchSettings::default()).unwrap();
    let mut again = self::app(3);
    again.search_page.jobs.clear();
    again.search_data_dir = Some(dir.clone());
    again.load_search_state();
    assert!(again.search_page.jobs.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn search_dropdowns_by_keyboard_and_history_pick() {
    let mut app = app(3);
    let before = app.search_page.category.clone();
    let _ = app.update(Message::Search(SearchMessage::CycleCategory(true)));
    assert_ne!(app.search_page.category, before);
    let _ = app.update(Message::Search(SearchMessage::CycleCategory(false)));
    // 空字串與 "all" 都是「所有分類」。
    assert!(matches!(app.search_page.category.as_str(), "" | "all"), "{:?} {before:?}", app.search_page.category);
    let sources = app.search_page.sources.clone();
    let _ = app.update(Message::Search(SearchMessage::CycleSources(true)));
    assert_ne!(app.search_page.sources, sources);
    let _ = app.update(Message::Search(SearchMessage::History("big buck bunny".into())));
    assert_eq!(app.search_page.query, "big buck bunny");
}
