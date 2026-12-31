// qbt-rs — 主程式的測試：新增、分類、標籤、分享限制等對話框
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::PreviewFile;

/// 執行 `preview` 的 future（假資料後端馬上就有結果），模擬 Task::perform 回來的訊息。
fn load_preview(app: &mut App) -> u64 {
    let _ = app.update(Message::AddLoadFiles);
    let (request, source) = match &app.dialog {
        Some(Dialog::AddLink(form)) => {
            assert_eq!(form.preview, PreviewState::Loading);
            (form.preview_request, AddSource::Url(form.source.clone()))
        }
        other => panic!("要是新增連結對話框：{other:?}"),
    };
    let result = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(app.backend.preview(source));
    let _ = app.update(Message::AddPreviewLoaded(request, result));
    request
}

#[test]
fn choose_files_before_adding() {
    let mut app = app(10);
    let _ = app.update(key_with(Key::Character("o".into()), Modifiers::COMMAND | Modifiers::SHIFT));
    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=影集".into()));
    load_preview(&mut app);
    let Some(Dialog::AddLink(AddForm { preview: PreviewState::Ready { preview, selected }, .. })) = app.dialog.clone()
    else {
        panic!("要讀到檔案清單");
    };
    assert_eq!(selected.len(), preview.files.len(), "預設全部勾選");

    // 不要花絮和海報（編號 4、5）。
    let _ = app.update(Message::AddToggleFile(4));
    let _ = app.update(Message::AddToggleFile(5));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "新增成功後關閉對話框：{:?}", app.notice);
    let added = app.torrents.values().find(|t| t.name == "影集").expect("要加進清單").id.clone();
    let files = app.backend.files(&added);
    assert_eq!(files.len(), preview.files.len());
    for f in &files {
        let expected = if f.index == 4 || f.index == 5 { DownloadPriority::Ignored } else { DownloadPriority::Normal };
        assert_eq!(f.priority, expected, "{}", f.path);
    }
}

#[test]
fn sort_the_files_to_add() {
    let mut app = app(10);
    let _ = app.update(key_with(Key::Character("o".into()), Modifiers::COMMAND | Modifiers::SHIFT));
    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=影集".into()));
    let _ = app.update(Message::AddLoadFiles);
    let file = |index, path: &str, size| PreviewFile { index, path: path.into(), size };
    let preview = TorrentPreview {
        name: "影集".into(),
        files: vec![file(0, "EP10.mkv", 30), file(1, "EP2.mkv", 20), file(2, "Bonus/Menu.mkv", 50)],
    };
    let request = app.add_form().unwrap().preview_request;
    let _ = app.update(Message::AddPreviewLoaded(request, Ok(preview)));
    // 檔案編號，依顯示的順序；以及勾選的。
    let shown = |app: &mut App| match &app.add_form().unwrap().preview {
        PreviewState::Ready { preview, selected } => {
            (preview.files.iter().map(|f| f.index).collect::<Vec<_>>(), selected.iter().copied().collect::<Vec<_>>())
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(shown(&mut app).0, [2, 1, 0], "預設依名稱，EP2 在 EP10 前面");
    let _ = app.update(Message::AddToggleFile(1));
    let _ = app.update(Message::AddSortFiles(FileColumn::Size));
    assert_eq!(shown(&mut app), (vec![1, 0, 2], vec![0, 2]), "排序不影響勾選的檔案");
    let _ = app.update(Message::AddSortFiles(FileColumn::Size));
    assert_eq!(shown(&mut app), (vec![2, 0, 1], vec![0, 2]));
    assert_eq!(app.file_sort, FileSort::default(), "「內容」分頁有自己的排序");
}

#[test]
fn stale_previews_and_empty_selection() {
    let mut app = app(10);
    let _ = app.update(key_with(Key::Character("o".into()), Modifiers::COMMAND | Modifiers::SHIFT));
    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=甲".into()));
    let _ = app.update(Message::AddLoadFiles);
    let old = match &app.dialog {
        Some(Dialog::AddLink(form)) => form.preview_request,
        _ => unreachable!(),
    };
    // 讀取中改了來源：舊的結果回來時要丟掉。
    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:def&dn=乙".into()));
    let stale = TorrentPreview { name: "甲".into(), files: vec![] };
    let _ = app.update(Message::AddPreviewLoaded(old, Ok(stale)));
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(form)) if form.preview == PreviewState::NotLoaded));

    // 全不選再按新增：說明原因、保留對話框。
    load_preview(&mut app);
    let _ = app.update(Message::AddSelectAll(false));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some());
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("請")), "{:?}", app.notice);
    // 全選回來就能新增，而且是「全部下載」（不帶 only_files）。
    let _ = app.update(Message::AddSelectAll(true));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
}

