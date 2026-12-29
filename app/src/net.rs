// qbt-rs — proxy 設定（qBittorrent「選項 → 連線 → Proxy 伺服器」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent：
//   - src/base/net/proxyconfigurationmanager.cpp：類型、主機、連接埠（預設 8080）、驗證、透過 proxy
//     查詢主機名稱（預設開啟）。
//   - src/base/preferences.cpp 的 Network/Proxy/Profiles：BitTorrent、RSS、一般用途三個「使用 proxy」
//     （預設都關閉）；sessionimpl.cpp 的 ProxyPeerConnections（peer 連線也走 proxy，預設關閉）。
//   - src/base/search/searchpluginmanager.cpp 的 applyProxySettings：搜尋外掛只在「一般用途」開啟時用。
//
// 和 qBittorrent 不同：只有 SOCKS5 與 HTTP（qBittorrent 還有 SOCKS4，引擎不支援）；DHT 與 UDP tracker
// 不經過 proxy（引擎不支援 UDP 經 proxy）。
//
// BitTorrent 的部分在建立引擎時套用（下次啟動生效）；RSS 與一般用途的部分馬上生效：這裡保存目前的
// 設定，下載時依用途取用對應的 HTTP client。

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyKind {
    #[default]
    None,
    Socks5,
    Http,
}

impl ProxyKind {
    pub const ALL: [ProxyKind; 3] = [ProxyKind::None, ProxyKind::Socks5, ProxyKind::Http];

