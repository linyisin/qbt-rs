// qbt-rs — 網頁介面：誰可以進來
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 規則對照 qBittorrent（commit d9aae7f）src/webui/webapplication.cpp、websession.cpp：
//   Copyright (C) 2014, 2022-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2024  Radu Carpa <radu.carpa@cern.ch>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 三關：
//   1. 主機名稱：惡意網頁可以讓自己的網域指到 127.0.0.1（DNS rebinding），瀏覽器就會以為是同一個網站。
//      這種攻擊一定要用網域名稱，所以 IP 位址和 localhost 直接放行，其他的要先列在設定裡。
//      （qBittorrent 預設接受所有的名稱。）
//   2. 跨站：別的網頁送來的要求不理會。瀏覽器以外的工具不會帶這些標頭，照常使用。
//   3. 登入：密碼是 PBKDF2，比對時間固定；同一個位址連續錯太多次就暫時封鎖。一次只驗證一個，
//      不能用大量登入佔住處理器。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hyper::header::{self, HeaderMap, HeaderValue};

use super::api::ApiError;
use super::{sync, Settings};
use crate::log::{log_msg, MsgType};

/// 同 qBittorrent 的預設值。
const MAX_FAILURES: u32 = 5;
const BAN: Duration = Duration::from_secs(3600);
const SESSION_TIMEOUT: Duration = Duration::from_secs(3600);
/// 最多幾個工作階段；滿了丟掉最久沒用的。
const MAX_SESSIONS: usize = 50;
/// 最多記住幾個登入失敗的位址。
const MAX_FAILURE_RECORDS: usize = 10_000;

pub struct Session {
    id: String,
    /// `sync/maindata` 上次給了什麼。
    pub sync: Arc<Mutex<sync::State>>,
}

pub enum Caller {
    Nobody,
    Session(Arc<Session>),
    Key,
}

struct Live {
    session: Arc<Session>,
    used: Instant,
    /// cookie 什麼時候給的：過了一半的期限就換新的。
    cookie_sent: Instant,
}

struct Failures {
    count: u32,
    last: Instant,
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Live>,
    failures: HashMap<IpAddr, Failures>,
}

pub struct Guard {
    settings: Settings,
    cookie_name: String,
    state: Mutex<State>,
    one_login: tokio::sync::Mutex<()>,
}

fn text(headers: &HeaderMap, name: impl header::AsHeaderName) -> &str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

fn key(headers: &HeaderMap) -> Option<&str> {
    if let Some(key) = headers.get("x-api-key") {
        return Some(key.to_str().unwrap_or_default());
    }
    let (scheme, value) = text(headers, header::AUTHORIZATION).split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| value.trim())
}

/// 用金鑰（不是登入）的要求。
pub fn has_key(headers: &HeaderMap) -> bool {
    key(headers).is_some()
}

/// 主機與連接埠：`example.org:8080`、`[::1]:8080`，沒有連接埠是 `None`。
fn split_host(host: &str) -> (&str, Option<u16>) {
    if let Some(rest) = host.strip_prefix('[') {
        let Some((ip, port)) = rest.split_once(']') else { return (host, None) };
        return (ip, port.strip_prefix(':').and_then(|p| p.parse().ok()));
    }
    match host.rsplit_once(':') {
        Some((name, port)) => (name, port.parse().ok()),
        None => (host, None),
    }
}

/// `http://host:port/路徑` 的主機部分，和 Host 標頭比對（同 qBittorrent，不看 http 或 https）。
fn same_site(url: &str, host: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let default = if scheme.eq_ignore_ascii_case("https") { 443 } else { 80 };
    let (a, a_port) = split_host(authority);
    let (b, b_port) = split_host(host);
    a.eq_ignore_ascii_case(b) && a_port.unwrap_or(default) == b_port.unwrap_or(default)
}

/// 記錄失敗用的位址：IPv6 同一個 /64 通常是同一個人，逐一換位址不能重新計算。
fn group(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let mut parts = v6.segments();
            parts[4..].fill(0);
            IpAddr::V6(Ipv6Addr::from(parts))
        }
        v4 => v4,
    }
}