#[test]
fn delete_asks_before_removing() {
    let mut app = app(60);
    let id = app.order[4].clone();
    let _ = app.update(Message::RowPressed(id.clone()));

    let _ = app.update(key(Named::Delete));
    assert_eq!(app.dialog, Some(Dialog::ConfirmRemove { ids: vec![id.clone()], delete_files: false }));
    assert!(app.torrents.contains_key(&id), "確認前不能刪除");

    // Esc 取消。
    let _ = app.update(key(Named::Escape));
    assert!(app.dialog.is_none());
    assert!(app.torrents.contains_key(&id));

    // Shift+Delete 預設勾選「同時刪除檔案」。
    let _ = app.update(key_with(Key::Named(Named::Delete), Modifiers::SHIFT));
    assert_eq!(app.dialog, Some(Dialog::ConfirmRemove { ids: vec![id.clone()], delete_files: true }));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert!(!app.torrents.contains_key(&id));
    assert!(app.selection.is_empty());
    assert_eq!(app.order.len(), 59);
    assert_eq!(app.counts.total, 59);
}

#[test]
fn add_link_dialog_reports_errors_without_losing_input() {
    let mut app = app(10);
    let _ = app.update(key_with(Key::Character("o".into()), Modifiers::COMMAND | Modifiers::SHIFT));
    assert!(matches!(app.dialog, Some(Dialog::AddLink(_))));

    let _ = app.update(Message::DialogSource("不是連結".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(form)) if form.source == "不是連結"), "失敗時要保留輸入");
    let notice = app.notice.clone().expect("要顯示錯誤訊息");
    assert!(notice.contains("請"), "訊息要說明怎麼處理：{notice}");

    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:abc&dn=新的+torrent".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.torrents.len(), 11);
    assert!(app.torrents.values().any(|t| t.name == "新的 torrent"));
}

#[test]
fn prompt_dialogs() {
    let mut app = app(60);
    let id = app.order[0].clone();
    let _ = app.update(Message::RowPressed(id.clone()));

    let _ = app.update(key(Named::F2));
    assert!(matches!(&app.dialog, Some(Dialog::Prompt { kind: PromptKind::Rename, .. })));
    let _ = app.update(Message::DialogValue("改過的名字".into()));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.torrents[&id].name, "改過的名字");

    let _ = app.update(Message::Do(Action::NewCategory));
    let _ = app.update(Message::DialogValue("測試分類".into()));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.torrents[&id].category, "測試分類");
    assert!(app.counts.categories.iter().any(|(c, n)| c == "測試分類" && *n == 1));

    let _ = app.update(Message::Do(Action::AddTag));
    let _ = app.update(Message::DialogValue("甲， 乙,丙".into()));
    let _ = app.update(Message::DialogSubmit);
    for tag in ["甲", "乙", "丙"] {
        assert!(app.torrents[&id].tags.contains(tag));
    }

    let _ = app.update(Message::Do(Action::LimitDownload));
    let _ = app.update(Message::DialogValue("abc".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some() && app.notice.is_some(), "不是數字時要提示並保留對話框");
    let _ = app.update(Message::DialogValue("512".into()));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.torrents[&id].download_limit, 512 * 1024);
}

#[test]
fn creator_dialog_from_tools_menu_and_seeding_after_create() {
    let mut app = app(10);
    let _ = app.update(Message::Creator(CreatorMessage::Open));
    assert!(matches!(app.dialog, Some(Dialog::Creator(_))));
    // 存檔位置跟著來源走，直到使用者自己改。
    let _ = app.update(Message::Creator(CreatorMessage::Path(crate::platform::abs("/data/作品"))));
    let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
    assert_eq!(form.output, crate::platform::abs("/data/作品.torrent"));
    let _ = app.update(Message::Creator(CreatorMessage::Output(crate::platform::abs("/tmp/x.torrent"))));
    let _ = app.update(Message::Creator(CreatorMessage::Path(crate::platform::abs("/data/別的"))));
    let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
    assert_eq!(form.output, crate::platform::abs("/tmp/x.torrent"));
    // 找不到來源：顯示怎麼處理，不開始製作。
    let _ = app.update(Message::Creator(CreatorMessage::Create));
    let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
    assert!(form.job.is_none());
    assert!(matches!(&form.message, Some(Err(e)) if e.contains("找不到")), "{:?}", form.message);

    // 完成後立刻做種：加進 torrent 清單；勾了「不套用分享限制」的三項都是「不限制」。
    let _ = app.update(Message::Creator(CreatorMessage::IgnoreShareLimits(true)));
    let before = app.order.len();
    let created = crate::app::creator::Created {
        output: crate::platform::abs("/tmp/作品.torrent").into(),
        save_path: crate::platform::abs("/data").into(),
        piece_count: 3,
        format: librqbit::torrent_creator::TorrentFormat::Hybrid,
    };
    let _ = app.update(Message::Creator(CreatorMessage::Done(Ok(created))));
    let Some(Dialog::Creator(form)) = &app.dialog else { panic!() };
    assert!(matches!(&form.message, Some(Ok(m)) if m.contains("3 個 piece")));
    app.refresh();
    assert_eq!(app.order.len(), before + 1);
    let added = app.torrents.values().find(|t| t.name == "作品").expect("新加的 torrent");
    use crate::model::share_limits::Limit;
    assert_eq!(
        (added.share_limits.ratio, added.share_limits.seeding_minutes, added.share_limits.inactive_minutes),
        (Limit::Unlimited, Limit::Unlimited, Limit::Unlimited)
    );
}

