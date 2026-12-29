// qbt-rs — 主程式的測試：路徑欄位的「瀏覽…」
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 系統的對話框本身沒辦法自動操作；這裡測的是它開啟之前與關閉之後。

use super::*;
use crate::app::pickers::{Pick, PickWhat, JSON_FILES};

fn paths(names: &[&str]) -> Result<Vec<PathBuf>, String> {
    Ok(names.iter().map(|n| PathBuf::from(crate::platform::abs(n))).collect())
}

fn save_path(app: &App) -> &str {
    match &app.dialog {
        Some(Dialog::AddLink(form) | Dialog::AddFile(form)) => &form.save_path,
        other => panic!("{other:?}"),
    }
}

/// 開著新增對話框的 App，和「儲存到」的瀏覽按鈕。
fn adding() -> (App, Pick) {
    let mut app = app(3);
    let dialog = app.new_add_dialog(false);
    let _ = app.update(Message::OpenDialog(Box::new(dialog)));
    let _ = app.update(Message::DialogSavePath("原本的".into()));
    (app, Pick::new("選資料夾", PickWhat::Folder, "", Message::DialogSavePath))
}

#[test]
fn a_picked_folder_goes_into_the_field_and_cancel_changes_nothing() {
    let (mut app, pick) = adding();
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick.clone(), Ok(vec![])));
    assert_eq!(save_path(&app), "原本的", "按了取消");

    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick, paths(&["/下載/影片"])));
    assert_eq!(save_path(&app), crate::platform::abs("/下載/影片"));
    assert!(app.pick_error.is_none());
}

#[test]
fn the_reason_is_shown_when_there_is_no_file_dialog() {
    let (mut app, pick) = adding();
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick.clone(), Err("這個桌面沒有提供檔案對話框".into())));
    assert_eq!(save_path(&app), "原本的");
    assert_eq!(app.pick_error.as_deref(), Some("這個桌面沒有提供檔案對話框"));
    // 再按一次就先清掉；換一個對話框也不會留著。
    let _ = app.update(Message::Pick(pick.clone()));
    assert!(app.pick_error.is_none());
    let _ = app.update(Message::Picked(pick, Err("再一次".into())));
    let _ = app.update(Message::CloseDialog);
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    assert!(app.pick_error.is_none());
}

#[test]
fn a_result_for_a_dialog_that_is_gone_is_ignored() {
    let (mut app, pick) = adding();
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::CloseDialog);
    let other = app.new_add_dialog(true);
    let _ = app.update(Message::OpenDialog(Box::new(other)));
    let before = save_path(&app).to_string();
    let _ = app.update(Message::Picked(pick.clone(), paths(&["/下載/影片"])));
    assert_eq!(save_path(&app), before, "選的是上一個對話框的欄位");

    // 之後照樣能用。
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick, paths(&["/下載/影片"])));
    assert_eq!(save_path(&app), crate::platform::abs("/下載/影片"));
}

#[test]
fn several_torrent_files_are_added_one_after_the_other() {
    let (mut app, _) = adding();
    let pick = Pick::new("選檔案", PickWhat::TorrentFiles, "", Message::DialogSource).and_then(Message::AddLoadFiles);
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick, paths(&["/一.torrent", "/二.torrent", "/三.torrent"])));
    let source = |app: &App| match &app.dialog {
        Some(Dialog::AddFile(form)) => (form.source.clone(), form.opened_file.clone(), form.preview.clone()),
        other => panic!("{other:?}"),
    };
    let first = crate::platform::abs("/一.torrent");
    assert_eq!(source(&app), (first.clone(), Some(first), PreviewState::Loading), "接著讀取檔案清單");
    assert_eq!(app.queued_adds.len(), 2);
    let _ = app.update(Message::CloseDialog);
    assert_eq!(source(&app).0, crate::platform::abs("/二.torrent"));
}

#[test]
fn rules_are_exported_to_the_picked_file() {
    let mut app = app(3);
    app.rss.settings.show_widget = true;
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    let file = std::env::temp_dir().join(format!("qbt-rs-pick-rules-{}.json", std::process::id()));
    let pick =
        Pick::new("匯出規則", PickWhat::Save(JSON_FILES), "", |p| Message::RuleEditor(RuleMessage::IoPath(p)))
            .and_then(Message::RuleEditor(RuleMessage::Export));
    let _ = app.update(Message::Pick(pick.clone()));
    let _ = app.update(Message::Picked(pick, Ok(vec![file.clone()])));
    let Some(Dialog::RssDownloader(editor)) = &app.dialog else { panic!("{:?}", app.dialog) };
    assert_eq!(editor.io_path, file.display().to_string());
    assert!(editor.io_message.is_some(), "選好就匯出，不必再按一次");
    let _ = std::fs::remove_file(file);
}