    pub fn label(self) -> &'static str {
        match self {
            ProxyKind::None => "不使用",
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Http => "HTTP",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ProxyKind::None => "none",
            ProxyKind::Socks5 => "socks5",
            ProxyKind::Http => "http",
        }
    }

    pub fn from_key(key: &str) -> Option<ProxyKind> {
        ProxyKind::ALL.into_iter().find(|k| k.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxySettings {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub auth: bool,
    pub username: String,
    /// qBittorrent 同樣以未加密的方式儲存。
    pub password: String,
    /// 透過 proxy 查詢主機名稱（SOCKS5 用 socks5h://）。
    pub hostname_lookup: bool,
    /// 用於 BitTorrent（tracker；`peers` 開啟時連 peer 也用）。
    pub bittorrent: bool,
    pub peers: bool,
    pub rss: bool,
    /// 一般用途：搜尋外掛、下載 tracker 清單、GeoIP 資料庫。
    pub general: bool,
}

impl Default for ProxySettings {
    fn default() -> Self {
        ProxySettings {
            kind: ProxyKind::None,
            host: String::new(),
            port: 8080,
            auth: false,
            username: String::new(),
            password: String::new(),
            hostname_lookup: true,
            bittorrent: false,
            peers: false,
            rss: false,
            general: false,
        }
    }
}

/// 網址裡的使用者名稱與密碼要編碼（RFC 3986 的 userinfo）。
fn encode_userinfo(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl ProxySettings {
    /// proxy 的網址；沒有設定 proxy 時回傳 `None`。
    pub fn url(&self) -> Option<String> {
        let host = self.host.trim();
        if self.kind == ProxyKind::None || host.is_empty() || self.port == 0 {
            return None;
        }
        let scheme = match self.kind {
            ProxyKind::Socks5 if self.hostname_lookup => "socks5h",
            ProxyKind::Socks5 => "socks5",
            _ => "http",
        };
        let auth = if self.auth && !self.username.is_empty() {
            format!("{}:{}@", encode_userinfo(&self.username), encode_userinfo(&self.password))
        } else {
            String::new()
        };
        // IPv6 位址要加中括號。
        let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
        Some(format!("{scheme}://{auth}{host}:{}", self.port))
    }

    pub fn bittorrent_url(&self) -> Option<String> {
        self.url().filter(|_| self.bittorrent)
    }

    pub fn rss_url(&self) -> Option<String> {
        self.url().filter(|_| self.rss)
    }

    pub fn general_url(&self) -> Option<String> {
        self.url().filter(|_| self.general)
    }

    /// 搜尋外掛（Python）的環境變數，同 qBittorrent `applyProxySettings`：HTTP proxy 給 urllib 的
    /// http_proxy／https_proxy，SOCKS 給 nova3 helpers 的 qbt_socks_proxy。
    pub fn search_env(&self) -> Vec<(&'static str, String)> {
        match self.general_url() {
            None => Vec::new(),
            Some(url) if self.kind == ProxyKind::Socks5 => vec![("qbt_socks_proxy", url)],
            Some(url) => vec![("http_proxy", url.clone()), ("https_proxy", url)],
        }
    }
}

static CURRENT: RwLock<Option<ProxySettings>> = RwLock::new(None);

/// 換成新的設定（RSS、一般用途馬上生效）。
pub fn set(settings: ProxySettings) {
    *CURRENT.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(settings);
}

pub fn current() -> ProxySettings {
    CURRENT.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone().unwrap_or_default()
}

/// 下載的用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Rss,
    General,
}

/// 依用途取得 HTTP client（同一個 proxy 網址共用一個）。
pub fn client(purpose: Purpose, timeout: Duration) -> reqwest::Client {
    /// (proxy 網址, 逾時秒數) → client。
    type Clients = HashMap<(Option<String>, u64), reqwest::Client>;
    static CLIENTS: RwLock<Option<Clients>> = RwLock::new(None);
    let settings = current();
    let proxy = match purpose {
        Purpose::Rss => settings.rss_url(),
        Purpose::General => settings.general_url(),
    };
    let key = (proxy.clone(), timeout.as_secs());
    if let Some(client) =
        CLIENTS.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().and_then(|m| m.get(&key))
    {
        return client.clone();
    }
    let mut builder =
        reqwest::Client::builder().user_agent(concat!("qbt-rs/", env!("CARGO_PKG_VERSION"))).timeout(timeout);
    if let Some(url) = &proxy {
        builder = with_proxy(builder, url);
    }
    let client = builder.build().unwrap_or_default();
    CLIENTS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(key, client.clone());
    client
}

fn with_proxy(builder: reqwest::ClientBuilder, url: &str) -> reqwest::ClientBuilder {
    let proxy = reqwest::Proxy::all(url).or_else(|e| {
        // 不能改成直接連線：使用者以為有經過 proxy。連到不存在的主機（RFC 2606），讓請求失敗。
        eprintln!("proxy 設定無法使用：{e}");
        reqwest::Proxy::all("http://proxy.invalid:9")
    });
    match proxy {
        Ok(p) => builder.proxy(p),
        Err(_) => builder,
    }
}

/// 讀回應內容時出的錯。
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError {
    /// 超過上限（不管有沒有 Content-Length）。
    TooLarge,
    /// 下載到一半中斷；內容是原始錯誤。
    Interrupted(String),
}

/// 一塊一塊讀回應內容，超過 `max` bytes 就停。`Response::bytes()` 要整個收完才知道多大：沒有
/// Content-Length 的 chunked 回應可以一直送，記憶體會被吃光。
pub async fn read_limited(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, ReadError> {
    if response.content_length().is_some_and(|len| len > max as u64) {
        return Err(ReadError::TooLarge);
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| ReadError::Interrupted(e.to_string()))? {
        if out.len() + chunk.len() > max {
            return Err(ReadError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本機伺服器用 chunked 一直送、不給 Content-Length：讀到上限就停，不會整個收進記憶體。
    #[tokio::test]
    async fn read_limited_stops_an_endless_chunked_body() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 2048];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).to_string();
                    if request.starts_with("GET /small ") {
                        let _ = socket
                            .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n")
                            .await;
                        return;
                    }
                    if socket.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").await.is_err() {
                        return;
                    }
                    let chunk = format!("{:x}\r\n{}\r\n", 64 * 1024, "x".repeat(64 * 1024));
                    while socket.write_all(chunk.as_bytes()).await.is_ok() {}
                });
            }
        });
        let client = reqwest::Client::new();
        let small = client.get(format!("http://{addr}/small")).send().await.unwrap();
        assert_eq!(read_limited(small, 1024).await.unwrap(), b"hello");
        let endless = client.get(format!("http://{addr}/endless")).send().await.unwrap();
        let result = tokio::time::timeout(Duration::from_secs(10), read_limited(endless, 1024 * 1024)).await;
        assert_eq!(result.expect("要在讀到上限時停下來"), Err(ReadError::TooLarge));
    }

    /// proxy 設定無法使用時請求要失敗，不能偷偷改成直接連線。
    #[tokio::test]
    async fn unusable_proxy_is_not_bypassed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let connected = tokio::spawn(async move { listener.accept().await.is_ok() });
        let builder = with_proxy(reqwest::Client::builder().timeout(Duration::from_secs(5)), "不是網址 ::");
        assert!(builder.build().unwrap().get(url).send().await.is_err());
        assert!(!connected.is_finished(), "沒有直接連線");
        connected.abort();
    }

    #[test]
    fn urls_and_purposes() {
        let mut s =
            ProxySettings { kind: ProxyKind::Socks5, host: "127.0.0.1".into(), port: 1080, ..Default::default() };
        assert_eq!(s.url().as_deref(), Some("socks5h://127.0.0.1:1080"), "預設透過 proxy 查詢主機名稱");
        s.hostname_lookup = false;
        assert_eq!(s.url().as_deref(), Some("socks5://127.0.0.1:1080"));
        assert_eq!(s.rss_url(), None, "預設每個用途都不用 proxy（同 qBittorrent）");
        s.rss = true;
        assert_eq!(s.rss_url().as_deref(), Some("socks5://127.0.0.1:1080"));

        let http = ProxySettings {
            kind: ProxyKind::Http,
            host: "::1".into(),
            port: 8080,
            auth: true,
            username: "使用者".into(),
            password: "p@ss word".into(),
            general: true,
            ..Default::default()
        };
        assert_eq!(http.url().as_deref(), Some("http://%E4%BD%BF%E7%94%A8%E8%80%85:p%40ss%20word@[::1]:8080"));
        assert_eq!(http.search_env().len(), 2);
        assert_eq!(ProxySettings::default().url(), None);
        assert_eq!(ProxySettings { kind: ProxyKind::Http, ..Default::default() }.url(), None, "沒有主機");
        for k in ProxyKind::ALL {
            assert_eq!(ProxyKind::from_key(k.key()), Some(k));
        }
    }
}