#[test]
fn share_limits_dialog_and_super_seeding_menu() {
    use crate::model::share_limits::{Limit, ShareLimitAction};
    use crate::ui::menu_bar::{entries, Entry};
    let mut app = app(30);
    let find = |app: &App, title: &str| {
        entries(app, MenuId::Torrent).into_iter().find_map(|e| match e {
            Entry::Action { title: t, checked, message, .. } if t == title => Some((checked, message)),
            _ => None,
        })
    };
    // 超級做種模式：只有選取的全部都下載完才顯示（同 qBittorrent）。
    let todo = app.order.iter().find(|id| app.torrents[*id].progress < 1.0).unwrap().clone();
    let _ = app.update(Message::RowPressed(todo));
    assert!(find(&app, "超級做種模式").is_none());
    let done = app
        .order
        .iter()
        .find(|id| app.torrents[*id].progress >= 1.0 && app.torrents[*id].has_metadata)
        .unwrap()
        .clone();
    let _ = app.update(Message::RowPressed(done.clone()));
    let (checked, message) = find(&app, "超級做種模式").expect("下載完的要有這一項");
    assert_eq!(checked, Some(false));
    let _ = app.update(message.unwrap());
    app.refresh();
    assert!(app.torrents[&done].super_seeding);

    // 分享限制：輸入數值就改成「設定為」；數值不對時對話框留著。
    let (_, message) = find(&app, "分享限制…").unwrap();
    let _ = app.update(message.unwrap());
    assert!(matches!(app.dialog, Some(Dialog::ShareLimits { .. })));
    let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "abc".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::ShareLimits { .. })), "數值不對時保留對話框");
    let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "3.5".into()));
    let _ = app.update(Message::ShareLimitAction(ShareLimitAction::EnableSuperSeeding));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    let t = &app.torrents[&done];
    assert_eq!(t.share_limits.ratio, Limit::Set(3.5));
    assert_eq!(t.share_limits.action, ShareLimitAction::EnableSuperSeeding);
    assert_eq!(t.ratio_limit, Some(3.5), "分享率上限欄顯示生效的值");

    // 設定頁的做種限制：送出後全域設定改變。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::ShareLimitValue(ShareLimitKind::SeedingTime, "90".into()));
    let _ = app.update(Message::Settings(SettingsMessage::UploadSlots(true, "-1".into())));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.backend.global_share_limits().unwrap().seeding_minutes, Limit::Set(90));
    assert_eq!(app.backend.upload_slots(), Some(crate::backend::UploadSlots { global: Some(20), per_torrent: None }));
}

