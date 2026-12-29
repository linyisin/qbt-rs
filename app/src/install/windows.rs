// qbt-rs — Windows 安裝／移除：裝到 %LOCALAPPDATA%\Programs\qbt-rs，不需要系統管理員權限
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 檔案關聯照 Microsoft「Default Programs」與「Application Registration」文件，全部寫在
// HKEY_CURRENT_USER：一個 .torrent 的類型、一個磁力連結的類型，以及「設定 → 預設應用程式」看得到的
// Capabilities。Windows 10 以後，已經有預設程式的類型只能由使用者在設定裡改，程式不能代替他改。

use super::{copy_binary, write_file, Action, DOCS};
use std::path::{Path, PathBuf};

const FILE_TYPE: &str = "qbt-rs.File.Torrent";
const URL_TYPE: &str = "qbt-rs.Url.Magnet";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\qbt-rs";
const REGISTERED: &str = r"Software\RegisteredApplications";

/// 登錄檔（HKEY_CURRENT_USER）的一個值。`name` 空的是「(預設值)」。
#[derive(Debug, PartialEq, Eq)]
struct Value {
    key: String,
    name: &'static str,
    data: String,
}

/// 檔案放在哪裡。
struct Paths {
    dir: PathBuf,
    shortcut: PathBuf,
}

impl Paths {
    fn from_env() -> Result<Paths, String> {
        let var = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .ok_or(format!("環境變數 {name} 沒有設定"))
        };
        Ok(Paths {
            dir: var("LOCALAPPDATA")?.join("Programs").join("qbt-rs"),
            shortcut: var("APPDATA")?.join(r"Microsoft\Windows\Start Menu\Programs\qbt-rs.lnk"),
        })
    }

    fn exe(&self) -> PathBuf {
        self.dir.join("qbt-rs.exe")
    }
}

pub fn run(action: Action, exe: &Path) -> Result<Vec<String>, String> {
    let paths = Paths::from_env()?;
    match action {
        Action::Install { set_default } => install(&paths, exe, set_default),
        Action::Uninstall => Ok(uninstall(&paths)),
    }
}

fn install(paths: &Paths, from: &Path, set_default: bool) -> Result<Vec<String>, String> {
    let exe = paths.exe();
    copy_binary(from, &exe)?;
    for (name, text) in DOCS {
        write_file(&paths.dir.join(name), text.as_bytes())?;
    }
    if let Some(dir) = paths.shortcut.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("無法建立 {}（{e}）", dir.display()))?;
    }
    system::create_shortcut(&paths.shortcut, &exe).map_err(|e| format!("無法建立開始選單的捷徑（{e}）"))?;
    let exe = exe.to_str().ok_or("安裝路徑有 Windows 不支援的字元")?;
    for value in registry_values(exe, &paths.dir.display().to_string(), set_default) {
        system::set_value(&value).map_err(|e| format!("無法寫入登錄檔 HKEY_CURRENT_USER\\{}（{e}）", value.key))?;
    }
    system::notify_associations_changed();
    let mut said = vec![format!("已安裝：{exe}"), "開始選單：qbt-rs".to_string()];
    if set_default {
        said.push(
            "如果 .torrent 檔或磁力連結還是用別的程式開啟，請到「設定 → 應用程式 → 預設應用程式 → qbt-rs」選取".into(),
        );
    }
    Ok(said)
}

