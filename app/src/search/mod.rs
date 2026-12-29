// qbt-rs — 搜尋引擎（里程碑 6）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/base/search（searchpluginmanager.cpp、searchhandler.cpp、searchdownloadhandler.cpp）
// 與 src/base/utils/foreignapps.cpp（2026-11-17 版）：
//   Copyright (C) 2015-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
//   GNU General Public License version 2 or later.
// 搜尋外掛是 Python（qBittorrent 的 nova3），不翻譯，直接呼叫（CLAUDE.md）：
// - nova3 的五個檔案內嵌在執行檔裡（app/assets/nova3，BSD 授權，見該資料夾的 README），啟動時寫到
//   資料資料夾的 nova3/；磁碟上的版本比較舊時才覆蓋（`SearchPluginManager::updateNova`）。
// - 外掛放在 nova3/engines/<名稱>.py；`nova2.py --capabilities` 列出外掛的名稱、網站與支援的分類。
// - 搜尋：`python -I -Xutf8=1 nova2.py <外掛,…> <分類> <關鍵字…>`，每行一筆結果，以 `|` 分隔：
//   下載連結|名稱（百分比編碼）|大小|種子|下載者|網站|說明頁|發布時間（Unix 秒，-1 表示沒有）。
//   三分鐘沒結束就停止（`SearchHandler` 的 m_searchTimeout）。
// - 下載不是磁力連結的結果：`nova2dl.py <外掛> <網址>`，輸出「檔案路徑 網址」。
// - Python 至少要 3.13（`PythonInfo::MINIMUM_SUPPORTED_VERSION`）。

pub mod storage;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use iced::futures::{SinkExt, Stream};

use crate::platform::NoConsole;

/// nova3 內嵌的檔案：（檔名, 內容）。
const NOVA_FILES: [(&str, &str); 5] = [
    ("helpers.py", include_str!("../../assets/nova3/helpers.py")),
    ("nova2.py", include_str!("../../assets/nova3/nova2.py")),
    ("nova2dl.py", include_str!("../../assets/nova3/nova2dl.py")),
    ("novaprinter.py", include_str!("../../assets/nova3/novaprinter.py")),
    ("socks.py", include_str!("../../assets/nova3/socks.py")),
];

/// qBittorrent 要求的最低 Python 版本。
pub const MIN_PYTHON: (u32, u32) = (3, 13);
/// 搜尋最久跑多久。
const SEARCH_TIMEOUT: Duration = Duration::from_secs(180);
/// 讀外掛清單最久跑多久（會執行每個外掛最外層的程式碼）。
const PLUGIN_TIMEOUT: Duration = Duration::from_secs(60);
/// 外掛的錯誤輸出只留最後這麼多（只顯示最後一行）。
const MAX_STDERR: usize = 64 * 1024;
/// Python 的隔離模式與 UTF-8 模式（`Utils::ForeignApps` 的兩個旗標）。
const PYTHON_FLAGS: [&str; 2] = ["-I", "-Xutf8=1"];

// ───────────────────────────── Python ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PythonInfo {
    pub exe: PathBuf,
    pub version: (u32, u32, u32),
}

/// `Python 3.14.10` → (3, 14, 10)。
pub fn parse_python_version(text: &str) -> Option<(u32, u32, u32)> {
    let version = text.trim().strip_prefix("Python ")?;
    let mut parts = version.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(str::parse::<u32>);
    let major = parts.next()?.ok()?;
    let minor = parts.next()?.ok()?;
    let patch = parts.next().and_then(Result::ok).unwrap_or(0);
    Some((major, minor, patch))
}

/// 找 PATH 上的 python3 或 python（同 qBittorrent 在 Linux／macOS 的找法）；設定裡指定了路徑時只看
/// 那一個（qBittorrent `Utils::ForeignApps::pythonInfo` 先看 `pythonExecutablePath`）。版本太舊時回傳
/// 那個版本，讓介面可以說明「版本太舊」。
pub fn find_python(custom: &str) -> Option<PythonInfo> {
    let custom = custom.trim();
    let candidates: &[&str] = if !custom.is_empty() {
        &[custom]
    } else if cfg!(windows) {
        // python.org 的安裝程式不一定改 PATH，但會裝 py；沒裝 Python 時 python3 是只會開啟商店的替身。
        &["python", "py", "python3"]
    } else if cfg!(target_os = "macos") {
        // 從 Finder 啟動的程式 PATH 裡沒有 Homebrew；/usr/bin/python3 沒裝開發者工具時會跳出安裝視窗，放最後。
        &["/opt/homebrew/bin/python3", "/usr/local/bin/python3", "python3"]
    } else {
        &["python3", "python"]
    };
    for exe in candidates {
        let Ok(output) = Command::new(exe).arg("--version").stdin(Stdio::null()).no_console().output() else {
            continue;
        };
        let text =
            String::from_utf8_lossy(if output.stdout.is_empty() { &output.stderr } else { &output.stdout }).to_string();
        if let Some(version) = parse_python_version(&text) {
            return Some(PythonInfo { exe: PathBuf::from(exe), version });
        }
    }
    None
}

