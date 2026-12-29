// qbt-rs — macOS 安裝／移除：把執行檔包成 ~/Applications/qbt-rs.app
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 發佈用的 .app（`--export-app`）也是這裡產生的，和安裝的是同一份。能開啟的檔案（.torrent）與網址
// （magnet:）宣告在 packaging/macos/Info.plist，欄位照 Apple 的「Information Property List」文件；
// macOS 看到 .app 就會讀，不用另外登記。

use super::{copy_binary, write_file, Action, DOCS};
use std::path::{Path, PathBuf};

const APP: &str = "qbt-rs.app";
const BUNDLE_ID: &str = "io.github.linyisin.qbt-rs";
const INFO_PLIST: &str = include_str!("../../../packaging/macos/Info.plist");

pub fn run(action: Action, exe: &Path) -> Result<Vec<String>, String> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).ok_or("找不到家目錄（HOME 沒有設定）")?;
    let dir = PathBuf::from(home).join("Applications");
    match action {
        Action::Install { .. } => {
            let app = export_app(&dir, exe)?;
            Ok(vec![
                format!("已安裝：{}", app.display()),
                "第一次開啟 .torrent 檔時，請在 Finder 對檔案按右鍵，選「取得資訊 → 開啟檔案的應用程式 → qbt-rs → 全部更改」".into(),
            ])
        }
        Action::Uninstall => uninstall(&dir),
    }
}

/// 在 `dir` 裡產生 qbt-rs.app，回傳它的路徑。
pub fn export_app(dir: &Path, exe: &Path) -> Result<PathBuf, String> {
    let app = dir.join(APP);
    let contents = app.join("Contents");
    let resources = contents.join("Resources");
    copy_binary(exe, &contents.join("MacOS/qbt-rs"))?;
    let icon = crate::tray::icns().ok_or("無法產生圖示")?;
    write_file(&resources.join("qbt-rs.icns"), &icon)?;
    for (name, text) in DOCS {
        write_file(&resources.join(name), text.as_bytes())?;
    }
    write_file(&contents.join("Info.plist"), info_plist().as_bytes())?;
    sign(&app)?;
    Ok(app)
}

fn info_plist() -> String {
    INFO_PLIST.replace("@BUNDLE_ID@", BUNDLE_ID).replace("@VERSION@", env!("CARGO_PKG_VERSION"))
}

/// 沒有 Apple 開發者憑證，用臨時簽章（ad-hoc）：Apple 晶片只執行有簽章的程式，而且簽章要包含整個 .app。
fn sign(app: &Path) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let output = std::process::Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(app)
        .output()
        .map_err(|e| format!("無法執行 codesign（{e}）"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("無法簽署 {}：{}", app.display(), String::from_utf8_lossy(&output.stderr).trim()))
    }
}

fn uninstall(dir: &Path) -> Result<Vec<String>, String> {
    let app = dir.join(APP);
    let plist = app.join("Contents/Info.plist");
    if !app.exists() {
        return Ok(vec![format!("沒有安裝在 {}", app.display())]);
    }
    // 整個資料夾要刪掉，先確認它是我們的。
    if !std::fs::read_to_string(&plist).is_ok_and(|text| text.contains(BUNDLE_ID)) {
        return Err(format!("「{}」不是 qbt-rs 安裝的，請自己確認後刪除", app.display()));
    }
    std::fs::remove_dir_all(&app).map_err(|e| format!("無法刪除 {}（{e}），請自己刪除", app.display()))?;
    Ok(vec![
        "已移除 qbt-rs。下載的檔案與 qbt-rs 的資料（~/Library/Application Support/qbt-rs）都還在，不需要的話請自己刪除"
            .into(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_and_removes_a_bundle() {
        let root = std::env::temp_dir().join(format!("qbt-rs-app-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // 簽章只接受真正的執行檔，所以用測試程式自己。
        let exe = std::env::current_exe().unwrap();
        let app = export_app(&root, &exe).unwrap();
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(!plist.contains('@'), "範本的變數都要換掉");
        for needed in [BUNDLE_ID, env!("CARGO_PKG_VERSION"), "org.bittorrent.torrent", "<string>magnet</string>"] {
            assert!(plist.contains(needed), "{needed}");
        }
        assert!(app.join("Contents/MacOS/qbt-rs").metadata().unwrap().len() > 0);
        assert!(app.join("Contents/Resources/qbt-rs.icns").exists());
        assert!(app.join("Contents/Resources/LICENSE").exists());
        // 更新：再做一次也可以。
        export_app(&root, &exe).unwrap();

        uninstall(&root).unwrap();
        assert!(!app.exists());
        uninstall(&root).unwrap();
        // 別人的同名 .app 不刪。
        std::fs::create_dir_all(app.join("Contents")).unwrap();
        std::fs::write(app.join("Contents/Info.plist"), "別的程式").unwrap();
        assert!(uninstall(&root).is_err());
        assert!(app.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