#[test]
fn tag_menu_follows_qbittorrent() {
    use crate::ui::menu_bar::{entries, Entry};
    let mut app = app(60);
    let actions = |app: &App| -> Vec<(String, bool)> {
        entries(app, MenuId::Tag)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Action { title, message, .. } => Some((title.to_string(), message.is_some())),
                _ => None,
            })
            .collect()
    };
    let titles = |app: &App| actions(app).into_iter().map(|(t, _)| t).collect::<Vec<_>>();

    // 「全部」不是真的標籤：沒有「移除標籤」。
    let _ = app.update(Message::TagSelected(None));
    assert_eq!(
        titles(&app),
        ["新增標籤…", "移除未使用的標籤", "開始 torrent", "強制開始 torrent", "停止 torrent", "移除 torrent…"]
    );
    let tag = app.counts.tags.iter().find(|(_, n)| *n > 0).unwrap().0.clone();
    let _ = app.update(Message::TagSelected(Some(tag.clone())));
    assert!(titles(&app).contains(&"移除標籤".to_string()));
    // 側欄有焦點、最後點的是標籤：Menu 鍵開標籤的選單；點了分類就開分類的。
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Tag));
    app.menu = None;
    let _ = app.update(Message::CategorySelected(None));
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Category));
    app.menu = None;
    let _ = app.update(Message::TagSelected(Some(tag.clone())));

    // 新增標籤：空白、逗號、已經有的名稱都不行，對話框留著。
    let _ = app.update(Message::Tag(TagCommand::Add));
    assert!(matches!(&app.dialog, Some(Dialog::Prompt { kind: PromptKind::CreateTag, ids, .. }) if ids.is_empty()));
    for bad in ["  ", "甲,乙", "甲，乙", tag.as_str()] {
        let _ = app.update(Message::DialogValue(bad.into()));
        let _ = app.update(Message::DialogSubmit);
        assert!(matches!(app.dialog, Some(Dialog::Prompt { .. })), "「{bad}」不能當標籤名稱");
    }
    let _ = app.update(Message::DialogValue("  沒用到的標籤 ".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert!(app.tags.contains(&"沒用到的標籤".to_string()), "前後空白會去掉");
    assert!(app.counts.tags.iter().any(|(t, n)| t == "沒用到的標籤" && *n == 0));

    // 移除標籤：所有 torrent 都拿掉，篩選回到「全部」。
    let _ = app.update(Message::Tag(TagCommand::Remove));
    assert!(!app.tags.contains(&tag));
    assert!(app.torrents.values().all(|t| !t.tags.contains(&tag)));
    assert_eq!(app.filter.tag, None);
    assert_eq!(app.notice.as_deref(), Some(format!("已移除標籤「{tag}」").as_str()));

    // 移除未使用的標籤：只有數量是 0 的；沒有未使用的時候選單項目停用。
    let used: Vec<String> = app.counts.tags.iter().filter(|(_, n)| *n > 0).map(|(t, _)| t.clone()).collect();
    let _ = app.update(Message::Tag(TagCommand::RemoveUnused));
    assert!(!app.tags.contains(&"沒用到的標籤".to_string()));
    assert!(used.iter().all(|t| app.tags.contains(t)));
    assert!(actions(&app).contains(&("移除未使用的標籤".to_string(), false)));

    // 最後四項對列表上看得到的 torrent：選一個標籤再停止，只停那些。
    let tag = used[0].clone();
    let _ = app.update(Message::TagSelected(Some(tag.clone())));
    let _ = app.update(Message::Tag(TagCommand::StopTorrents));
    assert!(app.torrents.values().filter(|t| t.tags.contains(&tag)).all(|t| t.stopped));
    let _ = app.update(Message::Tag(TagCommand::RemoveTorrents));
    assert!(
        matches!(&app.dialog, Some(Dialog::ConfirmRemove { ids, delete_files: false }) if ids.len() == app.order.len())
    );
}

#[test]
fn category_menu_and_dialog_follow_qbittorrent() {
    use crate::model::share_limits::{Limit, ShareLimits};
    use crate::ui::menu_bar::{entries, Entry};
    let mut app = app(60);
    let titles = |app: &App| -> Vec<String> {
        entries(app, MenuId::Category)
            .into_iter()
            .filter_map(|e| match e {
                Entry::Action { title, .. } => Some(title.to_string()),
                _ => None,
            })
            .collect()
    };
    // 「全部」不是真的分類：沒有新增子分類、編輯、移除。
    let _ = app.update(Message::CategorySelected(None));
    assert!(!titles(&app).contains(&"編輯分類…".to_string()));
    let _ = app.update(Message::CategorySelected(Some("Linux".into())));
    assert!(titles(&app).iter().any(|t| t == "新增子分類…"));
    // 側欄有焦點時 Menu 鍵開分類的選單。
    let _ = app.update(key(Named::ContextMenu));
    assert_eq!(app.menu.map(|m| m.root), Some(MenuId::Category));
    app.menu = None;

    // 新增子分類：預先填「Linux/新分類」；名稱不對或已經有了，對話框留著。
    let _ = app.update(Message::Category(CategoryCommand::AddSubcategory));
    assert!(matches!(&app.dialog, Some(Dialog::Category { name, editing: false, .. }) if name == "Linux/新分類"));
    let _ = app.update(Message::CategoryName("/壞名稱".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Category { .. })), "名稱不能用 / 開頭");
    let _ = app.update(Message::CategoryName("Linux/桌面版".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Category { .. })), "已經有的分類不能再新增");
    let _ = app.update(Message::CategoryName("Linux/新的".into()));
    let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "0.25".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    assert!(app.categories.contains(&"Linux/新的".to_string()));
    assert_eq!(app.backend.category_share_limits().unwrap()["Linux/新的"].ratio, Limit::Set(0.25));

    // 編輯 Linux：分享率上限 5，Linux 與子分類裡沒有自己設定的 torrent 都用這個值。
    let _ = app.update(Message::CategorySelected(Some("Linux".into())));
    let _ = app.update(Message::Category(CategoryCommand::Edit));
    assert!(matches!(&app.dialog, Some(Dialog::Category { name, editing: true, .. }) if name == "Linux"));
    let _ = app.update(Message::CategoryName("改名".into()));
    assert!(matches!(&app.dialog, Some(Dialog::Category { name, .. }) if name == "Linux"), "編輯時名稱不能改");
    let _ = app.update(Message::ShareLimitValue(ShareLimitKind::Ratio, "5".into()));
    let _ = app.update(Message::DialogSubmit);
    app.refresh();
    let inside: Vec<_> = app
        .torrents
        .values()
        .filter(|t| {
            (t.category == "Linux" || t.category.starts_with("Linux/")) && t.share_limits == ShareLimits::default()
        })
        .collect();
    assert!(!inside.is_empty());
    assert!(
        inside.iter().all(|t| t.ratio_limit == Some(5.0)),
        "{:?}",
        inside.iter().map(|t| t.ratio_limit).collect::<Vec<_>>()
    );

    // 移除分類：torrent 改到父分類。
    let in_child: Vec<TorrentId> =
        app.torrents.values().filter(|t| t.category == "Linux/桌面版").map(|t| t.id.clone()).collect();
    let _ = app.update(Message::CategorySelected(Some("Linux/桌面版".into())));
    let _ = app.update(Message::Category(CategoryCommand::Remove));
    app.refresh();
    assert!(!app.categories.contains(&"Linux/桌面版".to_string()));
    assert!(in_child.iter().all(|id| app.torrents[id].category == "Linux"));
    // 移除未使用的分類：剛建立、沒有 torrent 的「Linux/新的」會被刪掉。
    let _ = app.update(Message::Category(CategoryCommand::RemoveUnused));
    app.refresh();
    assert!(!app.categories.contains(&"Linux/新的".to_string()));
    assert!(app.categories.contains(&"Linux".to_string()));
}