impl PythonInfo {
    pub fn is_supported(&self) -> bool {
        (self.version.0, self.version.1) >= MIN_PYTHON
    }
}

// ───────────────────────────── 外掛 ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    /// 模組名稱（檔名，不含 .py），也是傳給 nova2.py 的名稱。
    pub name: String,
    /// 顯示的名稱。
    pub full_name: String,
    /// 網站網址；搜尋結果用它對應回外掛。
    pub url: String,
    pub categories: Vec<String>,
    pub version: String,
    pub enabled: bool,
}

/// 檔頭 `# VERSION: 1.55` 的版本號（只看前面幾行，同 `getPluginVersion`）。
pub fn plugin_version(source: &str) -> Option<String> {
    source.lines().take(40).find_map(|line| {
        let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
        let rest = compact.strip_prefix("#VERSION:").or_else(|| compact.strip_prefix("#version:"))?;
        version_parts(rest).map(|_| rest.to_string())
    })
}

fn version_parts(text: &str) -> Option<Vec<u32>> {
    let parts: Option<Vec<u32>> = text.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty() && p.len() <= 3)
}

/// 版本比較；看不懂的版本當成最舊。
pub fn version_newer(a: &str, b: &str) -> bool {
    version_parts(a).unwrap_or_default() > version_parts(b).unwrap_or_default()
}

/// 外掛的更新來源（同 qBittorrent 的 `m_updateUrl`）。
pub const UPDATE_URL: &str =
    "https://raw.githubusercontent.com/qbittorrent/search-plugins/refs/heads/master/nova3/engines/";

/// 解析 versions.txt（每行「名稱: 版本」，`#` 開頭是註解），回傳比已安裝的新的外掛，以及格式不對的行數
/// （`SearchPluginManager::versionInfoDownloadFinished`）。
pub fn parse_versions(text: &str, installed: &[(String, String)]) -> (Vec<(String, String)>, usize) {
    let mut updates = Vec::new();
    let mut invalid = 0;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let parts: Vec<&str> = line.split(':').collect();
        let version = parts.get(1).map(|v| v.trim()).filter(|v| version_parts(v).is_some());
        let (2, Some(version)) = (parts.len(), version) else {
            invalid += 1;
            continue;
        };
        let name = parts[0].trim();
        if let Some((_, current)) = installed.iter().find(|(n, _)| n == name) {
            if version_newer(version, current) {
                updates.push((name.to_string(), version.to_string()));
            }
        }
    }
    (updates, invalid)
}

/// 外掛與 versions.txt 的大小上限。qBittorrent 沒有設上限；外掛是幾十 KB 的 .py，10 MiB 是防止
/// 惡意或錯誤的網址把記憶體吃光（本專案自訂的值）。
pub const MAX_DOWNLOAD_SIZE: usize = 10 * 1024 * 1024;

/// 下載外掛用的 HTTP client：走「一般用途」的 proxy（同 searchpluginmanager.cpp 下載外掛與
/// versions.txt 時傳的 `useProxyForGeneralPurposes()`），並且有逾時，伺服器不回應時不會一直等。
pub fn http_client() -> reqwest::Client {
    crate::net::client(crate::net::Purpose::General, std::time::Duration::from_secs(30))
}