impl Guard {
    pub fn new(settings: Settings, address: SocketAddr) -> Self {
        Guard {
            settings,
            // 同一台電腦上的每個執行個體用不同的 cookie（cookie 不分連接埠）。
            cookie_name: format!("QBT_SID_{}", address.port()),
            state: Mutex::default(),
            one_login: tokio::sync::Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 第 1、2 關。
    pub fn check_origin(&self, headers: &HeaderMap, path: &str, uses_key: bool, from: IpAddr) -> Result<(), ApiError> {
        let host = text(headers, header::HOST);
        if !self.known_host(host) {
            log_msg(format!("網頁介面：{from} 用不認得的主機名稱「{}」連線，已拒絕", short(host)), MsgType::Warning);
            return Err(ApiError::unauthorized("不認得這個主機名稱。請改用 IP 位址，或在設定裡加入這個名稱"));
        }
        // 從別的網頁點連結過來可以打開首頁：那只是靜態的檔案。
        if uses_key || matches!(path, "/" | "/index.html") || !cross_site(headers, host) {
            return Ok(());
        }
        log_msg(format!("網頁介面：已拒絕別的網站從 {from} 送來的要求"), MsgType::Warning);
        Err(ApiError::unauthorized(""))
    }

    fn known_host(&self, host: &str) -> bool {
        let (name, _) = split_host(host);
        let name = name.trim_end_matches('.');
        !name.is_empty()
            && (name.parse::<IpAddr>().is_ok()
                || name.eq_ignore_ascii_case("localhost")
                || self.settings.domains.iter().any(|d| d.trim().eq_ignore_ascii_case(name)))
    }

    pub fn key_matches(&self, headers: &HeaderMap) -> bool {
        match (&self.settings.api_key, key(headers)) {
            (Some(ours), Some(theirs)) if !ours.is_empty() => equal(ours, &super::settings::hash_key(theirs)),
            _ => false,
        }
    }

    /// cookie 對應的工作階段；第二個是要換給瀏覽器的新 cookie。
    pub fn session(&self, headers: &HeaderMap) -> Option<(Arc<Session>, Option<HeaderValue>)> {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok());
        let id = cookies
            .flat_map(|line| line.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(name, _)| *name == self.cookie_name)
            .map(|(_, value)| value.trim_matches('"'))?;
        let now = Instant::now();
        let mut state = self.lock();
        let live = state.sessions.get_mut(id)?;
        if now - live.used > SESSION_TIMEOUT {
            state.sessions.remove(id);
            return None;
        }
        live.used = now;
        let refresh = now - live.cookie_sent > SESSION_TIMEOUT / 2;
        if refresh {
            live.cookie_sent = now;
        }
        let session = Arc::clone(&live.session);
        Some((Arc::clone(&session), refresh.then(|| self.cookie(&session.id, SESSION_TIMEOUT))))
    }

    /// `HttpOnly`：網頁裡的程式讀不到；`SameSite=Lax`：別的網站送出的要求不帶；HTTPS 時只用加密的連線送。
    fn cookie(&self, id: &str, age: Duration) -> HeaderValue {
        let secure = if self.settings.tls.is_some() { "; Secure" } else { "" };
        let text =
            format!("{}={id}; Path=/; Max-Age={}; HttpOnly; SameSite=Lax{secure}", self.cookie_name, age.as_secs());
        HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(""))
    }

    /// 驗證帳號密碼，成功就開始新的工作階段，回傳 cookie。
    pub async fn login(&self, from: IpAddr, username: &str, password: &str) -> Result<HeaderValue, ApiError> {
        let _one = self.one_login.lock().await;
        let address = group(from);
        if self.is_banned(address) {
            log_msg(format!("網頁介面：{from} 登入失敗太多次，還在封鎖中"), MsgType::Warning);
            return Err(ApiError::forbidden("登入失敗太多次，這個位址已經暫時封鎖"));
        }
        let (secret, tried) = (self.settings.password.clone(), password.to_owned());
        let right =
            tokio::task::spawn_blocking(move || crate::password::verify(&secret, &tried)).await.unwrap_or(false);
        // 帳號不對也一樣要算密碼，花的時間才看不出差別。
        if !(equal(&self.settings.username, username) & right) {
            let count = self.failed(address);
            let text = format!("網頁介面：{from} 登入失敗（第 {count} 次），帳號「{}」", short(username));
            log_msg(text, MsgType::Warning);
            return Err(ApiError::unauthorized("帳號或密碼不正確"));
        }
        let Some(id) = super::random_text(32) else { return Err(ApiError::internal()) };
        log_msg(format!("網頁介面：{from} 已登入"), MsgType::Normal);
        let cookie = self.cookie(&id, SESSION_TIMEOUT);
        let now = Instant::now();
        let mut state = self.lock();
        state.failures.remove(&address);
        state.sessions.retain(|_, s| now - s.used <= SESSION_TIMEOUT);
        while state.sessions.len() >= MAX_SESSIONS {
            let Some(oldest) = state.sessions.iter().min_by_key(|(_, s)| s.used).map(|(id, _)| id.clone()) else {
                break;
            };
            state.sessions.remove(&oldest);
        }
        let session = Arc::new(Session { id: id.clone(), sync: Arc::default() });
        state.sessions.insert(id, Live { session, used: now, cookie_sent: now });
        Ok(cookie)
    }