#[test]
fn on_downloads_done() {
    use crate::power::{AutoAction, CONFIRM_SECONDS, RAN};
    let mut app = app(5);
    // 選單：「工具 → 下載完成後」，預設不做任何事。
    let tools = menu_bar::entries(&app, MenuId::Tools);
    let Some(Entry::Submenu { entries, .. }) =
        tools.iter().find(|e| matches!(e, Entry::Submenu { title: "下載完成後", .. }))
    else {
        panic!("工具選單要有「下載完成後」")
    };
    assert!(matches!(entries[0], Entry::Action { checked: Some(true), .. }));

    // 不做任何事：全部完成也不會跳出確認。
    app.all_finished = true;
    let _ = app.auto_action_tick();
    assert!(app.dialog.is_none());

    // 關機：先確認；原本開著的對話框先收起來，Enter（預設是取消）就放回去。
    let _ = app.update(Message::SetAutoAction(AutoAction::Shutdown));
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    app.all_finished = true;
    let _ = app.auto_action_tick();
    assert!(matches!(
        app.dialog,
        Some(Dialog::AutoActionConfirm { action: AutoAction::Shutdown, remaining: CONFIRM_SECONDS, .. })
    ));
    let _ = app.update(key(Named::Enter));
    assert!(matches!(app.dialog, Some(Dialog::About)), "Enter 是取消，原本的對話框放回來");
    assert_eq!(app.auto_action, AutoAction::Shutdown, "取消不會改設定");

    // 倒數結束：執行（測試時只記下來，不會真的關機），而且設定改回不做任何事。
    app.all_finished = true;
    let _ = app.auto_action_tick();
    for _ in 0..CONFIRM_SECONDS {
        let _ = app.auto_action_tick();
    }
    // 先在背景把下載進度寫進磁碟（backend.flush），寫完才送這個訊息、真的執行。
    let _ = app.update(Message::RunAutoAction(AutoAction::Shutdown));
    assert!(RAN.lock().unwrap().contains(&AutoAction::Shutdown));
    assert_eq!(app.auto_action, AutoAction::Disabled, "電腦的動作做完一次就關掉");
    assert!(app.dialog.is_none());

    // 結束：可以勾「不要再顯示」，之後直接結束（不再確認）。
    let _ = app.update(Message::SetAutoAction(AutoAction::Exit));
    app.all_finished = true;
    let _ = app.auto_action_tick();
    let _ = app.update(Message::AutoActionDontShow(true));
    let _ = app.update(Message::AutoActionNow);
    assert!(app.dont_confirm_auto_exit);
    assert_eq!(app.auto_action, AutoAction::Exit, "「結束」會保留");
    app.all_finished = true;
    let _ = app.auto_action_tick();
    assert!(app.dialog.is_none(), "不再確認");

    // 預覽（--dialog auto-confirm，截圖用）：不倒數，按「立即關機」也只是關掉對話框。
    let ran = RAN.lock().unwrap().len();
    app.dialog = Some(Dialog::AutoActionConfirm {
        action: AutoAction::Shutdown,
        remaining: CONFIRM_SECONDS,
        dont_show_again: false,
        preview: true,
    });
    for _ in 0..CONFIRM_SECONDS + 2 {
        let _ = app.auto_action_tick();
    }
    assert!(matches!(app.dialog, Some(Dialog::AutoActionConfirm { remaining: CONFIRM_SECONDS, .. })));
    let _ = app.update(Message::AutoActionNow);
    assert!(app.dialog.is_none());
    assert_eq!(RAN.lock().unwrap().len(), ran, "預覽不會執行");
}

