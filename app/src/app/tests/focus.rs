// qbt-rs — 主程式的測試：鍵盤焦點（怎麼移動的規則在 app/focus.rs）
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn only_one_focus_ring_is_shown() {
    let mut app = app(5);
    assert!(app.area_focused(FocusArea::Table));
    let _ = app.update(Message::WidgetFocus(true));
    assert!(!app.area_focused(FocusArea::Table), "焦點在按鈕上時不畫區塊的框");

    // Esc 先離開按鈕，不做別的。
    app.search = "abc".into();
    let _ = app.update(key(Named::Escape));
    assert!(app.area_focused(FocusArea::Table));
    assert_eq!(app.search, "abc");

    let _ = app.update(Message::WidgetFocus(true));
    let _ = app.update(key(Named::F6));
    assert!(app.area_focused(FocusArea::Details), "F6 也會離開");
}

#[test]
fn keys_meant_for_a_control_do_not_reach_the_list() {
    let mut app = app(5);
    let first = app.order[0].clone();
    let _ = app.update(key(Named::ArrowDown));
    assert!(app.selection.contains(&first));
    let stopped = app.torrents[&first].stopped;

    let _ = app.update(Message::WidgetFocus(true));
    let _ = app.update(key(Named::Enter));
    let _ = app.update(key(Named::ArrowDown));
    assert_eq!(app.torrents[&first].stopped, stopped);
    assert!(app.selection.contains(&first), "方向鍵先在同一組元件裡移動");

    // 有焦點的元件不屬於任何一組：照原本的方式移動列表，焦點不變。
    let _ = app.update(Message::NotInGroup { key: Named::ArrowDown, focused: true });
    assert!(app.selection.contains(&app.order[1]));
    assert!(app.widget_focus);

    // 按下的按鈕不見了：焦點回到列表。
    let _ = app.update(Message::NotInGroup { key: Named::ArrowDown, focused: false });
    assert!(app.selection.contains(&app.order[2]));
    assert!(app.area_focused(FocusArea::Table));
}

#[test]
fn focus_returns_after_a_dialog_closes() {
    let mut app = app(5);
    let _ = app.update(Message::WidgetFocus(true));
    let _ = app.on_message(Message::OpenDialog(Box::new(Dialog::Statistics)));
    assert!(!app.widget_focus, "焦點離開主畫面");
    let _ = app.on_message(Message::FocusSaved(Some((3, 10))));
    let _ = app.on_message(key(Named::Escape));
    assert!(app.dialog.is_none());
    assert_eq!(app.saved_focus, None, "已經拿去放回原處");
}

#[test]
fn a_held_enter_does_not_confirm_the_dialog_it_opened() {
    let mut app = app(5);
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::Statistics)));
    let Message::Keyboard(keyboard::Event::KeyPressed {
        key,
        modified_key,
        physical_key,
        location,
        modifiers,
        text,
        ..
    }) = key(Named::Enter)
    else {
        unreachable!()
    };
    let held = keyboard::Event::KeyPressed { key, modified_key, physical_key, location, modifiers, text, repeat: true };
    let _ = app.update(Message::Keyboard(held));
    assert!(app.dialog.is_some());
    let _ = app.update(super::key(Named::Enter));
    assert!(app.dialog.is_none());
}

#[test]
fn a_dialog_behind_the_lock_screen_leaves_the_focus_alone() {
    let mut app = app(5);
    app.locked = true;
    app.widget_focus = true;
    let _ = app.on_message(Message::OpenDialog(Box::new(Dialog::Statistics)));
    app.dialog = Some(Dialog::Statistics);
    let _ = app.on_message(Message::Noop);
    assert!(app.widget_focus, "密碼欄的焦點不變");

    app.locked = false;
    let _ = app.on_message(Message::Noop);
    assert!(!app.widget_focus, "解鎖後才輪到對話框");
}
