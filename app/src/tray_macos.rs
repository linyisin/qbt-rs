// qbt-rs — macOS 的 Dock 選單、選單列圖示與 Dock 徽章
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 在 macOS 的作法（ref/qBittorrent，GPLv2+）：
//   - src/gui/desktopintegration.cpp（Copyright (C) 2022 Vladimir Golovnev）：macOS 不建立通知區域
//     圖示，同一份選單設成 Dock 選單（`setAsDockMenu`），點 Dock 圖示時顯示視窗
//     （`MacUtils::overrideDockClickHandler` 換掉 `applicationShouldHandleReopen:hasVisibleWindows:`），
//     `isActive()` 一律是 true（關閉視窗縮到 Dock，程式繼續執行）。
//   - src/gui/macosstatusitem/itemview.mm（Copyright (C) 2025 Dru Still）：選單列圖示，選單裡只有一行
//     停用的「↓ 下載 · ↑ 上傳」速度（`ShowMacOSMenuBarIcon`，預設開）。
//   - src/gui/macosdockbadge/（`ShowSpeedInDock`，預設開）：Dock 圖示上顯示速度。原版自己畫兩個色塊；
//     這裡用系統的 badge 文字（`NSDockTile.badgeLabel`），速度是 0 時不顯示。
//
// winit 擁有 NSApplication 與它的 delegate，所以和 qBittorrent 一樣用 objc runtime 在 delegate 的
// 類別上加方法：`applicationDockMenu:`（Dock 選單）、`applicationShouldHandleReopen:hasVisibleWindows:`
// （點 Dock 圖示）、`qbtMenuAction:`（選單項目的動作）。AppKit 物件只能在主執行緒碰，所有操作都用
// GCD 的主佇列（dispatch2）送過去。
//
// 開發機不是 Mac：CI 在 macOS 上建置與測試，但 Dock 與選單列的實際外觀沒有人看過。

use super::*;
use std::cell::RefCell;
use std::ffi::CString;
use std::sync::{Arc, Mutex, OnceLock};

use dispatch2::DispatchQueue;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{sel, AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSImage, NSMenu, NSMenuItem,
    NSSquareStatusItemLength, NSStatusBar, NSStatusItem,
};
use objc2_foundation::{NSData, NSSize, NSString};

/// 選單列圖示的大小（點）。
const STATUS_ICON_POINTS: f64 = 18.0;
/// 選單列圖示的點陣大小（Retina 用兩倍）。
const STATUS_ICON_PIXELS: u32 = 36;

/// App 與主執行緒共用的資料（只有一份）。
struct Shared {
    state: Mutex<TrayState>,
    events: futures::channel::mpsc::UnboundedSender<TrayEvent>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// 只在主執行緒用的 AppKit 物件。
struct MainUi {
    _status_item: Retained<NSStatusItem>,
    /// 選單列圖示選單裡的速度那一行。
    stats_item: Retained<NSMenuItem>,
    /// 目前 Dock 選單的項目（`qbtMenuAction:` 用 tag 對回來）。
    dock_entries: Vec<MenuEntry>,
}

thread_local! {
    static UI: RefCell<Option<MainUi>> = const { RefCell::new(None) };
}

/// 更新狀態用的把手。
#[derive(Clone)]
pub struct TrayHandle {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for TrayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TrayHandle")
    }
}

impl TrayHandle {
    pub async fn set_state(self, state: TrayState) {
        if let Ok(mut s) = self.shared.state.lock() {
            *s = state.clone();
        }
        DispatchQueue::main().exec_async(move || refresh(&state));
    }
}

fn send(event: TrayEvent) {
    if let Some(shared) = SHARED.get() {
        let _ = shared.events.unbounded_send(event);
    }
}

fn current_state() -> TrayState {
    SHARED.get().and_then(|s| s.state.lock().ok().map(|s| s.clone())).unwrap_or_default()
}

/// 選單列的速度那一行（同原版 itemview.mm：「↓ 下載 · ↑ 上傳」）。
fn stats_title(state: &TrayState) -> String {
    format!("↓ {} · ↑ {}", state.download, state.upload)
}