    /// 結束工作階段，回傳讓瀏覽器刪掉 cookie 的標頭。
    pub fn logout(&self, session: &Session) -> HeaderValue {
        self.lock().sessions.remove(&session.id);
        self.cookie("", Duration::ZERO)
    }

    fn is_banned(&self, address: IpAddr) -> bool {
        let mut state = self.lock();
        // 一段時間沒有再錯，就重新計算。
        state.failures.retain(|_, f| f.last.elapsed() < BAN);
        state.failures.get(&address).is_some_and(|f| f.count >= MAX_FAILURES)
    }

    fn failed(&self, address: IpAddr) -> u32 {
        let now = Instant::now();
        let mut state = self.lock();
        if state.failures.len() >= MAX_FAILURE_RECORDS && !state.failures.contains_key(&address) {
            if let Some(oldest) = state.failures.iter().min_by_key(|(_, f)| f.last).map(|(ip, _)| *ip) {
                state.failures.remove(&oldest);
            }
        }
        let failures = state.failures.entry(address).or_insert(Failures { count: 0, last: now });
        failures.count += 1;
        failures.last = now;
        failures.count
    }
}

/// 別的網站送來的要求（qBittorrent `isCrossSiteRequest`）。
fn cross_site(headers: &HeaderMap, host: &str) -> bool {
    // 瀏覽器自己加的，網頁改不了；none 是使用者自己打的網址或書籤。
    match text(headers, "sec-fetch-site") {
        "" => {}
        site => return !(site.eq_ignore_ascii_case("same-origin") || site.eq_ignore_ascii_case("none")),
    }
    for name in [header::ORIGIN, header::REFERER] {
        if let Some(value) = headers.get(name) {
            return !value.to_str().is_ok_and(|url| same_site(url, host));
        }
    }
    // 都沒有：不是瀏覽器。
    false
}

/// 比對花的時間和內容無關。
fn equal(a: &str, b: &str) -> bool {
    aws_lc_rs::constant_time::verify_slices_are_equal(a.as_bytes(), b.as_bytes()).is_ok()
}

