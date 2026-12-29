// qbt-rs — 主程式的測試：分類的路徑與自動 torrent 管理的介面
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::category_paths::{AutoManagement, CategoryDownloadPath, CategoryPaths};
use crate::platform::abs;

/// 選取第一個 torrent，分類是「影片」、手動管理。
fn with_selection() -> (App, TorrentId) {
    let mut app = app(5);
    let id = app.order[0].clone();
    app.run(Command::SetCategory { ids: vec![id.clone()], category: "影片".into() });
    app.selection.clear();
    app.selection.insert(id.clone());
    let _ = app.update(Message::Tick);
    (app, id)
}

#[test]
fn turning_it_on_asks_first_and_off_does_not() {
    let (mut app, id) = with_selection();
    let _ = app.update(Message::Do(Action::SetAutoManaged(true)));
    assert!(matches!(&app.dialog, Some(Dialog::ConfirmAutoManaged { ids }) if *ids == vec![id.clone()]));
    let _ = app.update(Message::CloseDialog);
    assert!(!app.torrent(&id).unwrap().auto_managed, "取消就不改");

    let _ = app.update(Message::Do(Action::SetAutoManaged(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert!(app.torrent(&id).unwrap().auto_managed);
    let _ = app.update(Message::Do(Action::SetAutoManaged(false)));
    assert!(app.dialog.is_none(), "關閉不會搬檔，不用問");
    assert!(!app.torrent(&id).unwrap().auto_managed);
}

#[test]
fn category_dialog_saves_paths_and_rejects_bad_ones() {
    let (mut app, id) = with_selection();
    app.run(Command::SetAutoManaged { ids: vec![id.clone()], enabled: true });
    app.filter.category = Some("影片".into());
    let _ = app.update(Message::Category(CategoryCommand::Edit));
    let paths = |change| Message::CategoryPaths(change);
    let _ = app.update(paths(CategoryPathsChange::SavePath("../外面".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some() && app.notice.as_ref().unwrap().contains("儲存路徑"), "{:?}", app.notice);
    assert!(app.backend.category_paths().is_empty(), "有錯就不存");

    let _ = app.update(paths(CategoryPathsChange::SavePath(abs("/影片庫"))));
    let _ = app.update(paths(CategoryPathsChange::Download(DownloadPathMode::Yes)));
    let _ = app.update(paths(CategoryPathsChange::DownloadPath("暫存".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "{:?}", app.notice);
    let saved =
        CategoryPaths { save_path: abs("/影片庫"), download_path: CategoryDownloadPath::Yes("暫存".into()) };
    assert_eq!(app.backend.category_paths().get("影片"), Some(&saved));
    let _ = app.update(Message::Tick);
    assert!(!app.torrent(&id).unwrap().auto_managed, "預設：改成手動，檔案不動");

    // 再打開時是存好的內容。
    let _ = app.update(Message::Category(CategoryCommand::Edit));
    let Some(Dialog::Category { paths, .. }) = &app.dialog else { panic!("{:?}", app.dialog) };
    assert_eq!(paths.paths(), saved);
}

#[test]
fn the_effect_of_new_paths_is_announced() {
    let (mut app, id) = with_selection();
    let rules = || app.backend.path_rules().unwrap();
    let other = || rules().with_category("影片", CategoryPaths { save_path: abs("/影片庫"), ..Default::default() });
    assert_eq!(app.path_change_warning(&other(), true), None, "手動管理的不受影響");
    let after = other();
    app.run(Command::SetAutoManaged { ids: vec![id], enabled: true });
    let _ = app.update(Message::Tick);
    assert!(app.path_change_warning(&after, true).unwrap().contains("1 個"));
    assert!(app.path_change_warning(&after, false).unwrap().contains("會搬到新的位置"));
    assert_eq!(app.path_change_warning(&app.backend.path_rules().unwrap(), false), None);
}

#[test]
fn adding_with_automatic_management() {
    let mut app = app(3);
    let paths = CategoryPaths { save_path: abs("/影片庫"), ..Default::default() };
    app.run(Command::SetCategoryPaths { category: "影片".into(), paths });
    let set = |app: &mut App, auto: AutoManagement| {
        let mut settings = app.backend.download_settings().unwrap();
        settings.auto = auto;
        app.run(Command::SetDownloadSettings(settings));
    };
    let form = |app: &App| match &app.dialog {
        Some(Dialog::AddLink(form)) => form.clone(),
        other => panic!("{other:?}"),
    };
    let open = |app: &mut App| {
        let dialog = app.new_add_dialog(true);
        let _ = app.update(Message::OpenDialog(Box::new(dialog)));
    };
    open(&mut app);
    assert!(!form(&app).auto_managed, "預設是手動");
    let _ = app.update(Message::DialogCategory("影片".into()));
    assert_eq!(form(&app).save_path, app.backend.default_save_path(), "手動不看分類");

    // 手動也用分類的路徑：跟著分類換，使用者改過就不動。
    set(&mut app, AutoManagement { category_paths_in_manual: true, ..Default::default() });
    open(&mut app);
    let _ = app.update(Message::DialogCategory("影片".into()));
    assert_eq!(form(&app).save_path, abs("/影片庫"));
    let _ = app.update(Message::DialogSavePath("自己選的".into()));
    let _ = app.update(Message::DialogCategory(String::new()));
    assert_eq!(form(&app).save_path, "自己選的");

    set(&mut app, AutoManagement { by_default: true, ..Default::default() });
    open(&mut app);
    assert!(form(&app).auto_managed);
    let _ = app.update(Message::DialogCategory("影片".into()));
    let _ =
        app.update(Message::DialogSource("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=x".into()));
    let _ = app.update(Message::DialogSubmit);
    let _ = app.update(Message::Tick);
    let added = app.torrents.values().find(|t| t.auto_managed).expect("加入了");
    assert_eq!(added.save_path, abs("/影片庫"));
}

#[test]
fn torrent_options_switch_the_mode() {
    let (mut app, id) = with_selection();
    let change = |c| Message::TorrentOptions(c);
    let _ = app.update(Message::Do(Action::TorrentOptions));
    let _ = app.update(change(TorrentOptionsChange::SavePath(abs("/不會用到"))));
    let _ = app.update(change(TorrentOptionsChange::AutoManaged(true)));
    let _ = app.update(Message::DialogSubmit);
    let _ = app.update(Message::Tick);
    let t = app.torrent(&id).unwrap();
    assert!(t.auto_managed && t.save_path != abs("/不會用到"), "自動管理時不看輸入的路徑");

    let _ = app.update(Message::Do(Action::TorrentOptions));
    let _ = app.update(change(TorrentOptionsChange::AutoManaged(false)));
    let _ = app.update(change(TorrentOptionsChange::SavePath(abs("/手動選的"))));
    let _ = app.update(Message::DialogSubmit);
    let _ = app.update(Message::Tick);
    let t = app.torrent(&id).unwrap();
    assert_eq!((t.auto_managed, t.save_path.as_str()), (false, abs("/手動選的").as_str()));
}

/// 「換分類時改成手動」不會蓋掉在同一個對話框裡選的「自動」。
#[test]
fn torrent_options_change_category_and_mode_together() {
    let (mut app, id) = with_selection();
    let mut settings = app.backend.download_settings().unwrap();
    settings.auto.manual_on_category_change = true;
    app.run(Command::SetDownloadSettings(settings));
    let _ = app.update(Message::Do(Action::TorrentOptions));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::AutoManaged(true)));
    let _ = app.update(Message::TorrentOptions(TorrentOptionsChange::Category("書".into())));
    let _ = app.update(Message::DialogSubmit);
    let _ = app.update(Message::Tick);
    let t = app.torrent(&id).unwrap();
    assert!(t.auto_managed && t.category == "書", "{} {}", t.auto_managed, t.category);
}