/// Dock 徽章的文字；兩個速度都是 0 時不顯示（同原版 badgeview.mm 只畫有速度的那個）。
fn badge_text(state: &TrayState) -> Option<String> {
    let mut parts = Vec::new();
    if state.downloading {
        parts.push(format!("↓{}", state.download));
    }
    if state.uploading {
        parts.push(format!("↑{}", state.upload));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// 主執行緒：更新選單列的速度與 Dock 徽章。
fn refresh(state: &TrayState) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    UI.with(|ui| {
        if let Some(ui) = ui.borrow().as_ref() {
            ui.stats_item.setTitle(&NSString::from_str(&stats_title(state)));
        }
    });
    let badge = badge_text(state).map(|t| NSString::from_str(&t));
    NSApplication::sharedApplication(mtm).dockTile().setBadgeLabel(badge.as_deref());
}

/// RGBA → PNG（給 NSImage 用）。
fn png_bytes(rgba: &[u8], size: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(out)
}

/// 選單列圖示：只有箭頭的單色 template 圖（系統依深淺色選單列自動上色，同原版 setTemplate:YES）。
fn status_icon() -> Option<Retained<NSImage>> {
    let png = png_bytes(&template_icon_rgba(STATUS_ICON_PIXELS), STATUS_ICON_PIXELS)?;
    let data = NSData::with_bytes(&png);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    image.setSize(NSSize::new(STATUS_ICON_POINTS, STATUS_ICON_POINTS));
    image.setTemplate(true);
    Some(image)
}

/// 用 `entries` 建一個 NSMenu；項目的動作送到 `target` 的 `qbtMenuAction:`，tag 是項目的索引。
fn build_menu(mtm: MainThreadMarker, entries: &[MenuEntry], target: Option<&AnyObject>) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    // 不讓 AppKit 依 target 自動決定能不能按（啟用與否由 `MenuEntry` 決定）。
    menu.setAutoenablesItems(false);
    for (index, entry) in entries.iter().enumerate() {
        let (label, enabled, checked) = match entry {
            MenuEntry::Separator => {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            }
            MenuEntry::Item { label, enabled, .. } => (*label, *enabled, None),
            MenuEntry::Check { label, checked, enabled, .. } => (*label, *enabled, Some(*checked)),
        };
        // SAFETY: `qbtMenuAction:` 已經加到 target 的類別上（`install_methods`），簽名是 `(id, SEL, id)`。
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(label),
                Some(sel!(qbtMenuAction:)),
                &NSString::from_str(""),
            )
        };
        // SAFETY: target 是 NSApplication 的 delegate，整個程式執行期間都在。
        unsafe { item.setTarget(target) };
        item.setTag(index as isize);
        item.setEnabled(enabled);
        if let Some(checked) = checked {
            item.setState(if checked { NSControlStateValueOn } else { NSControlStateValueOff });
        }
        menu.addItem(&item);
    }
    menu
}

// ───────────────────────────── 加到 delegate 類別上的方法 ─────────────────────────────

/// `- (NSMenu *)applicationDockMenu:(NSApplication *)sender`：每次打開 Dock 選單時依目前狀態建立。
unsafe extern "C-unwind" fn dock_menu(this: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) -> *mut NSMenu {
    let Some(mtm) = MainThreadMarker::new() else { return std::ptr::null_mut() };
    let entries = menu_entries(&current_state());
    // SAFETY: AppKit 傳進來的 delegate，不是 null。
    let target = unsafe { this.as_ref() };
    let menu = build_menu(mtm, &entries, target);
    UI.with(|ui| {
        if let Some(ui) = ui.borrow_mut().as_mut() {
            ui.dock_entries = entries;
        }
    });
    Retained::autorelease_return(menu)
}

/// `- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender hasVisibleWindows:(BOOL)flag`：
/// 點 Dock 圖示時顯示主視窗（同原版 `handleDockClicked` → `activationRequested`）。
unsafe extern "C-unwind" fn dock_clicked(
    _this: *mut AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
    _visible: Bool,
) -> Bool {
    send(TrayEvent::ShowWindow);
    Bool::YES
}

/// `- (void)qbtMenuAction:(NSMenuItem *)sender`：Dock 選單的項目被按下。
unsafe extern "C-unwind" fn menu_action(_this: *mut AnyObject, _cmd: Sel, sender: *mut NSMenuItem) {
    // SAFETY: AppKit 傳進來的是按下的 NSMenuItem。
    let Some(item) = (unsafe { sender.as_ref() }) else { return };
    let index = item.tag();
    let event = UI.with(|ui| {
        let ui = ui.borrow();
        let entries = &ui.as_ref()?.dock_entries;
        match entries.get(usize::try_from(index).ok()?)? {
            MenuEntry::Item { event, .. } | MenuEntry::Check { event, .. } => Some(*event),
            MenuEntry::Separator => None,
        }
    });
    if let Some(event) = event {
        send(event);
    }
}

/// 方法的型別編碼字串（回傳值、self、_cmd、參數）。
pub fn type_encoding(ret: &Encoding, args: &[&Encoding]) -> CString {
    let mut s = format!("{ret}{}{}", <*mut AnyObject>::ENCODING, Sel::ENCODING);
    for a in args {
        s.push_str(&a.to_string());
    }
    CString::new(s).unwrap_or_default()
}