/// 對方給的文字放進執行紀錄前截短、去掉控制字元。
fn short(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(60).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guard() -> Guard {
        let address = "127.0.0.1:8080".parse().unwrap();
        let settings = Settings {
            address,
            username: "admin".into(),
            password: crate::password::generate("對的").unwrap(),
            api_key: Some(super::super::settings::hash_key("金鑰")),
            domains: vec!["nas.local".into()],
            tls: None,
        };
        Guard::new(settings, address)
    }

    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        list.iter()
            .map(|(n, v)| (header::HeaderName::from_static(n), HeaderValue::from_bytes(v.as_bytes()).unwrap()))
            .collect()
    }

    #[test]
    fn unknown_host_names_are_refused() {
        let guard = guard();
        for host in ["127.0.0.1:8080", "192.168.1.5:8080", "[::1]:8080", "localhost:8080", "LOCALHOST", "NAS.local:1"] {
            assert!(guard.known_host(host), "{host}");
        }
        for host in ["", "evil.example:8080", "nas.local.evil.example", "localhost.evil.example", "127.0.0.1.nip.io"] {
            assert!(!guard.known_host(host), "{host}");
        }
    }

    #[test]
    fn requests_from_other_sites_are_refused() {
        let host = "localhost:8080";
        let cross = |list: &[(&'static str, &str)]| cross_site(&headers(list), host);
        assert!(!cross(&[]), "工具不帶這些標頭");
        assert!(!cross(&[("sec-fetch-site", "same-origin"), ("origin", "https://evil.example")]), "以瀏覽器的為準");
        assert!(!cross(&[("sec-fetch-site", "none")]));
        for site in ["cross-site", "same-site", "?"] {
            assert!(cross(&[("sec-fetch-site", site)]), "{site}");
        }
        assert!(!cross(&[("origin", "http://localhost:8080")]));
        assert!(!cross(&[("referer", "http://localhost:8080/index.html")]));
        for other in
            ["http://localhost:81", "http://evil.example:8080", "null", "http://localhost:8080.evil.example", ""]
        {
            assert!(cross(&[("origin", other)]), "{other}");
        }
        assert!(cross(&[("referer", "http://evil.example/?http://localhost:8080")]));
        assert!(same_site("http://[::1]/", "[::1]:80") && same_site("https://a", "a:443"));
    }

    #[test]
    fn the_start_page_can_be_opened_from_a_link() {
        let guard = guard();
        let from = "127.0.0.1".parse().unwrap();
        let link = headers(&[("host", "localhost:8080"), ("sec-fetch-site", "cross-site")]);
        assert!(guard.check_origin(&link, "/", false, from).is_ok());
        assert!(guard.check_origin(&link, "/api/v2/app/version", false, from).is_err());
        // 金鑰不會由瀏覽器自動帶上，不怕跨站；主機名稱照樣檢查。
        assert!(guard.check_origin(&link, "/api/v2/app/version", true, from).is_ok());
        let evil = headers(&[("host", "evil.example")]);
        assert!(guard.check_origin(&evil, "/", true, from).is_err());
    }

    #[test]
    fn keys() {
        let guard = guard();
        assert!(!guard.key_matches(&headers(&[("x-api-key", "x")])));
        let mut plain = guard;
        plain.settings.api_key = Some(super::super::settings::hash_key("abc"));
        assert!(plain.key_matches(&headers(&[("x-api-key", "abc")])));
        assert!(plain.key_matches(&headers(&[("authorization", "bearer abc")])));
        assert!(!plain.key_matches(&headers(&[("authorization", "Bearer ab")])));
        plain.settings.api_key = None;
        assert!(!plain.key_matches(&headers(&[("x-api-key", "")])), "沒有設定金鑰時，空的也不行");
    }

    fn with_cookie(cookie: &HeaderValue) -> HeaderMap {
        let pair = cookie.to_str().unwrap().split(';').next().unwrap().to_string();
        headers(&[("cookie", &format!("other=1; {pair}"))])
    }

    #[tokio::test]
    async fn sessions_start_and_end() {
        let guard = guard();
        let from = "192.0.2.1".parse().unwrap();
        assert!(guard.login(from, "root", "對的").await.is_err());
        let cookie = guard.login(from, "admin", "對的").await.unwrap();
        let text = cookie.to_str().unwrap();
        assert!(text.contains("HttpOnly") && text.contains("SameSite=Lax"), "{text}");
        let (session, fresh) = guard.session(&with_cookie(&cookie)).unwrap();
        assert!(fresh.is_none(), "剛給的不用換");
        assert!(guard.session(&headers(&[("cookie", "QBT_SID_8080=x")])).is_none());
        assert!(guard.session(&headers(&[("cookie", "QBT_SID_8080=")])).is_none());
        guard.logout(&session);
        assert!(guard.session(&with_cookie(&cookie)).is_none());

        let cookie = guard.login(from, "admin", "對的").await.unwrap();
        guard.lock().sessions.values_mut().for_each(|s| s.used -= SESSION_TIMEOUT * 2);
        assert!(guard.session(&with_cookie(&cookie)).is_none(), "太久沒用");
    }

    #[tokio::test]
    async fn too_many_failures_ban_the_address() {
        let guard = guard();
        let from: IpAddr = "2001:db8::1".parse().unwrap();
        for _ in 0..MAX_FAILURES {
            assert!(guard.login(from, "admin", "錯").await.is_err());
        }
        let neighbour = "2001:db8::2".parse().unwrap();
        assert!(guard.login(neighbour, "admin", "對的").await.is_err(), "密碼對也不行；同一個 /64 算同一個");
        assert!(guard.login("192.0.2.1".parse().unwrap(), "admin", "對的").await.is_ok(), "別的位址不受影響");
        guard.lock().failures.values_mut().for_each(|f| f.last -= BAN);
        assert!(guard.login(from, "admin", "對的").await.is_ok(), "時間到了");
    }

    #[tokio::test]
    async fn old_sessions_make_room_for_new_ones() {
        let guard = guard();
        let from = "192.0.2.1".parse().unwrap();
        let first = guard.login(from, "admin", "對的").await.unwrap();
        let session = Arc::clone(&guard.lock().sessions.values().next().unwrap().session);
        for i in 0..MAX_SESSIONS {
            let now = Instant::now();
            let live = Live { session: Arc::clone(&session), used: now, cookie_sent: now };
            guard.lock().sessions.insert(format!("s{i}"), live);
        }
        guard.login(from, "admin", "對的").await.unwrap();
        assert_eq!(guard.lock().sessions.len(), MAX_SESSIONS);
        assert!(guard.session(&with_cookie(&first)).is_none());
    }
}
