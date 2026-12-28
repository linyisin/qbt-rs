// qbt-rs — 通知區域圖示的 Windows 實作
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 用 Win32 的 Shell_NotifyIconW（windows-sys）：一個只收訊息的隱藏視窗（HWND_MESSAGE）在自己的執行緒
// 跑訊息迴圈，圖示的滑鼠事件送到這個視窗。行為同 Linux 版與 qBittorrent：左鍵切換顯示／隱藏，
// 右鍵開選單（`menu_entries`），tooltip 是下載／上傳速度兩行。
//
// 這個平台在開發機上只做過型別檢查（cargo check --target x86_64-pc-windows-gnu），沒有實際執行。

use super::*;
use std::sync::{Arc, Mutex, OnceLock};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, HWND_MESSAGE, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

/// 圖示送來的滑鼠事件。
const WM_TRAY: u32 = WM_APP + 1;
/// App 改了狀態：更新 tooltip。
const WM_REFRESH: u32 = WM_APP + 2;
/// 通知區域圖示的大小（小圖示）。
const ICON_SIZE: u32 = 32;

/// 訊息迴圈與 App 共用的資料（只有一個圖示）。
struct Shared {
    state: Mutex<TrayState>,
    events: futures::channel::mpsc::UnboundedSender<TrayEvent>,
}

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// 更新圖示用的把手。HWND 不能跨執行緒傳，存成整數，只拿來 PostMessageW。
#[derive(Clone)]
pub struct TrayHandle {
    hwnd: isize,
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
            *s = state;
        }
        // SAFETY: 視窗屬於訊息迴圈執行緒；PostMessageW 可以從任何執行緒呼叫，視窗不在了也只是失敗。
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_REFRESH, 0, 0);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 寫進固定長度的 UTF-16 欄位（超過就截斷，保留結尾的 0）。
fn fill(dest: &mut [u16], text: &str) {
    let src: Vec<u16> = text.encode_utf16().take(dest.len() - 1).collect();
    dest[..src.len()].copy_from_slice(&src);
    dest[src.len()] = 0;
}

fn notify_data(hwnd: HWND, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    fill(&mut data.szTip, tooltip);
    data
}

/// 應用程式圖示 → HICON（32 位元 BGRA，AND 遮罩全 0，透明度用 alpha）。
fn make_icon() -> HICON {
    let rgba = icon_rgba(ICON_SIZE);
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; (ICON_SIZE * ICON_SIZE / 8) as usize];
    // SAFETY: 兩個緩衝區的大小符合 ICON_SIZE × ICON_SIZE、1 與 32 位元。
    unsafe {
        CreateIcon(
            GetModuleHandleW(std::ptr::null()),
            ICON_SIZE as i32,
            ICON_SIZE as i32,
            1,
            32,
            mask.as_ptr(),
            bgra.as_ptr(),
        )
    }
}

fn send(event: TrayEvent) {
    if let Some(shared) = SHARED.get() {
        let _ = shared.events.unbounded_send(event);
    }
}

/// 在游標位置開右鍵選單，回傳選到的項目。
fn show_menu(hwnd: HWND) {
    let Some(shared) = SHARED.get() else { return };
    let state = shared.state.lock().map(|s| s.clone()).unwrap_or_default();
    let entries = menu_entries(&state);
    // SAFETY: 選單在這個函式裡建立、使用、銷毀；字串在 AppendMenuW 時複製。
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        for (index, entry) in entries.iter().enumerate() {
            let id = index + 1;
            match entry {
                MenuEntry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
                MenuEntry::Item { label, enabled, .. } => {
                    let flags = MF_STRING | if *enabled { 0 } else { MF_GRAYED };
                    let text = wide(label);
                    AppendMenuW(menu, flags, id, text.as_ptr());
                }
                MenuEntry::Check { label, checked, enabled, .. } => {
                    let flags =
                        MF_STRING | if *checked { MF_CHECKED } else { 0 } | if *enabled { 0 } else { MF_GRAYED };
                    let text = wide(label);
                    AppendMenuW(menu, flags, id, text.as_ptr());
                }
            }
        }
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // 不先 SetForegroundWindow 的話，點選單外面選單不會關（Shell_NotifyIcon 文件的說明）。
        SetForegroundWindow(hwnd);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        DestroyMenu(menu);
        let chosen = chosen as usize;
        if chosen > 0 {
            match entries.get(chosen - 1) {
                Some(MenuEntry::Item { event, .. } | MenuEntry::Check { event, .. }) => send(*event),
                _ => {}
            }
        }
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            // 舊版的回呼格式（沒有設 NOTIFYICON_VERSION_4）：lparam 是滑鼠訊息。
            match lparam as u32 {
                WM_LBUTTONUP => send(TrayEvent::ToggleWindow),
                WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: 結束這個執行緒的訊息迴圈。
            unsafe { PostQuitMessage(0) };
            0
        }
        // SAFETY: 其他訊息交給預設處理。
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 建立隱藏視窗與圖示，跑訊息迴圈（在自己的執行緒）。
fn message_loop(ready: std::sync::mpsc::Sender<Result<isize, String>>) {
    let class = wide("qbt-rs-tray");
    // SAFETY: 標準的 Win32 視窗建立流程；字串在呼叫期間有效。
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(Err("無法建立通知區域的訊息視窗".into()));
            return;
        }
        let icon = make_icon();
        let tooltip = SHARED.get().and_then(|s| s.state.lock().ok().map(|s| s.tooltip())).unwrap_or_default();
        let data = notify_data(hwnd, icon, &format!("qbt-rs\n{tooltip}"));
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            let _ = ready.send(Err("無法在通知區域加入圖示".into()));
            return;
        }
        let _ = ready.send(Ok(hwnd as isize));
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_REFRESH {
                let tooltip = SHARED.get().and_then(|s| s.state.lock().ok().map(|s| s.tooltip())).unwrap_or_default();
                let data = notify_data(hwnd, icon, &format!("qbt-rs\n{tooltip}"));
                Shell_NotifyIconW(NIM_MODIFY, &data);
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

pub(super) fn run() -> impl futures::Stream<Item = TrayMessage> {
    use futures::StreamExt;
    let (events, receiver) = futures::channel::mpsc::unbounded();
    let shared =
        Arc::new(Shared { state: Mutex::new(TrayState { window_visible: true, ..TrayState::default() }), events });
    let first = if SHARED.set(shared.clone()).is_err() {
        TrayMessage::Unavailable("通知區域圖示已經建立過了".into())
    } else {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("qbt-rs-tray".into())
            .spawn(move || message_loop(ready_tx))
            .map_err(|e| e.to_string())
            .and_then(|_| ready_rx.recv().map_err(|e| e.to_string()).and_then(|r| r))
            .map_or_else(TrayMessage::Unavailable, |hwnd| TrayMessage::Ready(TrayHandle { hwnd, shared }))
    };
    futures::stream::once(async move { first }).chain(receiver.map(TrayMessage::Event))
}