/// 下載 versions.txt。
pub async fn fetch_versions() -> Result<String, String> {
    let response = http_client()
        .get(format!("{UPDATE_URL}versions.txt"))
        .send()
        .await
        .map_err(|_| "連不上外掛的更新伺服器，請確認網路連線後再試一次".to_string())?;
    if !response.status().is_success() {
        return Err(format!("更新伺服器暫時無法使用（HTTP {}），請稍後再試", response.status().as_u16()));
    }
    let bytes = crate::net::read_limited(response, MAX_DOWNLOAD_SIZE)
        .await
        .map_err(|_| "下載更新資訊到一半中斷了，請再試一次".to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// 解析 `nova2.py --capabilities` 的 XML。
pub fn parse_capabilities(xml: &str) -> Vec<(String, String, String, Vec<String>)> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut out = Vec::new();
    // 目前所在的層級：capabilities > 外掛 > 欄位
    let mut stack: Vec<String> = Vec::new();
    let mut current: Option<(String, String, String, Vec<String>)> = None;
    let mut text = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                if stack.len() == 1 && stack[0] == "capabilities" {
                    current = Some((name.clone(), String::new(), String::new(), Vec::new()));
                }
                stack.push(name);
                text.clear();
            }
            Ok(Event::End(_)) => {
                if stack.len() == 3 {
                    let value = text.trim().to_string();
                    if let Some(plugin) = current.as_mut() {
                        match stack[2].as_str() {
                            "name" => plugin.1 = value,
                            "url" => plugin.2 = value,
                            "categories" => plugin.3 = value.split_whitespace().map(str::to_string).collect(),
                            _ => {}
                        }
                    }
                } else if stack.len() == 2 {
                    if let Some(plugin) = current.take() {
                        out.push(plugin);
                    }
                }
                stack.pop();
                text.clear();
            }
            Ok(Event::Empty(_)) if stack.len() == 2 => {} // 例如 <categories />：沒有內容
            Ok(Event::Text(t)) if stack.len() == 3 => text.push_str(&t.xml10_content()),
            Ok(Event::GeneralRef(r)) if stack.len() == 3 => {
                let name = r.xml10_content();
                match r.resolve_char_ref() {
                    Ok(Some(c)) => text.push(c),
                    _ => text.push_str(quick_xml::escape::resolve_predefined_entity(&name).unwrap_or("")),
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// 分類的顯示名稱（`SearchPluginManager::categoryFullName`）。
pub fn category_name(category: &str) -> &str {
    match category {
        "all" => "所有分類",
        "anime" => "動畫",
        "books" => "書籍",
        "games" => "遊戲",
        "movies" => "電影",
        "music" => "音樂",
        "pictures" => "圖片",
        "software" => "軟體",
        "tv" => "電視節目",
        other => other,
    }
}

// ───────────────────────────── 結果 ─────────────────────────────

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub file_url: String,
    pub name: String,
    /// 位元組；-1 表示不知道。
    pub size: i64,
    /// -1 表示不知道。
    pub seeders: i64,
    pub leechers: i64,
    pub site_url: String,
    pub desc_link: String,
    /// Unix 秒。
    pub pub_date: Option<i64>,
}

/// 解析一行結果（`SearchHandler::parseSearchResult`）。網站欄位之後的欄位可以省略。
pub fn parse_result(line: &str) -> Option<SearchResult> {
    let parts: Vec<&str> = line.split('|').map(str::trim).collect();
    if parts.len() <= 5 {
        return None;
    }
    let count = |s: &str| s.parse::<i64>().ok().filter(|v| *v >= 0).unwrap_or(-1);
    Some(SearchResult {
        file_url: parts[0].to_string(),
        name: percent_decode(parts[1]),
        size: parts[2].parse().unwrap_or(-1),
        seeders: count(parts[3]),
        leechers: count(parts[4]),
        site_url: parts[5].to_string(),
        desc_link: parts.get(6).map_or(String::new(), std::string::ToString::to_string),
        pub_date: parts.get(7).and_then(|s| s.parse::<i64>().ok()).filter(|s| *s > 0),
    })
}

/// URL 百分比解碼（`QUrl::fromPercentEncoding`），解出來的位元組當 UTF-8。
fn percent_decode(text: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        (b as char).to_digit(16).map(|d| d as u8)
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 搜尋過程中的事件。
#[derive(Clone, Debug)]
pub enum SearchEvent {
    Results(Vec<SearchResult>),
    /// 結束；`Err` 是給使用者看的錯誤說明。
    Finished(Result<(), String>),
}

// ───────────────────────────── 引擎 ─────────────────────────────

/// nova3 的位置與外掛清單。
#[derive(Clone, Debug)]
pub struct SearchEngine {
    pub python: Option<PythonInfo>,
    /// 資料資料夾的 nova3/；`None` 表示沒有地方放（mock 模式）。
    pub dir: Option<PathBuf>,
    pub plugins: Vec<PluginInfo>,
    disabled: BTreeSet<String>,
    /// nova3 的檔案寫好了、Python 也找過了（見 `prepare`）。
    prepared: bool,
}

impl SearchEngine {
    /// 還沒準備好的引擎；要用的時候再呼叫 `prepare`（搜尋預設是關著的，不必每次啟動都執行 Python）。
    pub fn new(data_dir: Option<&Path>) -> Self {
        let dir = data_dir.map(|d| d.join("nova3"));
        let disabled = dir.as_ref().map(|d| load_disabled(d)).unwrap_or_default();
        SearchEngine { python: None, dir, plugins: Vec::new(), disabled, prepared: false }
    }

    /// 第一次要用時：準備 nova3 資料夾（寫入內嵌的檔案）並找 Python（`python` 是設定裡指定的路徑）。
    /// 外掛清單要另外呼叫 `load_plugins_task`。
    pub fn prepare(&mut self, python: &str) -> Result<(), String> {
        if std::mem::replace(&mut self.prepared, true) {
            return Ok(());
        }
        self.python = find_python(python);
        let Some(dir) = &self.dir else { return Ok(()) };
        install_nova(dir).map_err(|e| format!("無法建立搜尋引擎的資料夾「{}」：{e}", dir.display()))
    }

    pub fn engines_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("engines"))
    }

    /// 可以搜尋了嗎；不行的話回傳原因與處理方式。
    pub fn readiness(&self) -> Result<(), String> {
        match &self.python {
            None => Err(format!(
                "找不到 Python，搜尋引擎需要 Python {}.{} 以上的版本。請安裝 Python 後重新啟動 qbt-rs。",
                MIN_PYTHON.0, MIN_PYTHON.1
            )),
            Some(p) if !p.is_supported() => Err(format!(
                "目前的 Python 是 {}.{}.{}，搜尋引擎需要 {}.{} 以上的版本。請更新 Python 後重新啟動 qbt-rs。",
                p.version.0, p.version.1, p.version.2, MIN_PYTHON.0, MIN_PYTHON.1
            )),
            Some(_) if self.dir.is_none() => Err("目前的模式沒有地方放搜尋外掛（mock 後端）。".into()),
            Some(_) => Ok(()),
        }
    }

    pub fn enabled_plugins(&self) -> Vec<&PluginInfo> {
        self.plugins.iter().filter(|p| p.enabled).collect()
    }

    pub fn plugin_by_site(&self, url: &str) -> Option<&PluginInfo> {
        self.plugins.iter().find(|p| p.url == url)
    }

    /// 外掛清單（`SearchPluginManager::update`）：執行 `nova2.py --capabilities`。
    pub fn load_plugins_task(&self) -> impl std::future::Future<Output = Result<Vec<PluginInfo>, String>> + use<> {
        let python = self.python.clone();
        let dir = self.dir.clone();
        let disabled = self.disabled.clone();
        // 同 qBittorrent `applyProxySettings`：全域 proxy 的「一般用途」。
        let env = crate::net::current().search_env();
        async move {
            let (Some(python), Some(dir)) = (python, dir) else { return Ok(Vec::new()) };
            let mut command = tokio::process::Command::new(&python.exe);
            command.envs(env).args(PYTHON_FLAGS).arg(dir.join("nova2.py")).arg("--capabilities");
            let output = run_to_end(command, PLUGIN_TIMEOUT)
                .await?
                .ok_or("讀取搜尋外掛花太久，已經停止；可能是某個外掛有問題，請移除最近安裝的外掛再試一次")?;
            let xml = String::from_utf8_lossy(&output.stdout);
            let mut plugins: Vec<PluginInfo> = parse_capabilities(&xml)
                .into_iter()
                .map(|(name, full_name, url, categories)| {
                    let source =
                        std::fs::read_to_string(dir.join("engines").join(format!("{name}.py"))).unwrap_or_default();
                    PluginInfo {
                        enabled: !disabled.contains(&name),
                        version: plugin_version(&source).unwrap_or_default(),
                        name,
                        full_name,
                        url,
                        categories,
                    }
                })
                .collect();
            plugins.sort_by_key(|p| p.full_name.to_lowercase());
            Ok(plugins)
        }
    }

    pub fn set_enabled(&mut self, name: &str, enabled: bool) -> Result<(), String> {
        if let Some(p) = self.plugins.iter_mut().find(|p| p.name == name) {
            p.enabled = enabled;
        }
        if enabled {
            self.disabled.remove(name);
        } else {
            self.disabled.insert(name.to_string());
        }
        match &self.dir {
            Some(dir) => save_disabled(dir, &self.disabled).map_err(|e| format!("無法儲存外掛設定：{e}")),
            None => Ok(()),
        }
    }

    /// 安裝外掛檔（`installPlugin_impl`）：同名而且版本不比較新時不安裝。回傳外掛名稱。
    /// 安裝後要重新載入外掛清單，nova2 認不得的檔案由呼叫的人移除（`remove_failed_install`）。
    pub fn install(&self, file_name: &str, source: &str) -> Result<String, String> {
        let Some(engines) = self.engines_dir() else { return Err("目前的模式沒有地方放搜尋外掛".into()) };
        let name = file_name.trim_end_matches(".py");
        let valid = !name.is_empty()
            && file_name.ends_with(".py")
            && !name.starts_with('_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err("外掛檔的名稱要是英文字母、數字或底線，而且以 .py 結尾".into());
        }
        let incoming = plugin_version(source).unwrap_or_default();
        if let Some(existing) = self.plugins.iter().find(|p| p.name == name) {
            if !version_newer(&incoming, &existing.version) {
                return Err(format!("已經安裝了相同或更新的版本（{}）", existing.version));
            }
        }
        clear_python_cache(self.dir.as_deref());
        std::fs::write(engines.join(format!("{name}.py")), source).map_err(|e| format!("無法寫入外掛檔：{e}"))?;
        Ok(name.to_string())
    }

    /// 安裝後 nova2 沒認出來的外掛：刪掉（同原版：不支援的外掛不保留）。
    pub fn remove_failed_install(&self, name: &str) {
        if let Some(engines) = self.engines_dir() {
            let _ = std::fs::remove_file(engines.join(format!("{name}.py")));
        }
    }

    /// 移除外掛（`uninstallPlugin`）：刪掉 engines/ 底下 `<名稱>.*` 的檔案。
    pub fn uninstall(&mut self, name: &str) -> Result<(), String> {
        let Some(engines) = self.engines_dir() else { return Ok(()) };
        clear_python_cache(self.dir.as_deref());
        if let Ok(entries) = std::fs::read_dir(&engines) {
            for entry in entries.flatten() {
                let file = entry.file_name().to_string_lossy().to_string();
                if file.strip_prefix(name).is_some_and(|rest| rest.starts_with('.')) {
                    std::fs::remove_file(entry.path()).map_err(|e| format!("無法刪除外掛檔：{e}"))?;
                }
            }
        }
        self.plugins.retain(|p| p.name != name);
        Ok(())
    }

    /// 「檢查更新」（`SearchPluginManager::checkForUpdates`）：從外掛網站的 versions.txt 找出比已安裝
    /// 版本新的外掛。回傳（外掛名稱, 新版本）。
    pub fn installed_versions(&self) -> Vec<(String, String)> {
        self.plugins.iter().map(|p| (p.name.clone(), p.version.clone())).collect()
    }

    /// 開始搜尋，回傳事件的串流。中途丟掉串流（停止搜尋）會結束 Python 程序。
    pub fn search(
        &self,
        plugins: Vec<String>,
        category: String,
        pattern: String,
    ) -> impl Stream<Item = SearchEvent> + use<> {
        let python = self.python.clone();
        let dir = self.dir.clone();
        // 同 qBittorrent `applyProxySettings`：全域 proxy 的「一般用途」。
        let env = crate::net::current().search_env();
        iced::stream::channel(64, async move |mut output: iced::futures::channel::mpsc::Sender<SearchEvent>| {
            let result = run_search(python, dir, env, plugins, category, pattern, &mut output).await;
            let _ = output.send(SearchEvent::Finished(result)).await;
        })
    }

    /// 下載不是磁力連結的結果（`SearchDownloadHandler`），回傳下載好的 .torrent 檔路徑。
    pub fn download_task(
        &self,
        plugin: String,
        url: String,
    ) -> impl std::future::Future<Output = Result<String, String>> + use<> {
        let python = self.python.clone();
        let dir = self.dir.clone();
        // 同 qBittorrent `applyProxySettings`：全域 proxy 的「一般用途」。
        let env = crate::net::current().search_env();
        async move {
            let (Some(python), Some(dir)) = (python, dir) else {
                return Err("搜尋引擎還沒準備好".to_string());
            };
            let mut command = tokio::process::Command::new(&python.exe);
            command.envs(env).args(PYTHON_FLAGS).arg(dir.join("nova2dl.py")).arg(&plugin).arg(&url);
            let output = run_to_end(command, SEARCH_TIMEOUT)
                .await?
                .ok_or("下載 .torrent 檔花太久，已經停止；網站可能暫時無法使用，請稍後再試")?;
            let line = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let parts: Vec<&str> = line.split(' ').collect();
            if output.status.success() && parts.len() == 2 {
                Ok(parts[0].to_string())
            } else {
                let stderr = String::from_utf8_lossy(&output.stderr);
                Err(stderr.lines().last().unwrap_or("外掛沒有回傳檔案").trim().to_string())
            }
        }
    }
}

/// 執行到結束；超過時間就停止程序並回傳 `None`。
async fn run_to_end(
    mut command: tokio::process::Command,
    timeout: Duration,
) -> Result<Option<std::process::Output>, String> {
    command.stdin(Stdio::null()).kill_on_drop(true).no_console();
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(output) => output.map(Some).map_err(|e| format!("無法執行 Python：{e}")),
        Err(_) => Ok(None),
    }
}

