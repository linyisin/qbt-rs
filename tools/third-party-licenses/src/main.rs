// qbt-rs — 產生 THIRD_PARTY_LICENSES.md：編進 qbt-rs 執行檔的每個 Rust 套件與內嵌資源的授權全文
// SPDX-License-Identifier: GPL-3.0-or-later
//
// MIT、BSD、Apache-2.0 等授權都要求散布執行檔時附上版權聲明與授權全文，這份文件就是那份附件。
//
//   cargo run -p third-party-licenses            # 重新產生（在專案根目錄）
//   cargo run -p third-party-licenses -- --check # 只檢查是不是最新的（不是就結束碼 1）
//
// 作法：
//   - 用 `cargo metadata` 從 qbt-rs 往下走相依關係，只算一般與建置用的相依（開發用的不會編進執行檔），
//     所有平台的都算（Windows、macOS 版也用同一份）。
//   - 每個套件的授權檔：套件資料夾裡 LICENSE*、LICENCE*、COPYING*、NOTICE*、UNLICENSE、COPYRIGHT*，
//     以及 Cargo.toml 的 `license-file`。
//   - 套件沒有附授權檔時：path 相依往上層資料夾找（rqbit 的子套件用 rqbit 根目錄的 LICENSE）；
//     再找同一個 repository、有附授權檔的其他套件（例如 iced_* 用 iced 的）。都找不到時，附上它在
//     Cargo.toml 標示的授權的標準全文（`templates/`），版權人用 Cargo.toml 的 authors。
//     連標準全文都沒有的授權列在「沒有找到授權檔」，要另外處理。
//   - 內容相同的授權文字只放一次，後面列出用到它的套件。
//   - 最後附上內嵌的字型、圖示的授權檔。

use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const OUTPUT: &str = "THIRD_PARTY_LICENSES.md";
/// 執行檔，以及編進執行檔裡的網頁（WebAssembly）。
const ROOT_PACKAGES: [&str; 2] = ["qbt-rs", "qbt-web"];
/// 內嵌在執行檔裡的非 Rust 資源：說明與授權檔（相對於專案根目錄）。
const ASSETS: &[(&str, &str)] = &[
    ("Noto Sans TC（介面字型）", "app/assets/fonts/NotoSansTC-LICENSE.txt"),
    ("JetBrains Mono（數字欄的等寬字型）", "app/assets/fonts/JetBrainsMono-OFL.txt"),
    ("Lucide（介面圖示）", "app/assets/icons/LICENSE"),
];
/// 套件沒附授權檔時用的標準全文（SPDX 名稱、內容）。順序是多選一時的偏好：短的在前。
/// MIT 的版權聲明要另外加在前面；其他幾份本身不需要（Zlib 的第 3 條要求保留的就是這份聲明）。
const TEMPLATES: &[(&str, &str)] = &[
    ("MIT", include_str!("../templates/MIT.txt")),
    ("Zlib", include_str!("../templates/Zlib.txt")),
    ("BSL-1.0", include_str!("../templates/BSL-1.0.txt")),
    ("Apache-2.0", include_str!("../templates/Apache-2.0.txt")),
    ("CC0-1.0", include_str!("../templates/CC0-1.0.txt")),
];