/// 在 delegate 的類別上加入（或換掉）三個方法。
fn install_methods(class: &AnyClass) {
    let object = <*mut AnyObject>::ENCODING;
    let methods: [(Sel, Imp, CString); 3] = [
        (
            sel!(applicationDockMenu:),
            // SAFETY: 只是把函式指標轉成 objc runtime 的 IMP 型別；呼叫時的簽名和 type encoding 相符。
            unsafe {
                std::mem::transmute::<
                    unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> *mut NSMenu,
                    Imp,
                >(dock_menu)
            },
            type_encoding(&object, &[&object]),
        ),
        (
            sel!(applicationShouldHandleReopen:hasVisibleWindows:),
            // SAFETY: 同上。
            unsafe {
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool, Imp>(
                    dock_clicked,
                )
            },
            type_encoding(&Bool::ENCODING, &[&object, &Bool::ENCODING]),
        ),
        (
            sel!(qbtMenuAction:),
            // SAFETY: 同上。
            unsafe {
                std::mem::transmute::<unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSMenuItem), Imp>(
                    menu_action,
                )
            },
            type_encoding(&Encoding::Void, &[&object]),
        ),
    ];
    for (sel, imp, types) in methods {
        // SAFETY: 上面每個函式的簽名都和 type encoding 相符。
        unsafe { replace_method(class, sel, imp, &types) };
    }
}

/// 在 `class` 加上一個方法；已經有的話換掉（同原版 overrideDockClickHandler）。
///
/// # Safety
/// `imp` 的簽名要和 `types` 相符。
pub unsafe fn replace_method(class: &AnyClass, sel: Sel, imp: Imp, types: &std::ffi::CStr) {
    // SAFETY: class 是已經註冊的類別；其他由呼叫的人保證。
    unsafe { objc2::ffi::class_replaceMethod(class as *const AnyClass as *mut AnyClass, sel, imp, types.as_ptr()) };
}

/// 主執行緒：裝上 Dock 的方法、建立選單列圖示。
fn setup(ready: std::sync::mpsc::Sender<Result<(), String>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        let _ = ready.send(Err("不在主執行緒".into()));
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(delegate) = app.delegate() else {
        let _ = ready.send(Err("找不到 NSApplication 的 delegate".into()));
        return;
    };
    let delegate: &AnyObject = delegate.as_ref();
    install_methods(delegate.class());

    // 選單列圖示（同原版 ItemView：方形、只有圖、選單只有速度那一行＋分隔線）。
    let status_item = NSStatusBar::systemStatusBar().statusItemWithLength(NSSquareStatusItemLength);
    if let Some(button) = status_item.button(mtm) {
        if let Some(icon) = status_icon() {
            button.setImage(Some(&icon));
        }
        button.setToolTip(Some(&NSString::from_str("qbt-rs")));
    }
    let state = current_state();
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    // SAFETY: 沒有 action 的停用項目，只顯示文字。
    let stats_item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(&stats_title(&state)),
            None,
            &NSString::from_str(""),
        )
    };
    stats_item.setEnabled(false);
    menu.addItem(&stats_item);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    status_item.setMenu(Some(&menu));

    UI.with(|ui| *ui.borrow_mut() = Some(MainUi { _status_item: status_item, stats_item, dock_entries: Vec::new() }));
    refresh(&state);
    let _ = ready.send(Ok(()));
}

pub(super) fn run() -> impl futures::Stream<Item = TrayMessage> {
    use futures::StreamExt;
    let (events, receiver) = futures::channel::mpsc::unbounded();
    let shared =
        Arc::new(Shared { state: Mutex::new(TrayState { window_visible: true, ..TrayState::default() }), events });
    let first = if SHARED.set(shared.clone()).is_err() {
        futures::future::Either::Left(futures::future::ready(TrayMessage::Unavailable("Dock 選單已經設定過了".into())))
    } else {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        DispatchQueue::main().exec_async(move || setup(ready_tx));
        // 主執行緒忙著跑 iced 的事件迴圈時，setup 會在下一輪執行；在別的執行緒等它完成。
        futures::future::Either::Right(async move {
            let result =
                tokio::task::spawn_blocking(move || ready_rx.recv().map_err(|e| e.to_string()).and_then(|r| r))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r);
            match result {
                Ok(()) => TrayMessage::Ready(TrayHandle { shared }),
                Err(e) => TrayMessage::Unavailable(e),
            }
        })
    };
    futures::stream::once(first).chain(receiver.map(TrayMessage::Event))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts() {
        let mut state = TrayState { download: "1.2 MiB/s".into(), upload: "0 B/s".into(), ..TrayState::default() };
        assert_eq!(stats_title(&state), "↓ 1.2 MiB/s · ↑ 0 B/s");
        assert_eq!(badge_text(&state), None);
        state.downloading = true;
        assert_eq!(badge_text(&state).as_deref(), Some("↓1.2 MiB/s"));
    }
}
