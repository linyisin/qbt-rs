// qbt-rs — 安裝／移除（`qbt-rs --install`、`--uninstall`）：裝到使用者自己的資料夾，不需要系統管理員權限
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 裝的是正在執行的這個執行檔，所以不管放在哪裡都可以執行。各平台：
//   linux.rs    ~/.local，加上選單項目與圖示，預設程式寫在 mimeapps.list（其他 Unix 也用這一份）
//   macos.rs    ~/Applications/qbt-rs.app
//   windows.rs  %LOCALAPPDATA%\Programs\qbt-rs，加上開始選單，檔案關聯寫在登錄檔的 HKEY_CURRENT_USER

use std::path::Path;

#[cfg(not(any(windows, target_os = "macos")))]
mod linux;
#[cfg(any(test, target_os = "macos"))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod macos;
#[cfg(any(test, windows))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::export_app;

/// 照 `action` 安裝或移除，回傳要給使用者看的訊息（一行一則）。`exe`：要裝的執行檔。
pub fn run(action: Action, exe: &Path) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    use self::windows as platform;
    #[cfg(not(any(windows, target_os = "macos")))]
    use linux as platform;
    #[cfg(target_os = "macos")]
    use macos as platform;
    platform::run(action, exe)
}

/// 授權文件（檔名、內容）。
pub const DOCS: [(&str, &str); 3] = [
    ("LICENSE", include_str!("../../../LICENSE")),
    ("NOTICE", include_str!("../../../NOTICE")),
    ("THIRD_PARTY_LICENSES.md", include_str!("../../../THIRD_PARTY_LICENSES.md")),
];

/// 安裝要做什麼。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 安裝；`set_default`：設成 .torrent 檔與磁力連結的預設程式。
    Install {
        set_default: bool,
    },
    Uninstall,
}

/// 命令列上的 `--install`、`--install --no-default`、`--uninstall`；不是安裝相關的就回 None。
pub fn request(args: &[String]) -> Option<Result<Action, String>> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let action = match (has("--install"), has("--uninstall")) {
        (false, false) => return None,
        (true, true) => return Some(Err("--install 和 --uninstall 只能選一個".to_string())),
        (true, false) => Action::Install { set_default: !has("--no-default") },
        (false, true) => Action::Uninstall,
    };
    let known = ["--install", "--uninstall", "--no-default"];
    if let Some(other) = args.iter().find(|a| !known.contains(&a.as_str())) {
        return Some(Err(format!("安裝時不能加「{other}」，請只用 --install、--install --no-default 或 --uninstall")));
    }
    Some(Ok(action))
}

/// 換掉 `to` 的執行檔：先寫到同一個資料夾的暫存檔再改名，qbt-rs 正在執行也可以更新。
fn copy_binary(from: &Path, to: &Path) -> Result<(), String> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if same(from, to) {
        return Ok(());
    }
    let dir = to.parent().ok_or("安裝路徑不對")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("無法建立「{}」（{e}），請確認有寫入權限", dir.display()))?;
    let tmp = dir.join(format!(".qbt-rs.install-{}", std::process::id()));
    let result = std::fs::copy(from, &tmp).and_then(|_| set_executable(&tmp)).and_then(|()| replace_file(&tmp, to));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("無法安裝執行檔到「{}」（{e}），請確認有寫入權限", to.display()));
    }
    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// 把 `new` 改名成 `to`，蓋掉原本的。Windows 不能覆蓋執行中的程式，但可以把它改名：先移到旁邊，
/// 下次安裝時再刪。
fn replace_file(new: &Path, to: &Path) -> std::io::Result<()> {
    if cfg!(windows) && to.exists() {
        let old = to.with_extension("old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(to, &old)?;
        if let Err(e) = std::fs::rename(new, to) {
            let _ = std::fs::rename(&old, to);
            return Err(e);
        }
        let _ = std::fs::remove_file(&old);
        return Ok(());
    }
    std::fs::rename(new, to)
}

/// 寫入檔案（需要的話建立資料夾）：先寫暫存檔再改名，寫到一半失敗也不會留下壞掉的檔案。
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("無法寫入 {}（{e}），請確認有寫入權限", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let tmp = path.with_extension(format!("qbt-rs-tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        fail(e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(std::string::ToString::to_string).collect()
    }

    #[test]
    fn parses_requests() {
        assert_eq!(request(&args(&["a.torrent"])), None);
        assert_eq!(request(&args(&["--install"])), Some(Ok(Action::Install { set_default: true })));
        assert_eq!(request(&args(&["--no-default", "--install"])), Some(Ok(Action::Install { set_default: false })));
        assert_eq!(request(&args(&["--uninstall"])), Some(Ok(Action::Uninstall)));
        assert!(request(&args(&["--install", "--uninstall"])).unwrap().is_err());
        assert!(request(&args(&["--install", "a.torrent"])).unwrap().is_err());
    }
}
