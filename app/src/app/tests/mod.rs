// qbt-rs — 主程式的測試：共用的工具、選單、鍵盤、視窗與通知區域
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::model::TorrentState;

mod auto_management;
mod dialogs;
mod drops;
mod focus;
mod list;
mod pickers;
mod rss_and_search;
mod settings;

fn app(count: usize) -> App {
    let options = Options { mock_count: count, ..Options::default() };
    App::boot(options).0
}

fn key(named: Named) -> Message {
    key_with(Key::Named(named), Modifiers::default())
}

fn key_with(key: Key, modifiers: Modifiers) -> Message {
    Message::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

fn ctrl(c: &str) -> Message {
    key_with(Key::Character(c.into()), Modifiers::COMMAND)
}

fn alt(c: &str) -> Message {
    key_with(Key::Character(c.into()), Modifiers::ALT)
}

#[test]
fn alt_mnemonic_opens_menu_and_enter_runs_the_item() {
    let mut app = app(10);
    let _ = app.update(alt("v"));
    assert_eq!(app.menu, Some(MenuState { highlight: Some(0), ..MenuState::new(MenuId::View) }));
    assert!(app.settings.show_toolbar);
    let _ = app.update(key(Named::Enter));
    assert!(!app.settings.show_toolbar, "「工具列」被取消勾選");
    assert!(app.menu.is_none(), "執行後關閉選單");
}

#[test]
fn arrows_skip_separators_and_open_submenus() {
    let mut app = app(10);
    let _ = app.update(alt("v"));
    for _ in 0..5 {
        let _ = app.update(key(Named::ArrowDown));
    }
    // 0–4 是五個勾選項目，5 是分隔線，6 是「主題」子選單。
    assert_eq!(app.menu.unwrap().highlight, Some(6));
    let _ = app.update(key(Named::ArrowRight));
    assert_eq!(app.menu.unwrap().sub, Some((6, Some(0))));
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.menu.unwrap().sub, Some((6, Some(1))));
    // Esc 先關子選單，再關整個選單。
    let _ = app.update(key(Named::Escape));
    assert_eq!(app.menu.unwrap().sub, None);
    let _ = app.update(key(Named::ArrowRight));
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::Enter));
    assert_eq!(app.settings.theme, ThemePref::Light);
    assert!(app.menu.is_none());
}

#[test]
fn menu_key_opens_the_torrent_menu_for_keyboard_users() {
    let mut app = app(10);
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.selection.len(), 1);

    let _ = app.update(key(Named::ContextMenu));
    let state = app.menu.expect("Menu 鍵開啟右鍵選單");
    assert_eq!(state.root, MenuId::Torrent);
    let list = menu_bar::entries(&app, MenuId::Torrent);
    assert!(state.highlight.is_some_and(|i| list[i].is_focusable()), "停在第一個可以選的項目");

    // 左右鍵不會切到選單列上的選單。
    let _ = app.update(key(Named::ArrowRight));
    let _ = app.update(key(Named::ArrowLeft));
    assert_eq!(app.menu.unwrap().root, MenuId::Torrent);
    let _ = app.update(key(Named::Escape));
    assert!(app.menu.is_none());

    // Shift+F10 也可以；用上下鍵走到「重新命名…」，Enter 開啟對話框。
    let _ = app.update(key_with(Key::Named(Named::F10), Modifiers::SHIFT));
    let rename = list.iter().position(|e| matches!(e, menu_bar::Entry::Action { title: "重新命名…", .. })).unwrap();
    for _ in 0..list.len() {
        if app.menu.unwrap().highlight == Some(rename) {
            break;
        }
        let _ = app.update(key(Named::ArrowDown));
    }
    assert_eq!(app.menu.unwrap().highlight, Some(rename));
    let _ = app.update(key(Named::Enter));
    assert!(app.menu.is_none());
    assert!(app.dialog.is_some(), "開啟重新命名對話框");
}

#[test]
fn menu_key_needs_the_table_focused_and_a_selection() {
    let mut app = app(10);
    let _ = app.update(key(Named::ContextMenu));
    assert!(app.menu.is_none(), "沒有選取的 torrent");
    let _ = app.update(key(Named::ArrowDown));
    let _ = app.update(key(Named::F6));
    assert_ne!(app.focus, FocusArea::Table);
    let _ = app.update(key(Named::ContextMenu));
    assert!(app.menu.is_none(), "焦點不在列表");
}

#[test]
fn left_right_switch_between_menus() {
    let mut app = app(10);
    let _ = app.update(alt("f"));
    let _ = app.update(key(Named::ArrowRight));
    assert_eq!(app.menu.unwrap().root, MenuId::Edit);
    let _ = app.update(key(Named::ArrowLeft));
    let _ = app.update(key(Named::ArrowLeft));
    assert_eq!(app.menu.unwrap().root, MenuId::Help, "從第一個往左繞到最後一個");
    let _ = app.update(key(Named::Escape));
    assert!(app.menu.is_none());
}