/// 要寫的所有值。
fn registry_values(exe: &str, dir: &str, set_default: bool) -> Vec<Value> {
    let mut values = Vec::new();
    let mut set =
        |key: String, name: &'static str, data: &str| values.push(Value { key, name, data: data.to_string() });
    let classes = |name: &str| format!(r"Software\Classes\{name}");
    // `--` 之後的都當作要加入的 torrent：網址裡就算有引號，也不能變成別的選項。
    let command = format!("\"{exe}\" -- \"%1\"");
    let icon = format!("\"{exe}\",0");

    let mut types = vec![(classes(FILE_TYPE), "BitTorrent 種子檔", false), (classes(URL_TYPE), "URL:磁力連結", true)];
    if set_default {
        set(classes(".torrent"), "", FILE_TYPE);
        types.push((classes("magnet"), "URL:磁力連結", true));
    }
    for (key, title, is_url) in types {
        set(key.clone(), "", title);
        if is_url {
            set(key.clone(), "URL Protocol", "");
        }
        set(format!(r"{key}\DefaultIcon"), "", &icon);
        set(format!(r"{key}\shell\open\command"), "", &command);
    }
    set(classes(r".torrent\OpenWithProgids"), FILE_TYPE, "");

    let capabilities = r"Software\qbt-rs\Capabilities";
    set(capabilities.into(), "ApplicationName", "qbt-rs");
    set(capabilities.into(), "ApplicationDescription", "BitTorrent 用戶端");
    set(format!(r"{capabilities}\FileAssociations"), ".torrent", FILE_TYPE);
    set(format!(r"{capabilities}\URLAssociations"), "magnet", URL_TYPE);
    set(REGISTERED.into(), "qbt-rs", capabilities);

    // 「設定 → 應用程式」裡的移除。
    set(UNINSTALL_KEY.into(), "DisplayName", "qbt-rs");
    set(UNINSTALL_KEY.into(), "DisplayVersion", env!("CARGO_PKG_VERSION"));
    set(UNINSTALL_KEY.into(), "Publisher", "qbt-rs");
    set(UNINSTALL_KEY.into(), "DisplayIcon", exe);
    set(UNINSTALL_KEY.into(), "InstallLocation", dir);
    set(UNINSTALL_KEY.into(), "UninstallString", &format!("\"{exe}\" --uninstall"));
    values
}

fn uninstall(paths: &Paths) -> Vec<String> {
    let mut said = Vec::new();
    let mut check = |what: String, result: std::io::Result<()>| match result {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => said.push(format!("無法刪除 {what}（{e}），請自己刪除")),
        _ => {}
    };
    for key in [
        format!(r"Software\Classes\{FILE_TYPE}"),
        format!(r"Software\Classes\{URL_TYPE}"),
        r"Software\qbt-rs".to_string(),
        UNINSTALL_KEY.to_string(),
    ] {
        check(key.clone(), system::delete_tree(&key));
    }
    check("登錄檔的 RegisteredApplications".into(), system::delete_value(REGISTERED, "qbt-rs"));
    check(".torrent 的開啟方式".into(), system::delete_value(r"Software\Classes\.torrent\OpenWithProgids", FILE_TYPE));
    // 預設程式還是我們時才拿掉，之後裝的別的程式不動。
    if system::get_value(r"Software\Classes\.torrent", "").as_deref() == Some(FILE_TYPE) {
        check(".torrent 的預設程式".into(), system::delete_value(r"Software\Classes\.torrent", ""));
    }
    if system::get_value(r"Software\Classes\magnet\shell\open\command", "")
        .is_some_and(|c| c.starts_with(&format!("\"{}\"", paths.exe().display())))
    {
        check("磁力連結的預設程式".into(), system::delete_tree(r"Software\Classes\magnet"));
    }
    system::notify_associations_changed();

    let mut remove = |path: &Path| check(path.display().to_string(), std::fs::remove_file(path));
    remove(&paths.shortcut);
    for (name, _) in DOCS {
        remove(&paths.dir.join(name));
    }
    let _ = std::fs::remove_file(paths.exe().with_extension("old"));
    // 移除程式本身通常就是裝好的那一份：執行中的程式不能刪，但可以移到暫存資料夾，由系統之後清掉。
    if std::fs::remove_file(paths.exe()).is_err() && paths.exe().exists() {
        let aside = std::env::temp_dir().join(format!("qbt-rs-{}.old", std::process::id()));
        check(paths.exe().display().to_string(), std::fs::rename(paths.exe(), aside));
    }
    // 資料夾空了才刪（使用者自己放的檔案不動）。
    let _ = std::fs::remove_dir(&paths.dir);
    said.push(r"已移除 qbt-rs。下載的檔案與 qbt-rs 的資料（%APPDATA%\qbt-rs）都還在，不需要的話請自己刪除".into());
    said
}

