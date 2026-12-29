// qbt-rs — 各平台做法不同的小事：快捷鍵的寫法、範例路徑、開啟網址、主控台視窗
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 比較大的平台程式碼各有自己的檔案：tray*.rs（通知區域）、instance.rs（只執行一份）、install/（安裝）、
// macos_events.rs（從 Finder 開檔、結束）、power.rs（關機）、backend/disk.rs（可用空間）。

use std::borrow::Cow;

use iced::keyboard::{key::Named, Key, Modifiers};

/// 說明文字裡的快捷鍵換成這個平台的寫法：macOS 的 Ctrl 是 ⌘（iced 的 `Modifiers::command()`）。
/// 內嵌的字型沒有 ⌥ 與 ⌫，所以只換 Ctrl，Alt 寫成 Option。
pub fn shortcuts(text: &str) -> Cow<'_, str> {
    if cfg!(target_os = "macos") {
        macos_shortcuts(text)
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_shortcuts(text: &str) -> Cow<'_, str> {
    if !(text.contains("Ctrl") || text.contains("Alt+")) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("Ctrl", "⌘").replace("Alt+", "Option+"))
}

/// macOS 鍵盤的「delete」鍵是 Backspace：照 qBittorrent `Utils::KeySequence`，Backspace 是移除，
/// ⌘Backspace 是連檔案一起移除（其他平台是 Delete 與 Shift+Delete）。
pub fn normalize_key(key: Key, modifiers: Modifiers) -> (Key, Modifiers) {
    if cfg!(target_os = "macos") {
        macos_key(key, modifiers)
    } else {
        (key, modifiers)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_key(key: Key, modifiers: Modifiers) -> (Key, Modifiers) {
    if key != Key::Named(Named::Backspace) {
        return (key, modifiers);
    }
    let modifiers = if modifiers.logo() { Modifiers::SHIFT } else { modifiers };
    (Key::Named(Named::Delete), modifiers)
}

/// 輸入框提示與錯誤訊息裡的範例路徑。`rest` 用 `/` 分隔，例如 `下載/影片`。
pub fn example_path(rest: &str) -> String {
    if cfg!(windows) {
        format!("D:\\{}", rest.replace('/', "\\"))
    } else if cfg!(target_os = "macos") {
        format!("/Users/使用者/{rest}")
    } else {
        format!("/home/使用者/{rest}")
    }
}

/// 「外部程式」欄位的範例命令：跳出一則通知。
pub fn example_command(title: &str) -> String {
    if cfg!(windows) {
        format!("C:\\Tools\\notify.exe \"{title}\" \"%N\"")
    } else if cfg!(target_os = "macos") {
        "/usr/bin/say \"%N\"".to_string()
    } else {
        format!("/usr/bin/notify-send \"{title}\" \"%N\"")
    }
}

/// 用系統預設的瀏覽器開啟網址。呼叫的人要先確認是 http(s)。
pub fn open_url(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
        let (verb, url) = (wide("open"), wide(url));
        let null = std::ptr::null();
        // SAFETY: 字串都以 0 結尾，呼叫期間有效。
        let result =
            unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), null, null, SW_SHOWNORMAL) };
        // 文件：大於 32 是成功。
        if result as usize > 32 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(program).arg(url).spawn().map(crate::autorun::reap)
    }
}

/// 系統要程式結束：電腦關機、登出（SIGTERM），或在終端機按 Ctrl+C（SIGINT），同 qBittorrent 的
/// `signalhandler`。不處理的話程式會直接消失，還沒存的下載進度要重新下載、再寫一次硬碟。
#[cfg(unix)]
pub fn termination() -> iced::Subscription<()> {
    use iced::futures::SinkExt;
    use tokio::signal::unix::{signal, SignalKind};
    iced::Subscription::run(|| {
        iced::stream::channel(1, async |mut output| {
            let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
                return;
            };
            loop {
                tokio::select! {
                    _ = term.recv() => {}
                    _ = int.recv() => {}
                }
                if output.send(()).await.is_err() {
                    return;
                }
            }
        })
    })
}

