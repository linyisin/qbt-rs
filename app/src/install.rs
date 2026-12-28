// qbt-rs — Linux 安裝／移除（`qbt-rs --install`、`--uninstall`）：裝到自己的家目錄，不需要 sudo。
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 原本是 packaging/linux/install.sh，2026-12-29 改寫成 Rust。差別：
// - 裝的是正在執行的這個執行檔，不用在專案資料夾裡執行；
// - 預設程式直接照 freedesktop 的 mime-apps 規格改 `mimeapps.list`，不靠 xdg-mime。
//
// 裝到哪裡（都可以用環境變數改）：
//   執行檔   $PREFIX/bin/qbt-rs（PREFIX 預設 ~/.local）
//   選單項目 $XDG_DATA_HOME/applications/qbt-rs.desktop（XDG_DATA_HOME 預設 ~/.local/share）
//   圖示     $XDG_DATA_HOME/icons/hicolor/<n>x<n>/apps/qbt-rs.png（16～256 px，由程式自己畫）
//   預設程式 $XDG_CONFIG_HOME/mimeapps.list（XDG_CONFIG_HOME 預設 ~/.config）
//   授權文件 $XDG_DATA_HOME/doc/qbt-rs/{LICENSE,NOTICE,THIRD_PARTY_LICENSES.md}（內嵌在執行檔裡，
//            執行檔不管被複製到哪裡都帶著它們；GPL 與相依套件的授權都要求散布時附上）

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// 選單項目的檔名；和視窗的 app_id 同名，工作列才認得出是哪個程式。
const DESKTOP: &str = "qbt-rs.desktop";
/// 設成預設程式的類型（同 .desktop 檔的 MimeType）。
const MIME_TYPES: [&str; 2] = ["application/x-bittorrent", "x-scheme-handler/magnet"];
/// 選單項目的範本：欄位照 qBittorrent 的 .desktop 檔，Exec 在安裝時換成完整路徑。
const DESKTOP_TEMPLATE: &str = include_str!("../../packaging/linux/qbt-rs.desktop");
/// 授權文件（檔名、內容）。
const DOCS: [(&str, &str); 3] = [
    ("LICENSE", include_str!("../../LICENSE")),
    ("NOTICE", include_str!("../../NOTICE")),
    ("THIRD_PARTY_LICENSES.md", include_str!("../../THIRD_PARTY_LICENSES.md")),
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

/// 檔案放在哪裡。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub bin_dir: PathBuf,
    pub app_dir: PathBuf,
    pub icon_dir: PathBuf,
    pub config_dir: PathBuf,
    /// 授權文件。
    pub doc_dir: PathBuf,
    /// qbt-rs 的資料（只用在說明文字）。
    pub data_dir: PathBuf,
}

impl Paths {
    /// 照環境變數決定；`var` 讀環境變數（測試時換掉）。空的值當作沒設（同 XDG 規格）。
    pub fn from_env(var: impl Fn(&str) -> Option<String>) -> Result<Paths, String> {
        let var = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("HOME").ok_or("找不到家目錄（HOME 沒有設定），請設定 HOME 後再安裝")?;
        let prefix = var("PREFIX").unwrap_or_else(|| home.join(".local"));
        let data = var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        Ok(Paths {
            bin_dir: prefix.join("bin"),
            app_dir: data.join("applications"),
            icon_dir: data.join("icons/hicolor"),
            config_dir: var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")),
            doc_dir: data.join("doc/qbt-rs"),
            data_dir: data.join("qbt-rs"),
        })
    }

    fn binary(&self) -> PathBuf {
        self.bin_dir.join("qbt-rs")
    }
}

/// 照 `action` 安裝或移除，回傳要給使用者看的訊息（一行一則）。`exe`：要裝的執行檔。
pub fn run(action: Action, paths: &Paths, exe: &Path) -> Result<Vec<String>, String> {
    match action {
        Action::Install { set_default } => install(paths, exe, set_default),
        Action::Uninstall => Ok(uninstall(paths)),
    }
}