#[test]
fn statistics_dialog() {
    let mut app = app(5);
    assert!(menu_bar::entries(&app, MenuId::View)
        .iter()
        .any(|e| matches!(e, Entry::Action { title: "統計…", message: Some(_), .. })));
    let _ = app.update(key_with(Key::Character("i".into()), Modifiers::COMMAND));
    assert!(matches!(app.dialog, Some(Dialog::Statistics)));
    let s = app.backend.statistics().unwrap();
    assert!(s.all_time_upload > 0 && s.connected_peers > 0, "mock 有示範值");
    use crate::backend::DiskStatistics;
    assert_eq!(DiskStatistics::overload(3, 12), 25.0);
    assert_eq!(DiskStatistics::overload(3, 0), 0.0, "沒有使用者");
    assert_eq!(DiskStatistics::overload(3, 2), 100.0, "兩個數字不是同時讀的");
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "Enter 關閉");
}

#[test]
fn torrent_options_dialog_applies_only_changes() {
    let mut app = app(10);
    let ids: Vec<TorrentId> = app.order.iter().filter(|id| !app.torrents[*id].is_private).take(2).cloned().collect();
    // 兩個不同的上傳限制、一個有依順序下載：這兩欄不一致。
    app.backend.execute(Command::SetUploadLimit { ids: vec![ids[0].clone()], limit: 100 * 1024 }).unwrap();
    app.backend.execute(Command::SetSequential { ids: vec![ids[0].clone()], enabled: true }).unwrap();
    app.refresh();
    let before: Vec<TorrentSnapshot> = ids.iter().map(|id| app.torrents[id].clone()).collect();
    let _ = app.open_torrent_options(ids.clone());
    let Some(Dialog::TorrentOptions(form)) = &app.dialog else { panic!() };
    assert_eq!(form.current.upload_limit, "", "不一致的留空");
    assert_eq!(form.current.sequential, None);
    assert_eq!(form.current.download_limit, "0");

    // 改下載限制與「停用 DHT」，其他不動。
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadLimit("64".into())));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DhtDisabled(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    for (id, b) in ids.iter().zip(&before) {
        let t = &app.torrents[id];
        assert_eq!(t.download_limit, 64 * 1024);
        assert!(t.dht_disabled);
        assert_eq!(t.upload_limit, b.upload_limit, "沒改的欄位保留各自的值");
        assert_eq!(t.sequential, b.sequential);
        assert_eq!(t.save_path, b.save_path);
    }

    // 位置：「另一個路徑」勾了卻沒填、相對路徑：留在對話框。
    let _ = app.open_torrent_options(vec![ids[0].clone()]);
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::UseDownloadPath(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::TorrentOptions(_))));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadPath("相對/路徑".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::TorrentOptions(_))));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::DownloadPath(crate::platform::abs("/暫存"))));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::SavePath(crate::platform::abs("/新的位置"))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    app.refresh();
    assert_eq!(app.torrents[&ids[0]].save_path, crate::platform::abs("/新的位置"));

    // 選單有「Torrent 選項…」。
    let _ = app.update(Message::RowPressed(ids[0].clone()));
    assert!(menu_bar::entries(&app, MenuId::Torrent)
        .iter()
        .any(|e| matches!(e, Entry::Action { title: "Torrent 選項…", message: Some(_), .. })));
}

