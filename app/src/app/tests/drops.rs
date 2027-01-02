// qbt-rs — 主程式的測試：拖放
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::platform::abs;
use crate::ui::drag_list::{DragEvent, Spot};

fn drop_on(app: &mut App, sources: &[&str]) {
    let _ = app.update(Message::Drop(DropEvent::Hovered));
    let _ = app.update(Message::Drop(DropEvent::Dropped(sources.iter().map(|s| s.to_string()).collect())));
}

fn source_shown(app: &App) -> Option<&str> {
    match &app.dialog {
        Some(Dialog::AddFile(form) | Dialog::AddLink(form)) => Some(&form.source),
        _ => None,
    }
}

#[test]
fn dropped_torrents_are_added_one_after_another() {
    let mut app = app(3);
    let (first, other) = (abs("/tmp/一.TORRENT"), abs("/tmp/readme.txt"));
    let _ = app.update(Message::Drop(DropEvent::Hovered));
    assert!(app.drop_hint().is_some());
    drop_on(&mut app, &[&other, &first, "magnet:?xt=urn:btih:1"]);
    assert_eq!(app.drop_hint(), None);
    assert_eq!(source_shown(&app), Some(first.as_str()));
    let _ = app.update(key(Named::Escape));
    assert_eq!(source_shown(&app), Some("magnet:?xt=urn:btih:1"), "Esc 只取消這一個");
    let _ = app.update(key(Named::Escape));
    assert!(app.dialog.is_none(), "有 torrent 時不理其他檔案");
}

#[test]
fn files_reported_one_by_one_are_handled_together() {
    let mut app = app(3);
    let files = [abs("/tmp/a.txt"), abs("/tmp/b.torrent")];
    for file in &files {
        let _ = app.update(Message::Drop(DropEvent::DroppedFile(file.into())));
    }
    let _ = app.update(Message::DropCollected(1));
    assert!(app.dialog.is_none(), "第二個還沒處理");
    let _ = app.update(Message::DropCollected(2));
    assert_eq!(source_shown(&app), Some(files[1].as_str()));
}

/// winit 把連結與文字也當成一個「檔案」交出來（vendor/winit）。
#[test]
fn links_and_text_from_winit_are_added() {
    let mut app = app(3);
    for dropped in ["https://example.org/a%20b.torrent", "說明\r\nmagnet:?xt=urn:btih:1\r\n", " "] {
        let _ = app.update(Message::Drop(DropEvent::DroppedFile(dropped.into())));
    }
    let _ = app.update(Message::DropCollected(3));
    assert_eq!(source_shown(&app), Some("https://example.org/a%20b.torrent"));
    let _ = app.update(key(Named::Escape));
    assert_eq!(source_shown(&app), Some("magnet:?xt=urn:btih:1"));
}

