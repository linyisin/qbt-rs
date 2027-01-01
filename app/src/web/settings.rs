// qbt-rs — 網頁介面的設定：保存、檢查、HTTPS 憑證
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent「選項 → 網頁 UI」（src/gui/optionsdialog.cpp、src/base/preferences.cpp）。和它不同：
//   - 預設只有這台電腦能連，要讓其他電腦連線得另外勾選。
//   - 密碼由使用者設定，沒有密碼不能啟用；沒有「本機不用登入」的選項。
//   - 金鑰只存雜湊，產生時顯示一次。
//
// 存在資料資料夾的 web.json，只有自己能讀。

use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};

use super::Settings;
use crate::backend::BackendError;

const FILE_NAME: &str = "web.json";
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// 密碼最少幾個字。
pub const MIN_PASSWORD_CHARS: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSettings {
    pub enabled: bool,
    pub port: u16,
    /// 讓其他電腦連線；否則只聽 127.0.0.1。
    pub other_computers: bool,
    pub username: String,
    /// `password::generate` 的格式；空的是還沒設定。
    pub password: String,
    /// 金鑰的雜湊（`hash_key`）。
    pub api_key: Option<String>,
    pub domains: Vec<String>,
    pub https: bool,
    /// PEM 檔的路徑。
    pub certificate: String,
    pub private_key: String,
}

impl Default for WebSettings {
    fn default() -> Self {
        WebSettings {
            enabled: false,
            port: 8080,
            other_computers: false,
            username: "admin".into(),
            password: String::new(),
            api_key: None,
            domains: Vec::new(),
            https: false,
            certificate: String::new(),
            private_key: String::new(),
        }
    }
}

/// 金鑰是 32 位元組的隨機數，猜不到，所以用一般的雜湊就夠（不像密碼要用 PBKDF2）。
pub fn hash_key(key: &str) -> String {
    let hash = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, key.as_bytes());
    hash.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

impl WebSettings {
    /// 缺少或看不懂的用預設值；檔案壞掉時不會啟用。
    pub fn load(data_dir: &Path) -> Self {
        let read = || {
            let file = std::fs::File::open(data_dir.join(FILE_NAME)).ok()?;
            if file.metadata().ok()?.len() > MAX_FILE_BYTES {
                return None;
            }
            serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)).ok()
        };
        let Some(v) = read() else { return WebSettings::default() };
        let base = WebSettings::default();
        let text = |name: &str| v[name].as_str().unwrap_or_default().to_string();
        let flag = |name: &str| v[name].as_bool().unwrap_or(false);
        WebSettings {
            enabled: flag("enabled"),
            port: v["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(base.port),
            other_computers: flag("other_computers"),
            username: Some(text("username")).filter(|n| !n.is_empty()).unwrap_or(base.username),
            password: text("password_pbkdf2"),
            api_key: Some(text("api_key_sha256")).filter(|k| !k.is_empty()),
            domains: v["domains"].as_array().into_iter().flatten().filter_map(|d| d.as_str().map(Into::into)).collect(),
            https: flag("https"),
            certificate: text("certificate"),
            private_key: text("private_key"),
        }
    }

    /// 先寫暫存檔再改名；檔案從建立時就只有自己能讀。
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let value = json!({
            "enabled": self.enabled,
            "port": self.port,
            "other_computers": self.other_computers,
            "username": self.username,
            "password_pbkdf2": self.password,
            "api_key_sha256": self.api_key,
            "domains": self.domains,
            "https": self.https,
            "certificate": self.certificate,
            "private_key": self.private_key,
        });
        std::fs::create_dir_all(data_dir)?;
        let temp = data_dir.join(format!("{FILE_NAME}.tmp"));
        // 上次留下來的暫存檔權限可能不對：重新建立。
        match std::fs::remove_file(&temp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temp)?;
        file.write_all(format!("{value:#}").as_bytes())?;
        drop(file);
        std::fs::rename(&temp, data_dir.join(FILE_NAME))
    }

    /// 可以拿來啟動伺服器的設定；沒有啟用是 `None`。
    pub fn server(&self) -> Result<Option<Settings>, BackendError> {
        if !self.enabled {
            return Ok(None);
        }
        if self.password.is_empty() {
            return Err(BackendError::new("網頁介面還沒有密碼", "請在「設定 → 網頁介面」設定密碼"));
        }
        let ip = if self.other_computers { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
        Ok(Some(Settings {
            address: SocketAddr::from((ip, self.port)),
            username: self.username.clone(),
            password: self.password.clone(),
            api_key: self.api_key.clone(),
            domains: self.domains.clone(),
            tls: if self.https { Some(tls(&self.certificate, &self.private_key)?) } else { None },
        }))
    }
}

/// 讀憑證與私鑰（PEM）。
fn tls(certificate: &str, key: &str) -> Result<Arc<rustls::ServerConfig>, BackendError> {
    let bad = |what: &str, why: String| {
        BackendError::new(format!("不能使用這個{what}"), "請選擇 PEM 格式的檔案，憑證和私鑰要是同一組").with_detail(why)
    };
    let certificates = CertificateDer::pem_file_iter(certificate)
        .and_then(|list| list.collect::<Result<Vec<_>, _>>())
        .map_err(|e| bad("憑證", e.to_string()))?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| bad("私鑰", e.to_string()))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_no_client_auth().with_single_cert(certificates, key))
        .map_err(|e| bad("憑證", e.to_string()))?;
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(std::path::PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let path = std::env::temp_dir().join(format!("qbt-rs-web-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Dir(path)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn saved_settings_come_back_and_only_the_owner_can_read_them() {
        let dir = Dir::new("save");
        assert_eq!(WebSettings::load(&dir.0), WebSettings::default(), "沒有檔案");
        let settings = WebSettings {
            enabled: true,
            port: 9000,
            other_computers: true,
            username: "我".into(),
            password: "a:b".into(),
            api_key: Some(hash_key("x")),
            domains: vec!["nas.local".into()],
            https: true,
            certificate: "/a".into(),
            private_key: "/b".into(),
        };
        settings.save(&dir.0).unwrap();
        settings.save(&dir.0).unwrap();
        assert_eq!(WebSettings::load(&dir.0), settings);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.0.join(FILE_NAME)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(dir.0.join(FILE_NAME), "{ 壞掉").unwrap();
        assert!(!WebSettings::load(&dir.0).enabled);
        std::fs::write(dir.0.join(FILE_NAME), r#"{"enabled":true,"port":99999}"#).unwrap();
        let odd = WebSettings::load(&dir.0);
        assert_eq!((odd.port, odd.username.as_str()), (8080, "admin"));
        assert!(odd.server().is_err(), "沒有密碼不能啟用");
    }

    #[test]
    fn only_this_computer_unless_asked() {
        let on = WebSettings { enabled: true, password: "a:b".into(), ..WebSettings::default() };
        assert!(WebSettings::default().server().unwrap().is_none());
        assert!(on.server().unwrap().unwrap().address.ip().is_loopback());
        let all = WebSettings { other_computers: true, ..on.clone() };
        assert!(all.server().unwrap().unwrap().address.ip().is_unspecified());
        let missing = WebSettings { https: true, certificate: "/沒有".into(), private_key: "/沒有".into(), ..on };
        assert!(missing.server().is_err());
    }
}
