// qbt-rs — macOS 交給程式的事件：從 Finder、瀏覽器開啟 torrent，以及「結束」
// SPDX-License-Identifier: GPL-3.0-or-later
//
// macOS 開啟檔案與網址不是放在命令列上，而是呼叫 NSApplication delegate 的 `application:openURLs:`；
// ⌘Q 與 Dock 的「結束」呼叫 `applicationShouldTerminate:`。delegate 是 winit 的，沒有這兩個方法，所以和
// tray_macos.rs 一樣用 objc runtime 加上去。程式還沒開就點檔案時，事件在啟動過程中就會送來，因此要在
// 「即將完成啟動」的通知裡加，不能等到視窗開好。

use std::sync::{Mutex, OnceLock};

use iced::futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{msg_send, sel, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationWillFinishLaunchingNotification};
use objc2_foundation::{NSAppleEventManager, NSArray, NSNotificationCenter, NSURL};

/// 系統要求程式做的事。
#[derive(Clone, Debug)]
pub enum Request {
    /// 開啟這些檔案（`file://` 網址）或磁力連結。
    Open(Vec<String>),
    /// 使用者選了「結束」。
    Quit,
}

static SENDER: OnceLock<UnboundedSender<Request>> = OnceLock::new();
/// 啟動時就收到的事件先留在這裡，等 App 開始訂閱。
static RECEIVER: Mutex<Option<UnboundedReceiver<Request>>> = Mutex::new(None);

fn send(request: Request) {
    if let Some(sender) = SENDER.get() {
        let _ = sender.unbounded_send(request);
    }
}

/// 開視窗之前呼叫一次。
pub fn install() {
    let (sender, receiver) = unbounded();
    if SENDER.set(sender).is_err() {
        return;
    }
    *RECEIVER.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(receiver);
    let block = block2::RcBlock::new(|_| add_methods());
    // SAFETY: 沒有指定佇列，通知在發送的執行緒（主執行緒）處理；block 只用全域的資料。
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSApplicationWillFinishLaunchingNotification),
            None,
            None,
            &block,
        )
    };
    // 整個程式執行期間都要在。
    std::mem::forget(observer);
}

pub fn subscription() -> iced::Subscription<Request> {
    iced::Subscription::run(|| {
        use iced::futures::{stream, StreamExt};
        let receiver = RECEIVER.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
        receiver.map_or_else(|| stream::empty().boxed(), StreamExt::boxed)
    })
}

fn add_methods() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let Some(delegate) = NSApplication::sharedApplication(mtm).delegate() else { return };
    let delegate: &AnyObject = delegate.as_ref();
    let class = delegate.class();
    let object = <*mut AnyObject>::ENCODING;
    // SAFETY: 函式的簽名和 type encoding 相符；兩個方法 winit 都沒有實作，是新增不是換掉。
    unsafe {
        let open = std::mem::transmute::<OpenUrls, objc2::runtime::Imp>(open_urls);
        let types = crate::tray::type_encoding(&Encoding::Void, &[&object, &object]);
        crate::tray::replace_method(class, sel!(application:openURLs:), open, &types);
        let quit = std::mem::transmute::<ShouldTerminate, objc2::runtime::Imp>(should_terminate);
        let types = crate::tray::type_encoding(&usize::ENCODING, &[&object]);
        crate::tray::replace_method(class, sel!(applicationShouldTerminate:), quit, &types);
    }
}

type OpenUrls = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut NSArray<NSURL>);
type ShouldTerminate = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

/// `- (void)application:(NSApplication *)app openURLs:(NSArray<NSURL *> *)urls`
unsafe extern "C-unwind" fn open_urls(_: *mut AnyObject, _: Sel, _: *mut AnyObject, urls: *mut NSArray<NSURL>) {
    // SAFETY: AppKit 傳進來的陣列，呼叫期間有效。
    let Some(urls) = (unsafe { urls.as_ref() }) else { return };
    send(Request::Open(urls.iter().filter_map(|url| url.absoluteString().map(|s| s.to_string())).collect()));
}

/// `- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender`
///
/// 預設會立刻結束，來不及停止引擎，已經下載、還沒記錄的進度會不見。所以先取消，改走 App 自己的結束流程
/// （停好引擎才結束）。系統要登出或關機時不能取消（整個關機會被中止），直接照做。
unsafe extern "C-unwind" fn should_terminate(_: *mut AnyObject, _: Sel, _: *mut AnyObject) -> usize {
    const CANCEL: usize = 0;
    const NOW: usize = 1;
    // kAEQuitReason：登出、重新開機、關機時才有。
    const QUIT_REASON: u32 = u32::from_be_bytes(*b"why?");
    let by_system = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent().is_some_and(|event| {
        // SAFETY: `- (NSAppleEventDescriptor *)attributeDescriptorForKeyword:(AEKeyword)keyword`，AEKeyword 是 u32。
        let reason: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*event, attributeDescriptorForKeyword: QUIT_REASON] };
        reason.is_some()
    });
    if by_system {
        return NOW;
    }
    send(Request::Quit);
    CANCEL
}