/// 讀到結束，只留最後 `MAX_STDERR` bytes。
async fn read_tail(mut from: impl tokio::io::AsyncRead + Unpin) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    let mut tail = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        tail.extend_from_slice(&buf[..n]);
        let excess = tail.len().saturating_sub(MAX_STDERR);
        tail.drain(..excess);
    }
    tail
}

async fn run_search(
    python: Option<PythonInfo>,
    dir: Option<PathBuf>,
    env: Vec<(&'static str, String)>,
    plugins: Vec<String>,
    category: String,
    pattern: String,
    output: &mut iced::futures::channel::mpsc::Sender<SearchEvent>,
) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let (Some(python), Some(dir)) = (python, dir) else { return Err("搜尋引擎還沒準備好".into()) };
    let mut child = tokio::process::Command::new(&python.exe)
        .envs(env)
        .args(PYTHON_FLAGS)
        .arg(dir.join("nova2.py"))
        .arg(plugins.join(","))
        .arg(&category)
        // 同原版：關鍵字以空白分開，每個詞一個參數（雙引號由 nova2 處理）。
        .args(pattern.split(' ').filter(|w| !w.is_empty()))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .no_console()
        .spawn()
        .map_err(|e| format!("無法執行 Python：{e}"))?;
    let stdout = child.stdout.take().ok_or("無法讀取搜尋結果")?;
    let stderr = child.stderr.take().ok_or("無法讀取搜尋結果")?;
    let results = async {
        let mut stdout = BufReader::new(stdout);
        let mut line = Vec::new();
        // 逐行讀位元組：外掛可能輸出不是 UTF-8 的內容，那一行有問題不影響後面的。
        while let Ok(1..) = stdout.read_until(b'\n', &mut line).await {
            if let Some(result) = parse_result(String::from_utf8_lossy(&line).trim_end()) {
                let _ = output.send(SearchEvent::Results(vec![result])).await;
            }
            line.clear();
        }
    };
    // 錯誤輸出要同時讀：管線滿了外掛就會停下來等，搜尋永遠不會結束。
    let run = async {
        let ((), errors, status) = tokio::join!(results, read_tail(stderr), child.wait());
        (errors, status)
    };
    let Ok((errors, status)) = tokio::time::timeout(SEARCH_TIMEOUT, run).await else {
        // `kill_on_drop`：離開這個函式時程序就會被結束。
        return Err("搜尋超過三分鐘還沒結束，已經停止；可以減少同時使用的外掛再試一次".into());
    };
    let status = status.map_err(|e| format!("搜尋程序異常結束：{e}"))?;
    let errors = String::from_utf8_lossy(&errors);
    if status.success() {
        Ok(())
    } else {
        let last = errors.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        Err(if last.is_empty() {
            "搜尋外掛發生錯誤".to_string()
        } else {
            format!("搜尋外掛發生錯誤：{last}")
        })
    }
}