#[test]
fn other_files_open_the_torrent_creator() {
    let mut app = app(3);
    let (folder, second) = (abs("/tmp/相片"), abs("/tmp/影片"));
    drop_on(&mut app, &[&folder, &second]);
    let path = |app: &App| match &app.dialog {
        Some(Dialog::Creator(form)) => form.path.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(path(&app), folder);
    // 已經開著：換來源。.torrent 檔也是（同 qBittorrent）。
    let torrent = abs("/tmp/a.torrent");
    drop_on(&mut app, &[&torrent, &folder]);
    assert_eq!(path(&app), torrent);
}

#[test]
fn text_that_is_not_a_torrent_is_explained() {
    let mut app = app(3);
    drop_on(&mut app, &["隨便一段文字"]);
    assert!(app.dialog.is_none());
    assert!(app.notice.is_some());
}

#[test]
fn torrents_dropped_on_another_dialog_wait_for_it() {
    let mut app = app(3);
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    drop_on(&mut app, &["magnet:?xt=urn:btih:1"]);
    assert_eq!(app.dialog, Some(Dialog::About));
    let _ = app.update(Message::CloseDialog);
    assert_eq!(source_shown(&app), Some("magnet:?xt=urn:btih:1"));
}

/// 這些對話框有自己的關閉方式。
#[test]
fn dialogs_that_close_themselves_show_the_waiting_torrent_too() {
    let mut app = app(3);
    let _ = app.update(Message::Rss(RssMessage::OpenDownloader));
    drop_on(&mut app, &["magnet:?xt=urn:btih:1"]);
    assert!(matches!(app.dialog, Some(Dialog::RssDownloader(_))));
    let _ = app.update(Message::RuleEditor(RuleMessage::Close));
    assert_eq!(source_shown(&app), Some("magnet:?xt=urn:btih:1"));

    app.lock_password = Some("x".into());
    app.dialog = Some(Dialog::ClearLockPassword);
    drop_on(&mut app, &["magnet:?xt=urn:btih:2"]);
    let _ = app.update(Message::ClearLockPassword);
    assert_eq!(source_shown(&app), Some("magnet:?xt=urn:btih:2"));
}

#[test]
fn nothing_can_be_dropped_while_locked() {
    let mut app = app(3);
    app.locked = true;
    let _ = app.update(Message::Drop(DropEvent::Hovered));
    assert_eq!(app.drop_hint(), None);
    drop_on(&mut app, &["magnet:?xt=urn:btih:1", &abs("/tmp/相片")]);
    assert!(app.dialog.is_none() && app.queued_adds.is_empty());
}

// ───────────────────────────── RSS ─────────────────────────────

fn drag(app: &mut App, event: DragEvent) {
    let _ = app.update(Message::Rss(RssMessage::Drag(event)));
}

/// `outer` 裡有 `inner`；另外有一個在最上層的 feed。
fn rss_app() -> App {
    let mut app = app(3);
    let _ = app.update(alt("3"));
    app.rss.add_folder("", "outer").unwrap();
    app.rss.add_folder("outer", "inner").unwrap();
    app
}

fn row_of(app: &App, path: &str) -> usize {
    app.rss.session.tree_order().iter().position(|(p, _)| p == path).unwrap() + 2
}

fn root_feed(app: &App) -> String {
    let feed = app.rss.session.feeds().map(|(path, _)| path.to_string()).find(|p| !p.contains('\\'));
    feed.expect("範例資料有放在最上層的 feed")
}

fn drag_over(app: &mut App, path: &str, spot: Spot) -> Option<String> {
    let row = row_of(app, path);
    drag(app, DragEvent::Started(row));
    drag(app, DragEvent::Moved(spot, Point::new(50.0, 200.0)));
    app.rss_drop_folder()
}

#[test]
fn a_feed_is_moved_by_dragging_it() {
    let mut app = rss_app();
    let feed = root_feed(&app);
    let inner = Spot::Row(row_of(&app, "outer\\inner"));
    assert_eq!(drag_over(&mut app, &feed, inner).as_deref(), Some("outer\\inner"));
    drag(&mut app, DragEvent::Dropped);
    let moved = format!("outer\\inner\\{feed}");
    assert!(app.rss.session.node(&moved).is_some() && app.rss.session.node(&feed).is_none());
    assert_eq!(app.rss_page.selection, RssSelection::Item(moved.clone()));
    assert_eq!(app.rss_page.drag, None);

    // 空白處是最上層。
    assert_eq!(drag_over(&mut app, &moved, Spot::Blank).as_deref(), Some(""));
    drag(&mut app, DragEvent::Dropped);
    assert!(app.rss.session.node(&feed).is_some());
}

#[test]
fn places_where_a_feed_or_folder_cannot_be_dropped() {
    let mut app = rss_app();
    let feed = root_feed(&app);
    let (outer, inner) = (Spot::Row(row_of(&app, "outer")), Spot::Row(row_of(&app, "outer\\inner")));
    let on_feed = Spot::Row(row_of(&app, &feed));
    for (dragged, spot, why) in [
        ("outer", inner, "自己的子資料夾"),
        ("outer", outer, "自己"),
        ("outer", on_feed, "feed"),
        ("outer", Spot::Blank, "本來就在最上層"),
        ("outer\\inner", outer, "本來就在這個資料夾"),
        ("outer\\inner", Spot::Row(1), "未讀"),
        ("outer\\inner", Spot::Outside, "列表外面"),
    ] {
        let before = app.rss.session.tree_order();
        assert_eq!(drag_over(&mut app, dragged, spot), None, "{why}");
        drag(&mut app, DragEvent::Dropped);
        assert_eq!(app.rss.session.tree_order(), before, "{why}");
    }
    assert_eq!(drag_over(&mut app, "outer\\inner", Spot::Row(0)).as_deref(), Some(""), "「全部」是最上層");
    // 「全部」與「未讀」不能拖。
    for row in [0, 1, 999] {
        drag(&mut app, DragEvent::Started(row));
        assert_eq!(app.rss_page.drag, None);
    }
}

#[test]
fn escape_cancels_the_drag() {
    let mut app = rss_app();
    let feed = root_feed(&app);
    let outer = Spot::Row(row_of(&app, "outer"));
    assert!(drag_over(&mut app, &feed, outer).is_some());
    let _ = app.update(key(Named::Escape));
    assert_eq!(app.rss_page.drag, None);
    // 滑鼠還按著，之後的事件都不算。
    drag(&mut app, DragEvent::Moved(outer, Point::ORIGIN));
    drag(&mut app, DragEvent::Dropped);
    assert!(app.rss.session.node(&feed).is_some());
}
