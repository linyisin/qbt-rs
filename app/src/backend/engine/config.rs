// qbt-rs — librqbit 後端：啟動設定與各平台的預設資料夾
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 啟動設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// 預設下載資料夾。
    pub download_dir: PathBuf,
    /// qbt-rs 自己的資料（SQLite、librqbit 的續傳狀態、DHT 狀態）。
    pub data_dir: PathBuf,
    /// 監聽埠；`None` 時用上次的設定，第一次執行時隨機挑一個並記住。
    pub listen_port: Option<u16>,
    /// UPnP 自動轉送連接埠（qBittorrent 預設開啟）。
    pub upnp: bool,
    pub dht: bool,
    /// 區域網路的 peer 探索（LSD，BEP 14）。
    pub lsd: bool,
}

impl EngineConfig {
    /// 依作業系統的慣例決定預設資料夾。
    pub fn platform_default() -> EngineConfig {
        EngineConfig {
            download_dir: default_download_dir(),
            data_dir: default_data_dir(),
            listen_port: None,
            upnp: true,
            dht: true,
            lsd: true,
        }
    }
}

/// 使用者的「下載」資料夾：Linux 先看 XDG user-dirs（中文系統會是「下載」），其他平台用 ~/Downloads。
pub(super) fn default_download_dir() -> PathBuf {
    let home = home_dir();
    if cfg!(all(unix, not(target_os = "macos"))) {
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        if let Ok(text) = std::fs::read_to_string(config.join("user-dirs.dirs")) {
            if let Some(dir) = parse_xdg_download_dir(&text, &home) {
                return dir;
            }
        }
    }
    home.join("Downloads")
}

/// 解析 `user-dirs.dirs` 的 `XDG_DOWNLOAD_DIR="$HOME/下載"`。
pub(super) fn parse_xdg_download_dir(text: &str, home: &std::path::Path) -> Option<PathBuf> {
    let line = text.lines().map(str::trim).find(|l| l.starts_with("XDG_DOWNLOAD_DIR="))?;
    let value = line.trim_start_matches("XDG_DOWNLOAD_DIR=").trim().trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    (path.is_absolute() && path != home).then_some(path)
}

/// qbt-rs 的資料資料夾：Linux `$XDG_DATA_HOME/qbt-rs`、Windows `%APPDATA%\qbt-rs`、macOS `~/Library/Application Support/qbt-rs`。
pub(super) fn default_data_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("qbt-rs");
        }
    }
    if cfg!(target_os = "macos") {
        return home_dir().join("Library").join("Application Support").join("qbt-rs");
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
        .join("qbt-rs")
}

pub(super) fn home_dir() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 不另外引入亂數套件：用標準庫雜湊的隨機種子挑一個監聽埠（qBittorrent 也是第一次執行時隨機挑）。
pub(super) fn random_port() -> u16 {
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    10_000 + (hasher.finish() % 50_000) as u16
}