/// 寫入 nova3 的檔案（`updateNova`）：磁碟上沒有、或內嵌的版本比較新時才寫。
pub fn install_nova(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("engines"))?;
    for init in [dir.join("__init__.py"), dir.join("engines").join("__init__.py")] {
        if !init.exists() {
            std::fs::write(init, "")?;
        }
    }
    for (name, bundled) in NOVA_FILES {
        let path = dir.join(name);
        let on_disk = std::fs::read_to_string(&path).ok();
        let disk_version = on_disk.as_deref().and_then(plugin_version).unwrap_or_default();
        let bundled_version = plugin_version(bundled).unwrap_or_default();
        if on_disk.is_none() || version_newer(&bundled_version, &disk_version) {
            std::fs::write(&path, bundled)?;
        }
    }
    Ok(())
}

/// 刪掉 Python 的位元組碼快取（`clearPythonCache`），避免換外掛後還執行舊的程式碼。
fn clear_python_cache(dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    for cache in [dir.join("__pycache__"), dir.join("engines").join("__pycache__")] {
        let _ = std::fs::remove_dir_all(cache);
    }
}

fn disabled_file(dir: &Path) -> PathBuf {
    dir.join("disabled_engines.txt")
}

fn load_disabled(dir: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(disabled_file(dir))
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

fn save_disabled(dir: &Path, disabled: &BTreeSet<String>) -> std::io::Result<()> {
    let text: Vec<&str> = disabled.iter().map(String::as_str).collect();
    std::fs::write(disabled_file(dir), text.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 連網測試：從 qBittorrent 的外掛庫安裝 torrentscsv 外掛，用系統的 Python 真的搜尋一次，
    /// 再檢查更新。`cargo test online_search_plugin -- --ignored --nocapture`
    #[test]
    #[ignore = "需要網路與 Python"]
    fn online_search_plugin() {
        use iced::futures::StreamExt;
        let dir = std::env::temp_dir().join(format!("qbt-rs-online-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let mut engine = SearchEngine::new(Some(&dir));
        let error = engine.prepare("").err();
        assert!(error.is_none(), "{error:?}");
        engine.readiness().expect("要有可以用的 Python");
        let source = rt.block_on(async {
            reqwest::get(format!("{UPDATE_URL}torrentscsv.py"))
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap()
        });
        println!("外掛版本 {:?}", plugin_version(&source));
        assert_eq!(engine.install("torrentscsv.py", &source).unwrap(), "torrentscsv");
        engine.plugins = rt.block_on(engine.load_plugins_task()).unwrap();
        let plugin = engine.plugins.iter().find(|p| p.name == "torrentscsv").expect("nova2 認得這個外掛");
        println!("{} {} {} 分類 {:?}", plugin.full_name, plugin.url, plugin.version, plugin.categories);

        let events: Vec<SearchEvent> =
            rt.block_on(engine.search(vec!["torrentscsv".into()], "all".into(), "debian".into()).collect());
        let mut results = Vec::new();
        let mut finished = None;
        for event in events {
            match event {
                SearchEvent::Results(r) => results.extend(r),
                SearchEvent::Finished(r) => finished = Some(r),
            }
        }
        println!("結束：{finished:?}，{} 筆結果", results.len());
        for r in results.iter().take(5) {
            println!(
                "  {} | {} B | 種子 {} 下載者 {} | {} | {:?}",
                r.name,
                r.size,
                r.seeders,
                r.leechers,
                &r.file_url[..r.file_url.len().min(60)],
                r.pub_date
            );
        }
        assert_eq!(finished, Some(Ok(())));
        assert!(!results.is_empty());
        assert!(results.iter().all(|r| !r.name.is_empty() && !r.file_url.is_empty()));
        assert!(results.iter().any(|r| r.file_url.starts_with("magnet:") && r.size > 0 && r.seeders >= 0));
        assert!(results.iter().all(|r| engine.plugin_by_site(&r.site_url).is_some()), "結果要能對回外掛");

        // 檢查更新：剛裝的是最新版，不應該有要更新的外掛。
        let versions = rt.block_on(fetch_versions()).unwrap();
        let (updates, invalid) = parse_versions(&versions, &engine.installed_versions());
        println!("versions.txt {} 行，格式不對 {invalid} 行，要更新：{updates:?}", versions.lines().count());
        assert!(versions.lines().any(|l| l.starts_with("torrentscsv:")));
        assert_eq!(invalid, 0);
        assert!(updates.iter().all(|(name, _)| name != "torrentscsv"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 外掛寫了一大堆錯誤訊息，結果裡還有不是 UTF-8 的行：搜尋照樣結束，其他結果都收得到。
    #[test]
    fn noisy_plugin_does_not_hang_the_search() {
        use iced::futures::StreamExt;
        let dir = std::env::temp_dir().join(format!("qbt-rs-noisy-search-{}", std::process::id()));
        let mut engine = SearchEngine::new(Some(&dir));
        engine.prepare("").unwrap();
        if engine.python.is_none() {
            eprintln!("沒有 Python，略過");
            return;
        }
        // 換成假的 nova2：不必有外掛，也不連網路。
        let script = r#"
import sys
sys.stderr.write("x" * 1_000_000 + "\n")
line = b"magnet:?xt=urn:btih:%s|name|1|2|3|https://site\n"
sys.stdout.buffer.write(line % b"a" + b"\xff\xfe|bad\n" + line % b"b")
sys.stdout.flush()
sys.stderr.write("last line\n")
sys.exit(1)
"#;
        std::fs::write(dir.join("nova3").join("nova2.py"), script).unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let events: Vec<SearchEvent> = rt.block_on(async {
            let search = engine.search(vec!["x".into()], "all".into(), "y".into());
            tokio::time::timeout(Duration::from_secs(20), search.collect()).await.expect("搜尋卡住了")
        });
        let _ = std::fs::remove_dir_all(&dir);
        let found = events.iter().filter(|e| matches!(e, SearchEvent::Results(_))).count();
        assert_eq!(found, 2);
        let Some(SearchEvent::Finished(Err(error))) = events.last() else { panic!("要回報錯誤：{events:?}") };
        assert!(error.contains("last line"), "{error}");
    }

    #[test]
    fn versions_txt_finds_newer_plugins() {
        let installed = vec![("eztv".to_string(), "1.15".to_string()), ("piratebay".to_string(), "3.3".to_string())];
        let text = "# comment\neztv: 1.16\npiratebay: 3.3\nother: 9.9\nbroken line\nbad: x.y\n";
        let (updates, invalid) = parse_versions(text, &installed);
        assert_eq!(updates, vec![("eztv".to_string(), "1.16".to_string())]);
        assert_eq!(invalid, 2);
    }
    use iced::futures::StreamExt;

    #[test]
    fn versions_and_python() {
        assert_eq!(parse_python_version("Python 3.14.10\n"), Some((3, 14, 10)));
        assert_eq!(parse_python_version("Python 3.13.0rc1"), Some((3, 13, 0)));
        assert_eq!(parse_python_version("not python"), None);
        assert_eq!(plugin_version("#VERSION: 1.55\nimport x"), Some("1.55".into()));
        assert_eq!(plugin_version("# version : 2.0.1"), Some("2.0.1".into()));
        assert_eq!(plugin_version("print('no version')"), None);
        assert!(version_newer("1.10", "1.9"));
        assert!(!version_newer("1.5", "1.5"));
        assert!(version_newer("1.0", ""));
        assert!(plugin_version(NOVA_FILES[1].1).is_some(), "內嵌的 nova2.py 有版本號");
        // 指定了路徑就只看那一個（不會退回 PATH 上的 python3）。
        assert_eq!(find_python("/不存在/python3"), None);
    }

    #[test]
    fn result_lines() {
        let r = parse_result("magnet:?xt=urn:btih:abc|Big%20Buck%20Bunny%20%E4%B8%AD%E6%96%87|1073741824|12|3|https://site.example|https://site.example/1|1700000000").unwrap();
        assert_eq!(r.name, "Big Buck Bunny 中文");
        assert_eq!((r.size, r.seeders, r.leechers), (1_073_741_824, 12, 3));
        assert_eq!(r.desc_link, "https://site.example/1");
        assert_eq!(r.pub_date, Some(1_700_000_000));
        let r = parse_result("http://x/a.torrent|name|-1|-5|abc|https://site").unwrap();
        assert_eq!((r.size, r.seeders, r.leechers, r.pub_date), (-1, -1, -1, None));
        assert!(parse_result("too|few|fields").is_none());
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn capabilities_xml() {
        let xml = "<capabilities>\n  <demo>\n    <name>Demo &amp; Co</name>\n    <url>https://demo.example</url>\n    <categories>movies tv</categories>\n  </demo>\n  <other>\n    <name>Other</name>\n    <url>https://o</url>\n    <categories />\n  </other>\n</capabilities>";
        let caps = parse_capabilities(xml);
        assert_eq!(caps.len(), 2);
        assert_eq!(
            caps[0],
            ("demo".into(), "Demo & Co".into(), "https://demo.example".into(), vec!["movies".into(), "tv".into()])
        );
        assert!(caps[1].3.is_empty());
    }

    /// 測試用的假外掛：印出兩筆結果，第二筆是 .torrent 網址（下載時寫出一個檔案）。
    const FAKE_PLUGIN: &str = r#"# VERSION: 1.0
from novaprinter import prettyPrinter


class fake(object):
    url = 'https://fake.example'
    name = 'Fake Engine'
    supported_categories = {'all': '0', 'movies': '1'}

    def search(self, what, cat='all'):
        prettyPrinter({'link': 'magnet:?xt=urn:btih:' + '1' * 40, 'name': what + ' 一', 'size': '1.5 GB',
                       'seeds': 10, 'leech': 2, 'engine_url': self.url, 'desc_link': 'https://fake.example/1',
                       'pub_date': 1700000000})
        prettyPrinter({'link': 'https://fake.example/2.torrent', 'name': cat, 'size': 100,
                       'seeds': 1, 'leech': 0, 'engine_url': self.url})

    def download_torrent(self, url):
        import tempfile
        path = tempfile.mktemp(suffix='.torrent')
        open(path, 'wb').write(b'd4:infod4:name1:xee')
        print(path + ' ' + url)
"#;

    #[tokio::test]
    async fn real_nova2_with_a_fake_plugin() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut engine = SearchEngine::new(Some(&dir));
        let error = engine.prepare("").err();
        assert!(error.is_none());
        if engine.readiness().is_err() {
            eprintln!("略過：這台沒有 Python {}.{} 以上的版本", MIN_PYTHON.0, MIN_PYTHON.1);
            return;
        }
        assert!(dir.join("nova3/nova2.py").exists(), "nova3 檔案寫好了");

        assert!(engine.install("bad name.py", FAKE_PLUGIN).is_err());
        assert_eq!(engine.install("fake.py", FAKE_PLUGIN).unwrap(), "fake");
        engine.plugins = engine.load_plugins_task().await.unwrap();
        assert_eq!(engine.plugins.len(), 1);
        let plugin = &engine.plugins[0];
        assert_eq!((plugin.full_name.as_str(), plugin.version.as_str()), ("Fake Engine", "1.0"));
        assert_eq!(plugin.categories, vec!["movies".to_string()]);
        assert!(engine.install("fake.py", FAKE_PLUGIN).is_err(), "同一個版本不重裝");

        let events: Vec<SearchEvent> =
            engine.search(vec!["fake".into()], "movies".into(), "大雄 兔".into()).collect().await;
        let results: Vec<SearchResult> = events
            .iter()
            .filter_map(|e| match e {
                SearchEvent::Results(r) => Some(r.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(matches!(events.last(), Some(SearchEvent::Finished(Ok(())))), "{events:?}");
        assert_eq!(results.len(), 2);
        // nova2 先把關鍵字做百分比編碼再交給外掛（urllib.parse.quote），外掛自己決定怎麼用。
        assert_eq!(results[0].name, "%E5%A4%A7%E9%9B%84%20%E5%85%94 一");
        assert_eq!(results[0].size, 1_610_612_736);
        assert_eq!(results[1].name, "movies");

        let path = engine.download_task("fake".into(), "https://fake.example/2.torrent".into()).await.unwrap();
        assert!(std::path::Path::new(&path).exists());
        let _ = std::fs::remove_file(path);

        engine.set_enabled("fake", false).unwrap();
        let reloaded = SearchEngine::new(Some(&dir));
        assert!(reloaded.disabled.contains("fake"), "停用的外掛記下來了");
        engine.uninstall("fake").unwrap();
        assert!(!dir.join("nova3/engines/fake.py").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