#[test]
fn add_dialog_content_layout_and_stop_condition() {
    let mut app = app(3);
    let d = app.backend.download_settings().unwrap();
    app.backend
        .execute(Command::SetDownloadSettings(DownloadSettings {
            content_layout: ContentLayout::Subfolder,
            stop_condition: StopCondition::MetadataReceived,
            ..d
        }))
        .unwrap();
    // 連結：照設定的預設值。
    let Dialog::AddLink(form) = app.new_add_dialog(true) else { panic!() };
    assert_eq!(
        (form.content_layout, form.stop_condition, form.start),
        (ContentLayout::Subfolder, StopCondition::MetadataReceived, true)
    );
    // .torrent 檔已經有 metadata：沒有「收到 metadata 時」，改成加入後不要開始（同 qBittorrent）。
    let Dialog::AddFile(form) = app.new_add_dialog(false) else { panic!() };
    assert_eq!((form.stop_condition, form.start), (StopCondition::None, false));

    // 送出：不開始時停止條件不算。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_add_dialog(true))));
    let _ = app.update(Message::DialogSource("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into()));
    let _ = app.update(Message::DialogContentLayout(ContentLayout::NoSubfolder));
    let _ = app.update(Message::DialogStopCondition(StopCondition::FilesChecked));
    let _ = app.update(Message::DialogStart(false));
    let Some(Dialog::AddLink(form)) = &app.dialog else { panic!() };
    assert_eq!(form.content_layout, ContentLayout::NoSubfolder);
    assert_eq!(form.stop_condition, StopCondition::FilesChecked, "選擇還在，只是送出時不算");
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
}

/// 「Torrent 已經存在」：Enter 是預設按鈕（跟著「合併 tracker」設定）；「是」用強制合併再加入一次，
/// 「否」什麼都不做；私人 torrent 只有「確定」。
#[test]
fn merge_trackers_dialog() {
    let mut app = app(3);
    let before = app.torrents.len();
    let duplicate = |merge_default, private| crate::backend::DuplicateTorrent {
        name: "重複".into(),
        private,
        merge_default,
        request: AddRequest {
            source: AddSource::Url("magnet:?xt=urn:btih:1111111111111111111111111111111111111111&dn=x".into()),
            save_path: String::new(),
            auto_managed: None,
            category: String::new(),
            tags: Vec::new(),
            stopped: false,
            only_files: None,
            share_limits: Default::default(),
            content_layout: None,
            stop_condition: None,
            merge_trackers: crate::backend::MergeTrackers::Ask,
        },
    };
    let added = |app: &mut App| {
        let _ = app.update(Message::Tick);
        app.torrents.len()
    };
    // 預設「否」：Enter 不加入。
    app.dialog = Some(Dialog::MergeTrackers(duplicate(false, false)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(added(&mut app), before);
    // 私人：Enter 只是關掉。
    app.dialog = Some(Dialog::MergeTrackers(duplicate(true, true)));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(added(&mut app), before);
    // 按「否」。
    app.dialog = Some(Dialog::MergeTrackers(duplicate(true, false)));
    let _ = app.update(Message::MergeTrackersAnswer(false));
    assert!(app.dialog.is_none());
    assert_eq!(added(&mut app), before);
    // 預設「是」：Enter 送出（mock 後端沒有重複的概念，直接多一個）。
    app.dialog = Some(Dialog::MergeTrackers(duplicate(true, false)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(added(&mut app), before + 1);
}

#[test]
fn watched_folders_add_torrents() {
    let dir = std::env::temp_dir().join(format!("qbt-app-watch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("子資料夾")).unwrap();
    let mut app = app(3);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::Settings(SettingsMessage::Page(SettingsPage::Downloads)));
    let set = |app: &mut App, c: DownloadsChange| {
        let _ = app.update(Message::Settings(SettingsMessage::Downloads(c)));
    };
    set(&mut app, DownloadsChange::WatchAdd);
    set(&mut app, DownloadsChange::WatchPath(0, "相對路徑".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "不是完整路徑：不送出");
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("不是完整路徑")), "{:?}", app.notice);
    set(&mut app, DownloadsChange::WatchPath(0, format!(" {} ", dir.display())));
    set(&mut app, DownloadsChange::WatchRecursive(0, true));
    set(&mut app, DownloadsChange::WatchCategory(0, "監視".into()));
    set(&mut app, DownloadsChange::WatchAdd);
    set(&mut app, DownloadsChange::WatchRemove(1));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "{:?}", app.notice);
    let saved = app.backend.download_settings().unwrap().watched_folders;
    assert_eq!(saved.len(), 1);
    assert_eq!(
        (saved[0].path.as_str(), saved[0].recursive),
        (dir.display().to_string().as_str(), true),
        "去掉前後空白"
    );

    std::fs::write(dir.join("子資料夾").join("影片.torrent"), crate::watch::tests::torrent_bytes()).unwrap();
    std::fs::write(dir.join("連結.magnet"), "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=磁力\n")
        .unwrap();
    let before: Vec<TorrentId> = app.order.clone();
    // 10 秒才檢查一次。
    for _ in 0..9 {
        let _ = app.watch_tick(1);
        assert!(app.watch_state.is_some());
    }
    let _ = app.watch_tick(1);
    assert!(app.watch_state.is_none(), "背景檢查中");
    // 測試裡 Task 不會執行：直接在這裡檢查。
    let mut state = crate::watch::WatchState::default();
    let (found, log) = crate::watch::scan(&saved, "/下載", &mut state);
    app.watch_scanned(crate::watch::ScanResult { state, found, log });
    assert!(app.watch_state.is_some());
    let added: Vec<&TorrentSnapshot> =
        app.order.iter().filter(|id| !before.contains(id)).map(|id| &app.torrents[id]).collect();
    assert_eq!(added.len(), 2);
    assert!(added.iter().all(|t| t.category == "監視"));
    assert!(added.iter().any(|t| t.name == "影片"));
    assert!(!dir.join("連結.magnet").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn torrents_from_another_instance() {
    let mut app = app(3);
    let magnet = |n: u8| format!("magnet:?xt=urn:btih:{}", format!("{n:02x}").repeat(20));
    // 縮到通知區域時：另一份送來空的訊息，只叫出視窗。
    let _ = app.update(Message::CloseDialog);
    app.window = None;
    let before = app.order.len();
    let _ = app.update(Message::Instance(Vec::new()));
    assert!(app.window.is_some(), "叫出視窗");
    assert!(app.dialog.is_none() && app.order.len() == before);

    // 預設顯示新增對話框（同 qBittorrent）：逐一顯示。
    let _ = app.update(Message::Instance(vec![magnet(1), magnet(2)]));
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(1)));
    let _ = app.update(Message::CloseDialog);
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(2)));
    let _ = app.update(Message::CloseDialog);

    // 鎖住時先排著，解鎖後才顯示。
    app.lock_password = crate::password::generate("密碼");
    app.locked = true;
    let _ = app.update(Message::Instance(vec![magnet(3)]));
    assert!(app.dialog.is_none() && app.queued_adds.len() == 1, "對話框不會藏在鎖定畫面後面");
    let _ = app.update(Message::UnlockInput("密碼".into()));
    let _ = app.update(Message::Unlock);
    assert!(!app.locked);
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source == magnet(3)));
    let _ = app.update(Message::CloseDialog);

    // 不顯示新增對話框：直接加入。
    let d = app.backend.download_settings().unwrap();
    app.backend.execute(Command::SetDownloadSettings(DownloadSettings { show_add_dialog: false, ..d })).unwrap();
    let _ = app.update(Message::Instance(vec![magnet(4)]));
    assert!(app.dialog.is_none());
    assert_eq!(app.order.len(), before + 1, "直接加入");
}

#[test]
fn opened_files_show_add_dialogs_one_by_one() {
    let dir = std::env::temp_dir().join(format!("qbt-opened-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("取消.torrent");
    std::fs::write(&file, b"d4:infoe").unwrap();
    let mut app = app(3);
    app.queued_adds
        .extend([file.display().to_string(), "magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into()]);
    let _ = app.next_queued_add();
    let Some(Dialog::AddFile(form)) = &app.dialog else { panic!("第一個是檔案") };
    assert_eq!(form.opened_file.as_deref(), Some(file.to_str().unwrap()));
    // 預設不刪除：取消後檔案還在，接著顯示下一個。
    let _ = app.update(Message::CloseDialog);
    assert!(file.exists());
    assert!(matches!(&app.dialog, Some(Dialog::AddLink(f)) if f.source.starts_with("magnet:")));
    let _ = app.update(Message::CloseDialog);
    assert!(app.dialog.is_none() && app.queued_adds.is_empty());

    // 「取消加入的也刪除」：取消就刪除開啟的 .torrent 檔。
    let d = app.backend.download_settings().unwrap();
    app.backend
        .execute(Command::SetDownloadSettings(DownloadSettings { delete_torrent_file: TorrentFileDelete::Always, ..d }))
        .unwrap();
    app.queued_adds.push_back(file.display().to_string());
    let _ = app.next_queued_add();
    // 使用者改了路徑就不是開啟的那個檔案，不刪。
    let _ = app.update(Message::DialogSource("/別的/檔案.torrent".into()));
    let _ = app.update(Message::CloseDialog);
    assert!(file.exists());
    app.queued_adds.push_back(file.display().to_string());
    let _ = app.next_queued_add();
    let _ = app.update(Message::CloseDialog);
    assert!(!file.exists(), "取消加入的也刪除");
    let _ = std::fs::remove_dir_all(&dir);
}