fn install(paths: &Paths, exe: &Path, set_default: bool) -> Result<Vec<String>, String> {
    let mut said = Vec::new();
    let binary = paths.binary();
    // 先產生選單項目：路徑不能放進 Exec 的話，什麼都還沒動就停下來。
    let entry = desktop_entry(&binary)?;

    copy_binary(exe, &binary)?;
    said.push(format!("執行檔：{}", binary.display()));

    crate::tray::export_icons(&paths.icon_dir)
        .map_err(|e| format!("無法寫入圖示到「{}」（{e}），請確認資料夾有寫入權限", paths.icon_dir.display()))?;
    said.push(format!("圖示：{}/<n>x<n>/apps/qbt-rs.png", paths.icon_dir.display()));

    validate_desktop_entry(&entry)?;
    let desktop = paths.app_dir.join(DESKTOP);
    write_file(&desktop, entry.as_bytes())?;
    said.push(format!("選單項目：{}", desktop.display()));

    for (name, text) in DOCS {
        write_file(&paths.doc_dir.join(name), text.as_bytes())?;
    }
    said.push(format!("授權文件：{}", paths.doc_dir.display()));

    if set_default {
        let list = paths.config_dir.join("mimeapps.list");
        let old = read_optional(&list)?;
        write_file(&list, set_defaults(&old.unwrap_or_default()).as_bytes())?;
        said.push(format!("已設成 .torrent 檔與磁力連結的預設程式（{}）", list.display()));
    }

    refresh_desktop(paths);

    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d == paths.bin_dir));
    if !on_path {
        said.push(format!(
            "提醒：{} 不在 PATH 裡，終端機要打完整路徑；從應用程式選單開啟不受影響",
            paths.bin_dir.display()
        ));
    }
    said.push(format!("完成。qbt-rs 的資料在 {}", paths.data_dir.display()));
    Ok(said)
}

fn uninstall(paths: &Paths) -> Vec<String> {
    let mut said = Vec::new();
    let mut remove = |path: &Path| match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => {
            said.push(format!("無法刪除 {}（{e}），請自己刪除", path.display()))
        }
        _ => {}
    };
    remove(&paths.binary());
    remove(&paths.app_dir.join(DESKTOP));
    for (name, _) in DOCS {
        remove(&paths.doc_dir.join(name));
    }
    // 資料夾空了才刪（使用者自己放的檔案不動）。
    let _ = std::fs::remove_dir(&paths.doc_dir);
    if let Ok(sizes) = std::fs::read_dir(&paths.icon_dir) {
        for size in sizes.flatten() {
            let icon = size.path().join("apps").join("qbt-rs.png");
            if icon.exists() {
                remove(&icon);
            }
        }
    }
    // 從預設程式的清單拿掉 qbt-rs（其他程式的設定不動）。
    let list = paths.config_dir.join("mimeapps.list");
    match read_optional(&list) {
        Ok(Some(old)) => {
            let new = remove_entries(&old);
            if new != old {
                if let Err(e) = write_file(&list, new.as_bytes()) {
                    said.push(format!("{e}；請自己刪掉 {} 裡的 qbt-rs.desktop", list.display()));
                }
            }
        }
        Ok(None) => {}
        Err(e) => said.push(format!("{e}；請自己刪掉 {} 裡的 qbt-rs.desktop", list.display())),
    }
    refresh_desktop(paths);
    said.push(format!("已移除 qbt-rs。下載的檔案與 {} 裡的資料都還在，不需要的話請自己刪除", paths.data_dir.display()));
    said
}

/// 換成這個執行檔的選單項目。路徑用雙引號包起來；desktop entry 規格裡引號內的 `"` `` ` `` `$` `\`
/// 要跳脫，這幾個字元很少出現在路徑裡，直接請使用者換路徑（同原本的安裝腳本），`%` 寫成 `%%`。
fn desktop_entry(binary: &Path) -> Result<String, String> {
    let path = binary.to_str().ok_or_else(|| {
        format!("安裝路徑「{}」不是 UTF-8，選單項目沒辦法寫進去，請用 PREFIX 指定別的路徑", binary.display())
    })?;
    if path.contains(['"', '`', '$', '\\']) {
        return Err(format!(
            "安裝路徑「{path}」裡有 \" ` $ \\ 這類字元，選單項目沒辦法正確啟動，請用 PREFIX 指定別的路徑"
        ));
    }
    let exec = format!("Exec=\"{}\" ", path.replace('%', "%%"));
    let mut replaced = false;
    let lines: Vec<String> = DESKTOP_TEMPLATE
        .lines()
        .map(|line| match line.strip_prefix("Exec=qbt-rs ") {
            Some(rest) => {
                replaced = true;
                format!("{exec}{rest}")
            }
            None => line.to_string(),
        })
        .collect();
    if !replaced {
        return Err("選單項目的範本沒有 Exec=qbt-rs 這一行，請回報這個問題".to_string());
    }
    Ok(lines.join("\n") + "\n")
}