#[test]
fn other_shortcuts_are_ignored_while_a_menu_is_open() {
    let mut app = app(10);
    let _ = app.update(alt("e"));
    let _ = app.update(ctrl("a"));
    assert!(app.selection.is_empty(), "選單開著時 Ctrl+A 不作用");
    assert!(app.menu.is_some());
}

#[test]
fn mouse_hover_switches_and_pick_closes() {
    let mut app = app(10);
    let _ = app.update(Message::MenuHover(MenuId::View));
    assert!(app.menu.is_none(), "沒有開著選單時，移過根項目不會開啟");
    let _ = app.update(Message::MenuOpen(MenuId::Edit));
    let _ = app.update(Message::MenuHover(MenuId::View));
    assert_eq!(app.menu.unwrap().root, MenuId::View);
    let _ = app.update(Message::MenuSubOpen(5));
    assert_eq!(app.menu.unwrap().sub, Some((5, None)));
    let _ = app.update(Message::MenuHighlight(0));
    assert_eq!(app.menu.unwrap().sub, None, "移到其他項目時收起子選單");
    let _ = app.update(Message::MenuPick(Box::new(Message::ToggleSidebar)));
    assert!(!app.settings.show_sidebar);
    assert!(app.menu.is_none());
}

#[test]
fn disabled_items_have_no_message() {
    let app = app(10);
    // 沒有選取時，「編輯」選單裡和選取有關的項目都停用，只剩「全選」。
    let list = menu_bar::entries(&app, MenuId::Edit);
    let enabled: Vec<&str> = list
        .iter()
        .filter_map(|e| match e {
            Entry::Action { title, message: Some(_), .. } => Some(*title),
            _ => None,
        })
        .collect();
    assert_eq!(enabled, vec!["全選"]);
}

#[test]
fn f6_cycles_focus_and_arrows_follow_focus() {
    let mut app = app(60);
    assert_eq!(app.focus, FocusArea::Table);
    let _ = app.update(key(Named::F6));
    assert_eq!(app.focus, FocusArea::Details);
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.active_tab, DetailTab::Trackers);
    let _ = app.update(key(Named::F6));
    assert_eq!(app.focus, FocusArea::Sidebar);
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.filter.status, StatusFilter::Downloading);
    let _ = app.update(key(Named::F6));
    assert_eq!(app.focus, FocusArea::Table);
    let _ = app.update(key_with(Key::Named(Named::F6), Modifiers::SHIFT));
    assert_eq!(app.focus, FocusArea::Sidebar);
}

#[test]
fn shortcuts_start_stop_and_force_start() {
    let mut app = app(60);
    let id = app.order.iter().find(|id| app.torrents[*id].state == TorrentState::Downloading).unwrap().clone();
    let _ = app.update(Message::RowPressed(id.clone()));

    let _ = app.update(ctrl("p"));
    assert_eq!(app.torrents[&id].state, TorrentState::StoppedDownloading);
    let _ = app.update(ctrl("s"));
    assert!(!app.torrents[&id].stopped);
    let _ = app.update(ctrl("m"));
    assert_eq!(app.torrents[&id].state, TorrentState::ForcedDownloading);
    // Enter：預設動作，執行中就停止。
    let _ = app.update(key(Named::Enter));
    assert!(app.torrents[&id].stopped);
}

#[test]
fn boot_opens_the_main_window_without_tray_in_tests() {
    let app = app(3);
    assert!(app.window.is_some(), "daemon 模式要自己開主視窗");
    assert!(!app.tray_enabled, "Options::default()（測試）不啟動通知區域圖示");
    assert!(!app.tray_available());
    assert!(app.settings.close_to_tray, "同 qBittorrent，預設關閉視窗縮到通知區域");
}

#[test]
fn tray_toggle_closes_and_reopens_the_window() {
    let mut app = app(3);
    let first = app.window.unwrap();
    app.menu = Some(MenuState::new(MenuId::File));
    let _ = app.on_tray(TrayEvent::ToggleWindow);
    assert_eq!(app.window, None, "縮到通知區域＝關掉視窗");
    assert!(app.menu.is_none(), "關掉視窗時收起選單");
    let _ = app.on_tray(TrayEvent::ToggleWindow);
    let second = app.window.expect("再點一次要開新視窗");
    assert_ne!(first, second);
    // 舊視窗的關閉事件晚到，不會把新視窗當成已關閉。
    let _ = app.update(Message::WindowClosed(first));
    assert_eq!(app.window, Some(second));
}