#[derive(Debug)]
struct Package {
    name: String,
    version: String,
    license: String,
    repository: Option<String>,
    /// Cargo.toml 的 authors，去掉電子郵件。
    authors: Vec<String>,
    /// 授權檔的完整路徑。
    files: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let check = std::env::args().any(|a| a == "--check");
    match run(check) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => {
            eprintln!("{OUTPUT} 不是最新的，請執行 `cargo run -p third-party-licenses` 重新產生");
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("產生 {OUTPUT} 失敗：{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(check: bool) -> Result<bool, String> {
    let root = workspace_root()?;
    let metadata = cargo_metadata(&root)?;
    let packages = packages(&metadata)?;
    let text = render(&root, &packages)?;
    let path = root.join(OUTPUT);
    if check {
        return Ok(std::fs::read_to_string(&path).is_ok_and(|old| old == text));
    }
    std::fs::write(&path, text).map_err(|e| format!("{}：{e}", path.display()))?;
    println!("已寫入 {}（{} 個套件）", path.display(), packages.len());
    Ok(true)
}

fn workspace_root() -> Result<PathBuf, String> {
    // 這個工具在 <根目錄>/tools/third-party-licenses。
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    here.ancestors().nth(2).map(Path::to_path_buf).ok_or_else(|| "找不到專案根目錄".to_string())
}

fn cargo_metadata(root: &Path) -> Result<Value, String> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--locked"])
        .current_dir(root)
        .output()
        .map_err(|e| format!("無法執行 cargo metadata：{e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata 失敗：{}", String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("看不懂 cargo metadata 的輸出：{e}"))
}

fn str_of(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// qbt-rs 的一般與建置相依（不含開發用的），依名稱、版本排序。
fn packages(metadata: &Value) -> Result<Vec<Package>, String> {
    let all = metadata["packages"].as_array().ok_or("cargo metadata 沒有 packages")?;
    let by_id: HashMap<&str, &Value> = all.iter().filter_map(|p| Some((p["id"].as_str()?, p))).collect();
    let nodes: HashMap<&str, &Value> = metadata["resolve"]["nodes"]
        .as_array()
        .ok_or("cargo metadata 沒有 resolve")?
        .iter()
        .filter_map(|n| Some((n["id"].as_str()?, n)))
        .collect();
    let roots: Vec<&str> =
        all.iter().filter(|p| ROOT_PACKAGES.iter().any(|r| p["name"] == *r)).filter_map(|p| p["id"].as_str()).collect();
    if roots.len() != ROOT_PACKAGES.len() {
        return Err("cargo metadata 裡沒有 qbt-rs 或 qbt-web".into());
    }

    let mut seen = BTreeSet::new();
    let mut stack = roots.clone();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = nodes.get(id) else { continue };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let kinds = dep["dep_kinds"].as_array().into_iter().flatten();
            let shipped = kinds.clone().any(|k| k["kind"].as_str() != Some("dev"));
            if shipped {
                if let Some(pkg) = dep["pkg"].as_str() {
                    stack.push(pkg);
                }
            }
        }
    }
    // 自己的套件不是第三方。
    seen.retain(|id| !roots.contains(id) && by_id.get(id).is_none_or(|p| p["name"] != "qbt-core"));

    let mut list: Vec<Package> = seen
        .into_iter()
        .filter_map(|id| by_id.get(id))
        .map(|p| {
            let manifest = PathBuf::from(p["manifest_path"].as_str().unwrap_or_default());
            let dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
            let mut files = license_files(&dir);
            if let Some(extra) = str_of(p, "license_file") {
                let extra = dir.join(extra);
                if extra.is_file() && !files.contains(&extra) {
                    files.push(extra);
                }
            }
            // path 相依（不在 registry 裡）：往上層資料夾找。
            if files.is_empty() && p["source"].is_null() {
                files = dir.ancestors().skip(1).take(3).map(license_files).find(|f| !f.is_empty()).unwrap_or_default();
            }
            Package {
                name: str_of(p, "name").unwrap_or_default(),
                version: str_of(p, "version").unwrap_or_default(),
                license: str_of(p, "license").unwrap_or_else(|| "（沒有標示）".into()),
                repository: str_of(p, "repository")
                    .map(|r| r.trim_end_matches('/').trim_end_matches(".git").to_string()),
                authors: p["authors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|a| a.split('<').next().unwrap_or(a).trim().to_string())
                    .filter(|a| !a.is_empty())
                    .collect(),
                files,
            }
        })
        .collect();

    // 同一個 repository、有附授權檔的套件。
    let shared: HashMap<String, Vec<PathBuf>> = list
        .iter()
        .filter(|p| !p.files.is_empty())
        .filter_map(|p| Some((p.repository.clone()?, p.files.clone())))
        .collect();
    for p in list.iter_mut().filter(|p| p.files.is_empty()) {
        if let Some(files) = p.repository.as_ref().and_then(|r| shared.get(r)) {
            p.files = files.clone();
        }
    }
    list.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    Ok(list)
}

fn license_files(dir: &Path) -> Vec<PathBuf> {
    const PREFIXES: [&str; 6] = ["license", "licence", "copying", "notice", "unlicense", "copyright"];
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
            PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        })
        .collect();
    files.sort();
    files
}

/// 從 Cargo.toml 的授權標示（例如 `MIT OR Apache-2.0`、舊寫法 `MIT/Apache-2.0`）挑一份有標準全文的授權。
/// 只處理「多選一」：有 AND 時要全部附上，不在這裡猜。
fn template_for(license: &str) -> Option<(&'static str, &'static str)> {
    if license.contains(" AND ") {
        return None;
    }
    let options: Vec<&str> = license
        .split(" OR ")
        .flat_map(|part| part.split('/'))
        .map(|part| part.trim().trim_matches(|c| c == '(' || c == ')').trim())
        .collect();
    TEMPLATES.iter().copied().find(|(id, _)| options.contains(id))
}