/// 呼叫 Windows API 的部分。
#[cfg(windows)]
mod system {
    use super::Value;
    use crate::platform::wide;
    use std::io::{Error, Result};
    use std::path::Path;
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };
    use windows_sys::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

    fn check(code: u32) -> Result<()> {
        if code == 0 {
            Ok(())
        } else {
            Err(Error::from_raw_os_error(code as i32))
        }
    }

    pub fn set_value(value: &Value) -> Result<()> {
        let (key, name, data) = (wide(&value.key), wide(value.name), wide(&value.data));
        // SAFETY: 字串都以 0 結尾、呼叫期間有效；長度是 data 的 bytes 數（含結尾的 0）。
        check(unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
    }

    pub fn get_value(key: &str, name: &str) -> Option<String> {
        let (key, name) = (wide(key), wide(name));
        let mut data = [0u16; 1024];
        let mut bytes = std::mem::size_of_val(&data) as u32;
        // SAFETY: 緩衝區的大小照實傳入；RRF_RT_REG_SZ 保證結果以 0 結尾。
        let code = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let len = (bytes as usize / 2).saturating_sub(1).min(data.len());
        (code == 0).then(|| String::from_utf16_lossy(&data[..len]))
    }

    pub fn delete_value(key: &str, name: &str) -> Result<()> {
        let (key, name) = (wide(key), wide(name));
        // SAFETY: 字串都以 0 結尾、呼叫期間有效。
        check(unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) })
    }

    pub fn delete_tree(key: &str) -> Result<()> {
        let path = wide(key);
        // SAFETY: 同上。
        check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) })
    }

    pub fn create_shortcut(shortcut: &Path, exe: &Path) -> windows::core::Result<()> {
        // SAFETY: 標準的 COM 用法；物件離開範圍時自動釋放。
        unsafe {
            // 已經初始化過也沒關係。
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(exe))?;
            link.SetDescription(&HSTRING::from("BitTorrent 用戶端"))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(shortcut), true)
        }
    }

    /// 讓檔案總管重新讀檔案關聯。
    pub fn notify_associations_changed() {
        // SAFETY: SHCNF_IDLIST 時兩個指標可以是 null。
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, std::ptr::null(), std::ptr::null()) };
    }
}

/// 其他平台只編譯來跑單元測試，不會呼叫。
#[cfg(not(windows))]
mod system {
    use super::Value;
    use std::io::Result;
    use std::path::Path;

    pub fn set_value(_: &Value) -> Result<()> {
        Ok(())
    }
    pub fn get_value(_: &str, _: &str) -> Option<String> {
        None
    }
    pub fn delete_value(_: &str, _: &str) -> Result<()> {
        Ok(())
    }
    pub fn delete_tree(_: &str) -> Result<()> {
        Ok(())
    }
    pub fn create_shortcut(shortcut: &Path, _exe: &Path) -> Result<()> {
        std::fs::write(shortcut, b"")
    }
    pub fn notify_associations_changed() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_layout() {
        let values = registry_values(r"C:\我的 程式\qbt-rs.exe", r"C:\我的 程式", true);
        let get =
            |key: &str, name: &str| values.iter().find(|v| v.key == key && v.name == name).map(|v| v.data.as_str());
        let command = r#""C:\我的 程式\qbt-rs.exe" -- "%1""#;
        assert_eq!(get(r"Software\Classes\.torrent", ""), Some(FILE_TYPE));
        assert_eq!(get(r"Software\Classes\qbt-rs.File.Torrent\shell\open\command", ""), Some(command));
        assert_eq!(get(r"Software\Classes\magnet\shell\open\command", ""), Some(command));
        assert_eq!(get(r"Software\Classes\magnet", "URL Protocol"), Some(""));
        assert_eq!(get(REGISTERED, "qbt-rs"), Some(r"Software\qbt-rs\Capabilities"));
        assert_eq!(get(UNINSTALL_KEY, "UninstallString"), Some(r#""C:\我的 程式\qbt-rs.exe" --uninstall"#));

        let values = registry_values("x", "y", false);
        assert!(
            !values.iter().any(|v| v.key.starts_with(r"Software\Classes\magnet")
                || (v.key == r"Software\Classes\.torrent" && v.name.is_empty())),
            "--no-default 不改預設程式"
        );
    }

    /// 檔案的部分裝到暫存資料夾；只在其他平台跑，免得測試改到真正的登錄檔。
    #[cfg(not(windows))]
    #[test]
    fn installs_and_removes_files() {
        let root = std::env::temp_dir().join(format!("qbt-rs-win-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let paths = Paths { dir: root.join("app"), shortcut: root.join("menu/qbt-rs.lnk") };
        let from = root.join("download.exe");
        for version in ["v1", "v2"] {
            std::fs::write(&from, version).unwrap();
            install(&paths, &from, true).unwrap();
            assert_eq!(std::fs::read_to_string(paths.exe()).unwrap(), version);
        }
        assert!(paths.shortcut.exists() && paths.dir.join("LICENSE").exists());
        assert_eq!(uninstall(&paths).len(), 1, "沒有刪不掉的東西");
        assert!(!paths.dir.exists() && !paths.shortcut.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