/// 有 desktop-file-validate 的話先檢查選單項目（它要求副檔名是 .desktop，所以放在暫存資料夾裡用同一個檔名）。
fn validate_desktop_entry(entry: &str) -> Result<(), String> {
    let dir = std::env::temp_dir().join(format!("qbt-rs-install-{}", std::process::id()));
    let file = dir.join(DESKTOP);
    let result = write_file(&file, entry.as_bytes()).and_then(|()| {
        match Command::new("desktop-file-validate").arg(&file).stdout(Stdio::null()).status() {
            Ok(status) if !status.success() => Err("產生的選單項目格式不對，請回報這個問題".to_string()),
            // 成功，或沒有這個工具。
            _ => Ok(()),
        }
    });
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// 換掉 `to` 的執行檔：先寫到同一個資料夾的暫存檔再改名，qbt-rs 正在執行也可以更新。
fn copy_binary(from: &Path, to: &Path) -> Result<(), String> {
    let same = |a: &Path, b: &Path| matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b);
    if same(from, to) {
        return Ok(());
    }
    let dir = to.parent().ok_or("安裝路徑不對")?;
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("無法建立「{}」（{e}），請確認有寫入權限或用 PREFIX 指定別的路徑", dir.display()))?;
    let tmp = dir.join(format!(".qbt-rs.install-{}", std::process::id()));
    let result = std::fs::copy(from, &tmp).and_then(|_| set_executable(&tmp)).and_then(|()| std::fs::rename(&tmp, to));
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("無法安裝執行檔到「{}」（{e}），請確認有寫入權限或用 PREFIX 指定別的路徑", to.display()));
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

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("無法讀取 {}（{e}）", path.display())),
    }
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

/// 選單項目、圖示有變時通知桌面環境（沒有這些工具也沒關係，重新登入就會更新）。
fn refresh_desktop(paths: &Paths) {
    let quiet = |program: &str, args: &[&std::ffi::OsStr]| {
        let _ = Command::new(program).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status();
    };
    quiet("update-desktop-database", &["-q".as_ref(), paths.app_dir.as_os_str()]);
    // 只更新已經有快取的圖示資料夾；沒有快取時 GTK 會直接讀檔案，不要多建一份會過期的快取。
    if paths.icon_dir.join("icon-theme.cache").exists() {
        quiet("gtk-update-icon-cache", &["-q".as_ref(), "-t".as_ref(), paths.icon_dir.as_os_str()]);
    }
    // 改資料夾的時間，讓圖示主題重新讀取。
    if let Ok(dir) = std::fs::File::open(&paths.icon_dir) {
        let _ = dir.set_modified(std::time::SystemTime::now());
    }
}

/// `mimeapps.list` 的一行設定：`類型=a.desktop;b.desktop;`。
fn entry_key(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with(['#', '[']) {
        return None;
    }
    trimmed.split_once('=').map(|(k, v)| (k.trim(), v))
}