/// 比較內容時忽略空白的差異（換行、縮排）。
fn normalized(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn render(root: &Path, packages: &[Package]) -> Result<String, String> {
    // 內容相同的授權文字只放一次。
    let mut texts: Vec<(String, Vec<String>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut missing = Vec::new();
    // 沒附授權檔、改用標準全文的套件，依授權分組。
    let mut standard: Vec<(&str, &str, Vec<&Package>)> = Vec::new();
    for p in packages {
        if p.files.is_empty() {
            match template_for(&p.license) {
                Some((id, text)) => match standard.iter_mut().find(|(i, ..)| *i == id) {
                    Some((.., users)) => users.push(p),
                    None => standard.push((id, text, vec![p])),
                },
                None => missing.push(p),
            }
            continue;
        }
        for file in &p.files {
            let raw = std::fs::read(file).map_err(|e| format!("{}：{e}", file.display()))?;
            let text = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
            let key = normalized(&text);
            let i = *index.entry(key).or_insert_with(|| {
                texts.push((text.trim_end().to_string(), Vec::new()));
                texts.len() - 1
            });
            let label = format!("{} {}", p.name, p.version);
            if !texts[i].1.contains(&label) {
                texts[i].1.push(label);
            }
        }
    }

    let mut out = String::new();
    out.push_str("# 第三方授權\n\n");
    out.push_str("qbt-rs 的執行檔包含下列 Rust 套件與內嵌資源。依它們的授權，散布 qbt-rs 時要附上這份文件。\n\n");
    out.push_str(
        "這份文件由 `cargo run -p third-party-licenses` 產生（`tools/third-party-licenses`），不要手動修改。\n",
    );
    out.push_str("qbt-rs 本身的授權是 GPL-3.0-or-later（`LICENSE`），參考與引用的作品見 `NOTICE`。\n\n");

    out.push_str(&format!("## 套件（{} 個）\n\n| 套件 | 版本 | 授權 |\n|---|---|---|\n", packages.len()));
    for p in packages {
        out.push_str(&format!("| {} | {} | {} |\n", p.name, p.version, p.license.replace('|', "\\|")));
    }
    out.push('\n');

    if !missing.is_empty() {
        out.push_str("## 沒有找到授權檔\n\n下列套件沒有附授權檔，授權依 Cargo.toml 的標示：\n\n");
        for p in &missing {
            let repo = p.repository.as_deref().unwrap_or("（沒有標示 repository）");
            out.push_str(&format!("- {} {}：{}，{}\n", p.name, p.version, p.license, repo));
        }
        out.push('\n');
    }

    out.push_str("## 授權全文\n\n");
    for (i, (text, users)) in texts.iter().enumerate() {
        out.push_str(&format!("### {}. {}\n\n", i + 1, users.join("、")));
        out.push_str(&fence(text));
    }

    if !standard.is_empty() {
        standard.sort_by_key(|(id, ..)| *id);
        out.push_str("## 沒有附授權檔的套件\n\n");
        out.push_str(
            "下列套件的原始碼沒有附授權檔。這裡附上它們在 Cargo.toml 標示的授權（多選一時選其中一份）的標準全文，\n\
             版權人依 Cargo.toml 的 authors；沒有標示 authors 的寫成「<套件名稱> 的作者」。\n\n",
        );
        for (id, text, users) in &standard {
            out.push_str(&format!("### {id}\n\n"));
            for p in users {
                let holders = if p.authors.is_empty() { format!("{} 的作者", p.name) } else { p.authors.join(", ") };
                let repo = p.repository.as_deref().map(|r| format!("（{r}）")).unwrap_or_default();
                out.push_str(&format!(
                    "- {} {}（標示 {}）{repo}：Copyright (c) {holders}\n",
                    p.name, p.version, p.license
                ));
            }
            out.push('\n');
            out.push_str(&fence(text.trim_end()));
        }
    }

    out.push_str("## 內嵌的資源\n\n");
    for (what, path) in ASSETS {
        let text = std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}：{e}"))?;
        out.push_str(&format!("### {what}\n\n"));
        out.push_str(&fence(text.trim_end()));
    }
    Ok(out)
}

/// 用一個不會出現在內容裡的圍欄包起來。
fn fence(text: &str) -> String {
    let longest = text.lines().map(|l| l.chars().take_while(|c| *c == '`').count()).max().unwrap_or(0);
    let bar = "`".repeat(longest.max(2) + 1);
    format!("{bar}text\n{text}\n{bar}\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitespace_does_not_make_texts_different() {
        assert_eq!(normalized("MIT License\n\n  Copyright  (c) x\r\n"), normalized("MIT License Copyright (c) x"));
        assert_ne!(normalized("Copyright (c) a"), normalized("Copyright (c) b"));
    }

    #[test]
    fn picks_a_standard_text_from_the_declared_license() {
        assert_eq!(template_for("MIT").map(|t| t.0), Some("MIT"));
        assert_eq!(template_for("Apache-2.0 OR MIT").map(|t| t.0), Some("MIT"));
        assert_eq!(template_for("MIT/Apache-2.0").map(|t| t.0), Some("MIT"));
        assert_eq!(template_for("Zlib OR Apache-2.0 OR MIT").map(|t| t.0), Some("MIT"));
        assert_eq!(template_for("(Apache-2.0 OR BSL-1.0)").map(|t| t.0), Some("BSL-1.0"));
        assert_eq!(template_for("CC0-1.0").map(|t| t.0), Some("CC0-1.0"));
        assert_eq!(template_for("MIT AND BSD-3-Clause"), None);
        assert_eq!(template_for("LGPL-2.1-or-later"), None);
    }

    #[test]
    fn fence_is_longer_than_any_backticks_inside() {
        assert!(fence("plain").starts_with("```text\n"));
        assert!(fence("a\n````\nb").starts_with("`````text\n"));
    }

    #[test]
    fn finds_license_files_by_name() {
        let dir = std::env::temp_dir().join(format!("tpl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["LICENSE-MIT", "COPYING", "license.txt", "README.md", "src.rs"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let names: Vec<String> =
            license_files(&dir).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(names, ["COPYING", "LICENSE-MIT", "license.txt"]);
    }
}