#[test]
fn tray_dialog_items_bring_the_window_back() {
    let mut app = app(3);
    let _ = app.on_tray(TrayEvent::ToggleWindow);
    assert!(app.window.is_none());
    let _ = app.on_tray(TrayEvent::AddLink);
    assert!(app.window.is_some());
    assert!(matches!(app.dialog, Some(Dialog::AddLink(_))));
}

#[test]
fn tray_start_and_stop_all() {
    let mut app = app(30);
    let _ = app.on_tray(TrayEvent::StopAll);
    assert!(app.torrents.values().all(|t| t.stopped), "全部停止");
    let _ = app.on_tray(TrayEvent::StartAll);
    assert!(app.torrents.values().all(|t| !t.stopped), "全部開始");
}

#[test]
fn tray_alt_speed_follows_the_session() {
    let mut app = app(3);
    let before = app.session.alt_speed_enabled;
    let _ = app.on_tray(TrayEvent::ToggleAltSpeed);
    assert_eq!(app.session.alt_speed_enabled, !before);
}

#[test]
fn exit_stops_the_engine_once() {
    let mut app = app(5);
    app.window = Some(window::Id::unique());
    // 關視窗、在背景停止引擎（停好才送 ExitNow），兩件事。
    let first = app.exit();
    assert!(first.units() >= 2, "關閉視窗＋停止引擎");
    assert!(app.exiting && app.window.is_none());
    // 視窗關掉的事件、再按一次「結束」：不會再停一次引擎。
    assert_eq!(app.exit().units(), 0);
    let _ = app.update(Message::WindowClosed(window::Id::unique()));
    assert_eq!(app.exit().units(), 0);
}

fn app_with_dir(dir: &std::path::Path, theme: Option<ThemePref>) -> App {
    let mut app = app(5);
    app.ui_state_dir = Some(dir.to_path_buf());
    app.restore_ui_state(theme, None, None);
    app
}

#[test]
fn piece_order_menu_follows_qbittorrent() {
    use crate::ui::menu_bar::{entries, Entry};
    let mut app = app(30);
    let find = |app: &App, title: &str| {
        entries(app, MenuId::Torrent).into_iter().find_map(|e| match e {
            Entry::Action { title: t, checked, message, .. } if t == title => Some((checked, message)),
            _ => None,
        })
    };
    // 已經下載完的：不顯示（qBittorrent 只在有還沒下載完的時候顯示）。
    let done = app.order.iter().find(|id| app.torrents[*id].progress >= 1.0).unwrap().clone();
    let _ = app.update(Message::RowPressed(done));
    assert!(find(&app, "依順序下載").is_none());

    let todo = app.order.iter().find(|id| app.torrents[*id].progress < 1.0).unwrap().clone();
    let _ = app.update(Message::RowPressed(todo.clone()));
    let (checked, message) = find(&app, "依順序下載").expect("沒下載完的要有這一項");
    assert_eq!(checked, Some(false));
    let _ = app.update(message.unwrap());
    app.refresh();
    assert!(app.torrents[&todo].sequential);
    assert_eq!(find(&app, "依順序下載").unwrap().0, Some(true));
    let (_, message) = find(&app, "先下載第一和最後一塊").unwrap();
    let _ = app.update(message.unwrap());
    app.refresh();
    assert!(app.torrents[&todo].first_last_piece);
}

/// 對話框裡的下拉選單展開時，Esc 只關清單；同一個 Esc 也會從「被吃掉的 Esc」那邊通知一次。
#[test]
fn escape_closes_an_open_list_before_the_dialog() {
    let mut app = app(3);
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    let _ = app.update(Message::ListEscaped);
    let _ = app.update(Message::CapturedEscape);
    assert!(app.dialog.is_some());
    let _ = app.update(Message::CapturedEscape);
    assert!(app.dialog.is_none());
    // 沒有對話框時不會有第二次通知，不能記著。
    let _ = app.update(Message::ListEscaped);
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    let _ = app.update(Message::CapturedEscape);
    assert!(app.dialog.is_none());
}

#[test]
fn right_click_menus_work_with_the_keyboard() {
    let mut app = app(3);
    app.selection.clear();
    let at = Point::new(300.0, 200.0);
    let _ = app.update(Message::MenuOpenAt(MenuId::Torrent, at));
    assert!(app.menu.is_none(), "沒有選取就沒有能用的項目");

    let _ = app.update(Message::MenuOpenAt(MenuId::Columns, at));
    assert_eq!(app.menu.unwrap().at, Some(at));
    let _ = app.update(key(Named::ArrowDown));
    let shown = |app: &App| app.columns[0].visible;
    let before = shown(&app);
    let _ = app.update(key(Named::Enter));
    assert_ne!(shown(&app), before);
    assert!(app.menu.is_some(), "常常要換好幾個欄位，不關");
    let _ = app.update(key(Named::Escape));
    assert!(app.menu.is_none());
}