/// 在 `[Default Applications]` 把 MIME_TYPES 設成 qbt-rs（同 `xdg-mime default`：取代原本的預設程式），
/// 其他行照原樣。
fn set_defaults(text: &str) -> String {
    const SECTION: &str = "[Default Applications]";
    let mut out: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut found_section = false;
    let mut pending: Vec<&str> = MIME_TYPES.to_vec();
    // 在預設程式的區段結束前補上還沒有的類型。
    let flush = |out: &mut Vec<String>, pending: &mut Vec<&str>| {
        // 補在區段最後一行設定之後（區段尾端的空行留在後面）。
        let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
        for (i, ty) in pending.drain(..).enumerate() {
            out.insert(at + i, format!("{ty}={DESKTOP};"));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_section {
                flush(&mut out, &mut pending);
            }
            in_section = trimmed == SECTION;
            found_section |= in_section;
            out.push(line.to_string());
            continue;
        }
        let ours = entry_key(line).filter(|_| in_section).and_then(|(key, _)| pending.iter().position(|t| *t == key));
        if let Some(i) = ours {
            out.push(format!("{}={DESKTOP};", pending.remove(i)));
            continue;
        }
        out.push(line.to_string());
    }
    if in_section {
        flush(&mut out, &mut pending);
    }
    if !found_section {
        if out.last().is_some_and(|l| !l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push(SECTION.to_string());
        out.extend(MIME_TYPES.iter().map(|ty| format!("{ty}={DESKTOP};")));
    }
    out.join("\n") + "\n"
}

/// 拿掉所有區段裡的 `qbt-rs.desktop`；拿掉後變成空的那一行整行刪除。沒有 qbt-rs 的行照原樣。
fn remove_entries(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let Some((key, value)) = entry_key(line) else {
            out.push_str(line);
            continue;
        };
        let apps: Vec<&str> = value.trim().split(';').filter(|a| !a.is_empty()).collect();
        if !apps.contains(&DESKTOP) {
            out.push_str(line);
            continue;
        }
        let kept: Vec<&str> = apps.into_iter().filter(|a| *a != DESKTOP).collect();
        if !kept.is_empty() {
            out.push_str(&format!("{key}={};\n", kept.join(";")));
        }
    }
    out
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

    #[test]
    fn paths_follow_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        let p = Paths::from_env(env(&[("HOME", "/home/u")])).unwrap();
        assert_eq!(p.bin_dir, Path::new("/home/u/.local/bin"));
        assert_eq!(p.app_dir, Path::new("/home/u/.local/share/applications"));
        assert_eq!(p.icon_dir, Path::new("/home/u/.local/share/icons/hicolor"));
        assert_eq!(p.config_dir, Path::new("/home/u/.config"));
        assert_eq!(p.doc_dir, Path::new("/home/u/.local/share/doc/qbt-rs"));
        let p = Paths::from_env(env(&[
            ("HOME", "/home/u"),
            ("PREFIX", "/opt/q"),
            ("XDG_DATA_HOME", "/d"),
            ("XDG_CONFIG_HOME", ""),
        ]))
        .unwrap();
        assert_eq!(p.bin_dir, Path::new("/opt/q/bin"));
        assert_eq!(p.app_dir, Path::new("/d/applications"));
        assert_eq!(p.config_dir, Path::new("/home/u/.config"), "空的值當作沒設");
        assert!(Paths::from_env(env(&[])).is_err());
    }

    #[test]
    fn desktop_entry_uses_the_full_path() {
        let entry = desktop_entry(Path::new("/home/u/我的 程式/bin/qbt-rs")).unwrap();
        assert!(entry.contains("\nExec=\"/home/u/我的 程式/bin/qbt-rs\" %U\n"), "{entry}");
        assert!(!entry.contains("Exec=qbt-rs"));
        assert!(entry.contains("MimeType=application/x-bittorrent;x-scheme-handler/magnet;"));
        let entry = desktop_entry(Path::new("/home/u/100%/qbt-rs")).unwrap();
        assert!(entry.contains("Exec=\"/home/u/100%%/qbt-rs\" %U"), "% 要寫成 %%");
        for bad in ["/a\"b/qbt-rs", "/a$b/qbt-rs", "/a`b/qbt-rs", "/a\\b/qbt-rs"] {
            assert!(desktop_entry(Path::new(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn sets_default_applications() {
        assert_eq!(
            set_defaults(""),
            "[Default Applications]\napplication/x-bittorrent=qbt-rs.desktop;\nx-scheme-handler/magnet=qbt-rs.desktop;\n"
        );
        let before = "[Added Associations]\napplication/x-bittorrent=other.desktop;\n\n[Default Applications]\ntext/html=firefox.desktop;\napplication/x-bittorrent=org.qbittorrent.qBittorrent.desktop;\n\n[Removed Associations]\nimage/png=x.desktop;\n";
        let after = set_defaults(before);
        assert_eq!(
            after,
            "[Added Associations]\napplication/x-bittorrent=other.desktop;\n\n[Default Applications]\ntext/html=firefox.desktop;\napplication/x-bittorrent=qbt-rs.desktop;\nx-scheme-handler/magnet=qbt-rs.desktop;\n\n[Removed Associations]\nimage/png=x.desktop;\n"
        );
        assert_eq!(set_defaults(&after), after, "再裝一次不會重複");
        assert_eq!(
            set_defaults("[Added Associations]\ntext/plain=a.desktop;"),
            "[Added Associations]\ntext/plain=a.desktop;\n\n[Default Applications]\napplication/x-bittorrent=qbt-rs.desktop;\nx-scheme-handler/magnet=qbt-rs.desktop;\n"
        );
    }

    #[test]
    fn removes_only_qbt_rs() {
        let before = "# 註解 qbt-rs.desktop\n[Default Applications]\napplication/x-bittorrent=qbt-rs.desktop;\nx-scheme-handler/magnet=a.desktop;qbt-rs.desktop;b.desktop\ntext/html=firefox.desktop;\nx-scheme-handler/x=my-qbt-rs.desktop;\n";
        assert_eq!(
            remove_entries(before),
            "# 註解 qbt-rs.desktop\n[Default Applications]\nx-scheme-handler/magnet=a.desktop;b.desktop;\ntext/html=firefox.desktop;\nx-scheme-handler/x=my-qbt-rs.desktop;\n"
        );
        let untouched = "[Default Applications]\ntext/html=firefox.desktop\n";
        assert_eq!(remove_entries(untouched), untouched, "沒有 qbt-rs 的行照原樣");
    }

    /// 裝到暫存資料夾再移除：不碰真正的家目錄。
    #[test]
    fn install_and_uninstall() {
        let root = std::env::temp_dir().join(format!("qbt-rs-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths {
            bin_dir: root.join("bin"),
            app_dir: root.join("share/applications"),
            icon_dir: root.join("share/icons/hicolor"),
            config_dir: root.join("config"),
            doc_dir: root.join("share/doc/qbt-rs"),
            data_dir: root.join("share/qbt-rs"),
        };
        let exe = root.join("build/qbt-rs");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"binary v1").unwrap();
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.config_dir.join("mimeapps.list"), "[Default Applications]\ntext/html=firefox.desktop;\n")
            .unwrap();

        run(Action::Install { set_default: true }, &paths, &exe).unwrap();
        assert_eq!(std::fs::read(paths.bin_dir.join("qbt-rs")).unwrap(), b"binary v1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(paths.bin_dir.join("qbt-rs")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let entry = std::fs::read_to_string(paths.app_dir.join(DESKTOP)).unwrap();
        assert!(entry.contains(&format!("Exec=\"{}\" %U", paths.bin_dir.join("qbt-rs").display())));
        for size in crate::theme::INSTALL_ICON_SIZES {
            assert!(paths.icon_dir.join(format!("{size}x{size}/apps/qbt-rs.png")).exists());
        }
        let list = std::fs::read_to_string(paths.config_dir.join("mimeapps.list")).unwrap();
        assert!(
            list.contains("text/html=firefox.desktop;") && list.contains("x-scheme-handler/magnet=qbt-rs.desktop;")
        );
        assert!(std::fs::read_dir(&paths.bin_dir).unwrap().count() == 1, "沒有留下暫存檔");
        let licenses = std::fs::read_to_string(paths.doc_dir.join("THIRD_PARTY_LICENSES.md")).unwrap();
        assert!(licenses.starts_with("# 第三方授權"));
        assert!(std::fs::read_to_string(paths.doc_dir.join("LICENSE")).unwrap().contains("GNU GENERAL PUBLIC LICENSE"));
        assert!(paths.doc_dir.join("NOTICE").exists());

        // 更新：換成新的執行檔；不改預設程式。
        std::fs::write(&exe, b"binary v2").unwrap();
        run(Action::Install { set_default: false }, &paths, &exe).unwrap();
        assert_eq!(std::fs::read(paths.bin_dir.join("qbt-rs")).unwrap(), b"binary v2");
        // 從裝好的那一份再裝一次：不用複製。
        run(Action::Install { set_default: false }, &paths, &paths.bin_dir.join("qbt-rs")).unwrap();
        assert_eq!(std::fs::read(paths.bin_dir.join("qbt-rs")).unwrap(), b"binary v2");

        run(Action::Uninstall, &paths, &exe).unwrap();
        assert!(!paths.bin_dir.join("qbt-rs").exists());
        assert!(!paths.app_dir.join(DESKTOP).exists());
        assert!(!paths.icon_dir.join("16x16/apps/qbt-rs.png").exists());
        assert!(!paths.doc_dir.exists(), "授權文件與空的資料夾一起移除");
        assert_eq!(
            std::fs::read_to_string(paths.config_dir.join("mimeapps.list")).unwrap(),
            "[Default Applications]\ntext/html=firefox.desktop;\n",
            "只拿掉 qbt-rs，其他程式的設定不動"
        );
        // 再移除一次也不會出錯。
        run(Action::Uninstall, &paths, &exe).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
