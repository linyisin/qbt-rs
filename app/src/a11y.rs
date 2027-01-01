// qbt-rs — 螢幕閱讀器（Orca、NVDA、朗讀程式、VoiceOver）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// iced 0.14 沒有無障礙支援。這裡自己接上 AccessKit（Windows 的 UIA、macOS 的 NSAccessibility、Linux 的 AT-SPI）：
//   1. 視窗顯示之前掛上 AccessKit。沒有螢幕閱讀器時什麼都不做。
//   2. 螢幕閱讀器開始問的時候收到 `Event::Activated`，之後每次處理完訊息，用一次 iced 的 operation 走過元件樹，
//      產生無障礙樹（a11y/tree.rs）交給它。
//   3. 螢幕閱讀器要求按下或移到某個元件時收到 `Event::Action`，再用 operation 找到那個元件。

pub mod tree;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use accesskit::{Action, ActionHandler, ActionRequest, ActivationHandler, TreeUpdate};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

#[derive(Clone, Debug)]
pub enum Event {
    /// 螢幕閱讀器開始使用：需要整棵樹。
    Activated,
    Action(tree::Target),
    /// 視窗取得或失去鍵盤焦點。
    Focused(bool),
    /// 螢幕的縮放比例。
    Scale(f32),
    /// 走完元件樹的結果。
    Tree(TreeUpdate),
}

type Channel = (UnboundedSender<Event>, Mutex<Option<UnboundedReceiver<Event>>>);

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (sender, receiver) = unbounded_channel();
        (sender, Mutex::new(Some(receiver)))
    })
}

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// 有沒有螢幕閱讀器在用。
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn subscription() -> iced::Subscription<Event> {
    use iced::window;
    let window = iced::event::listen_with(|event, _, _| match event {
        iced::Event::Window(window::Event::Focused) => Some(Event::Focused(true)),
        iced::Event::Window(window::Event::Unfocused) => Some(Event::Focused(false)),
        iced::Event::Window(window::Event::Rescaled(scale)) => Some(Event::Scale(scale)),
        _ => None,
    });
    let requests = iced::Subscription::run(|| {
        use iced::futures::SinkExt;
        iced::stream::channel(16, async |mut output| {
            let receiver = channel().1.lock().ok().and_then(|mut r| r.take());
            let Some(mut events) = receiver else { return };
            while let Some(event) = events.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        })
    });
    iced::Subscription::batch([window, requests])
}

struct Handler;

impl ActivationHandler for Handler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        // 樹要由 iced 走過元件才有，稍後再交。
        ACTIVE.store(true, Ordering::Relaxed);
        let _ = channel().0.send(Event::Activated);
        None
    }
}

impl ActionHandler for Handler {
    fn do_action(&mut self, request: ActionRequest) {
        let press = match request.action {
            Action::Click => true,
            Action::Focus => false,
            _ => return,
        };
        let _ = channel().0.send(Event::Action(tree::Target { node: request.target_node.0, press }));
    }
}

#[cfg(target_os = "linux")]
impl accesskit::DeactivationHandler for Handler {
    fn deactivate_accessibility(&mut self) {
        ACTIVE.store(false, Ordering::Relaxed);
    }
}

#[cfg(target_os = "linux")]
type Adapter = accesskit_unix::Adapter;
#[cfg(windows)]
type Adapter = accesskit_windows::SubclassingAdapter;
#[cfg(target_os = "macos")]
type Adapter = accesskit_macos::SubclassingAdapter;

thread_local! {
    /// 視窗屬於主執行緒，iced 也在主執行緒呼叫 `update` 與 `window::run`。
    static ADAPTER: RefCell<Option<Adapter>> = const { RefCell::new(None) };
}

/// 掛到視窗上。一定要在視窗顯示之前（Windows 與 macOS 的要求）。
pub fn attach(window: &dyn iced::window::Window) {
    let adapter = new_adapter(window);
    ADAPTER.with_borrow_mut(|slot| *slot = adapter);
}

/// 視窗關掉了。
pub fn detach() {
    ADAPTER.with_borrow_mut(|slot| *slot = None);
    ACTIVE.store(false, Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
fn new_adapter(_window: &dyn iced::window::Window) -> Option<Adapter> {
    Some(Adapter::new(Handler, Handler, Handler))
}

#[cfg(windows)]
fn new_adapter(window: &dyn iced::window::Window) -> Option<Adapter> {
    use iced::window::raw_window_handle::RawWindowHandle;
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else { return None };
    let hwnd = accesskit_windows::HWND(handle.hwnd.get() as *mut _);
    Some(Adapter::new(hwnd, Handler, Handler))
}

#[cfg(target_os = "macos")]
fn new_adapter(window: &dyn iced::window::Window) -> Option<Adapter> {
    use iced::window::raw_window_handle::RawWindowHandle;
    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else { return None };
    // SAFETY：視窗還開著，`ns_view` 是它的 NSView；這裡在主執行緒。
    Some(unsafe { Adapter::new(handle.ns_view.as_ptr(), Handler, Handler) })
}

/// 把新的樹交給螢幕閱讀器。
pub fn show(update: TreeUpdate) {
    ADAPTER.with_borrow_mut(|slot| {
        let Some(adapter) = slot else { return };
        #[cfg(target_os = "linux")]
        adapter.update_if_active(|| update);
        #[cfg(not(target_os = "linux"))]
        if let Some(events) = adapter.update_if_active(|| update) {
            events.raise();
        }
    });
}

/// 視窗取得或失去鍵盤焦點。Windows 由 AccessKit 自己處理。
pub fn window_focused(focused: bool) {
    #[cfg(windows)]
    let _ = focused;
    #[cfg(not(windows))]
    ADAPTER.with_borrow_mut(|slot| {
        let Some(adapter) = slot else { return };
        #[cfg(target_os = "linux")]
        adapter.update_window_focus_state(focused);
        #[cfg(target_os = "macos")]
        if let Some(events) = adapter.update_view_focus_state(focused) {
            events.raise();
        }
    });
}