/// 叫醒事件迴圈用的函式；要在主執行緒呼叫，拿到的函式可以在別的執行緒用。
///
/// winit 0.30 在 Windows 上有個問題：在「準備等待」的那一步要求結束時，它不會檢查就開始等下一個視窗訊息
/// （`wait_for_messages`）。視窗都關掉之後不會再有訊息，程式就一直留在背景。送一個空訊息它就會醒來結束。
pub fn event_loop_waker() -> impl Fn() + Send + 'static {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_NULL};
        // SAFETY: 沒有參數。
        let main_thread = unsafe { GetCurrentThreadId() };
        move || {
            // SAFETY: 沒有指標參數；執行緒已經結束時只會失敗。
            unsafe { PostThreadMessageW(main_thread, WM_NULL, 0, 0) };
        }
    }
    #[cfg(not(windows))]
    || {}
}

/// 執行外部程式時不要跳出黑色的主控台視窗（只有 Windows 會）。
pub trait NoConsole {
    fn no_console(&mut self) -> &mut Self;
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

impl NoConsole for std::process::Command {
    fn no_console(&mut self) -> &mut Self {
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(self, CREATE_NO_WINDOW);
        self
    }
}

impl NoConsole for tokio::process::Command {
    fn no_console(&mut self) -> &mut Self {
        #[cfg(windows)]
        self.creation_flags(CREATE_NO_WINDOW);
        self
    }
}

/// 以 0 結尾的 UTF-16 字串。
#[cfg(windows)]
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 有沒有主控台可以印文字。
static CONSOLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Windows 的發佈版是視窗程式，沒有自己的主控台：從命令列執行時接上那一個，`--help` 才看得到。
pub fn attach_console() {
    #[cfg(all(windows, not(debug_assertions)))]
    {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        // SAFETY: 沒有指標參數；失敗（不是從命令列執行）時回傳 0。
        let attached = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0;
        CONSOLE.store(attached, std::sync::atomic::Ordering::Relaxed);
    }
}

/// 開視窗之前給使用者看的訊息：有主控台就印出來，沒有（在 Windows 上點兩下執行）就跳出訊息視窗。
pub fn show_message(text: &str, is_error: bool) {
    if !CONSOLE.load(std::sync::atomic::Ordering::Relaxed) {
        message_box(text, is_error);
    } else if is_error {
        eprintln!("{text}");
    } else {
        println!("{text}");
    }
}

#[cfg(windows)]
fn message_box(text: &str, is_error: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION};
    let (text, title) = (wide(text), wide("qbt-rs"));
    let icon = if is_error { MB_ICONERROR } else { MB_ICONINFORMATION };
    // SAFETY: 字串都以 0 結尾，呼叫期間有效。
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), icon) };
}

#[cfg(not(windows))]
fn message_box(_text: &str, _is_error: bool) {}

/// 測試用：把 `/a/b` 寫成這個平台的完整路徑（Windows 上 `/a/b` 不算完整路徑）。
#[cfg(test)]
pub fn abs(path: &str) -> String {
    if cfg!(windows) {
        format!("C:{}", path.replace('/', "\\"))
    } else {
        path.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_shortcut_texts() {
        assert_eq!(macos_shortcuts("新增（Ctrl+Shift+O）"), "新增（⌘+Shift+O）");
        assert_eq!(macos_shortcuts("Alt+O"), "Option+O");
        assert_eq!(macos_shortcuts("F2"), "F2");
        if !cfg!(target_os = "macos") {
            assert_eq!(shortcuts("Ctrl+O"), "Ctrl+O");
        }
    }

    #[test]
    fn macos_backspace_removes() {
        let backspace = Key::Named(Named::Backspace);
        let delete = Key::Named(Named::Delete);
        assert_eq!(macos_key(backspace.clone(), Modifiers::empty()), (delete.clone(), Modifiers::empty()));
        assert_eq!(macos_key(backspace, Modifiers::LOGO), (delete, Modifiers::SHIFT), "⌘⌫：連檔案一起移除");
        let a = Key::Character("a".into());
        assert_eq!(macos_key(a.clone(), Modifiers::LOGO), (a, Modifiers::LOGO));
    }

    #[test]
    fn example_paths_are_absolute() {
        let path = example_path("下載/影片");
        assert!(std::path::Path::new(&path).is_absolute(), "{path}");
        assert!(path.ends_with("影片"));
    }
}
