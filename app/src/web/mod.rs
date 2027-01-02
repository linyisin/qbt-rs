// qbt-rs — 網頁介面與 WebUI API（qBittorrent WebUI API v2）的伺服器
// SPDX-License-Identifier: GPL-3.0-or-later
//
//   瀏覽器、Sonarr 等工具 ── HTTP ──► mod.rs（連線、回應）─► guard.rs（誰可以進來）─► api/（做什麼）
//                                                                                        │
//                                                            view.rs（唯讀的副本）◄──────┴──► TorrentBackend
//
// 和桌面介面共用同一個後端。預設不啟動；這一層做完的事：
//   - 沒有另外設定時只聽 127.0.0.1（settings.rs），一定要登入。
//   - 一個要求先過 guard.rs 的三關（主機名稱、跨站、登入）才讀內容，沒登入的人不能讓程式收很大的資料。
//   - 連線數、標頭與整個要求都有時間或數量的上限。

pub mod api;
pub mod desktop;
pub mod guard;
mod pages;
pub mod serialize;
pub mod settings;
pub mod sync;
pub mod view;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::Semaphore;

use crate::backend::TorrentBackend;
use api::{ApiError, Params, Reply};
use guard::{Caller, Guard};

/// 同時最多幾條連線。
const MAX_CONNECTIONS: usize = 200;
const HEADER_TIMEOUT: Duration = Duration::from_secs(10);
/// 收完一個要求的內容最多花多久（上傳 .torrent 檔）。
const BODY_TIMEOUT: Duration = Duration::from_secs(120);

/// 伺服器的設定。
#[derive(Clone, Debug)]
pub struct Settings {
    pub address: SocketAddr,
    pub username: String,
    /// `password::generate` 的格式。
    pub password: String,
    /// 給工具用的金鑰的雜湊（`settings::hash_key`）；`None` 是不能用金鑰。
    pub api_key: Option<String>,
    /// 除了 IP 位址與 localhost，還接受哪些主機名稱（例如「nas.local」）。
    pub domains: Vec<String>,
    /// HTTPS；`None` 是一般的 HTTP。
    pub tls: Option<Arc<tokio_rustls::rustls::ServerConfig>>,
}

/// 要桌面程式做的事。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// 結束程式（`app/shutdown`）。
    Shutdown,
    /// 伺服器的狀態變了。
    Status(Status),
    /// 網頁要桌面程式做的事（RSS、搜尋）。
    Job(desktop::Job),
}

type Channel = (UnboundedSender<Event>, Mutex<Option<UnboundedReceiver<Event>>>);

fn channel() -> &'static Channel {
    static CHANNEL: OnceLock<Channel> = OnceLock::new();
    CHANNEL.get_or_init(|| {
        let (sender, receiver) = unbounded_channel();
        (sender, Mutex::new(Some(receiver)))
    })
}

pub fn subscription() -> iced::Subscription<Event> {
    iced::Subscription::run(|| {
        use iced::futures::SinkExt;
        iced::stream::channel(4, async |mut output| {
            let receiver = channel().1.lock().ok().and_then(|mut r| r.take());
            let Some(mut events) = receiver else { return };
            while let Some(event) = events.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        })
    })
}

/// API 需要的東西。
pub struct Context {
    pub backend: Arc<dyn TorrentBackend>,
    pub view: view::Mirror,
    pub events: UnboundedSender<Event>,
    pub creator: api::creator::Creator,
}

/// 伺服器現在怎麼樣（設定頁顯示）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Off,
    /// 可以開啟的網址。
    Running(String),
    Failed(String),
}

/// 管理唯一的伺服器：換設定時先等舊的停好，才能用同一個連接埠。
#[derive(Default)]
pub struct Manager {
    /// 上一次的工作，完成時交出執行中的伺服器。每次都接在上一次後面，所以最後的設定一定生效。
    last: Option<tokio::task::JoinHandle<Option<Server>>>,
}

impl Manager {
    /// 換成這個設定；`Ok(None)` 是停止，`Err` 是設定不能用（也會停止）。結果用 `Event::Status` 通知。
    pub fn apply(&mut self, settings: Result<Option<Settings>, String>, backend: Arc<dyn TorrentBackend>) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let last = self.last.take();
        self.last = Some(runtime.spawn(async move {
            if let Some(last) = last {
                if let Ok(Some(old)) = last.await {
                    old.stop().await;
                }
            }
            let (server, status) = match settings {
                Err(why) => (None, Status::Failed(why)),
                Ok(None) => (None, Status::Off),
                Ok(Some(settings)) => {
                    let scheme = if settings.tls.is_some() { "https" } else { "http" };
                    match start(settings, backend, channel().0.clone()).await {
                        Ok(server) => {
                            let url = format!("{scheme}://127.0.0.1:{}/", server.address.port());
                            (Some(server), Status::Running(url))
                        }
                        Err(why) => (None, Status::Failed(why)),
                    }
                }
            };
            let _ = channel().0.send(Event::Status(status));
            server
        }));
    }
}

/// 執行中的伺服器；丟掉就停止，連線也會中斷。
pub struct Server {
    task: tokio::task::JoinHandle<()>,
    pub address: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Server {
    /// 停止，並等到連接埠放開。
    async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

/// 開始監聽。錯誤是給使用者看的說明。
pub async fn start(
    settings: Settings,
    backend: Arc<dyn TorrentBackend>,
    events: UnboundedSender<Event>,
) -> Result<Server, String> {
    let wanted = settings.address;
    let listener = TcpListener::bind(wanted)
        .await
        .map_err(|e| format!("網頁介面不能使用 {wanted}（{e}），請換一個連接埠，或關閉正在使用它的程式"))?;
    let address = listener.local_addr().unwrap_or(wanted);
    let view = view::Mirror::new(backend.clone());
    let context = Arc::new(Context { view, backend, events, creator: Default::default() });
    let tls = settings.tls.clone().map(tokio_rustls::TlsAcceptor::from);
    let guard = Arc::new(Guard::new(settings, address));
    let task = tokio::spawn(accept(listener, tls, context, guard));
    Ok(Server { task, address })
}

async fn accept(
    listener: TcpListener,
    tls: Option<tokio_rustls::TlsAcceptor>,
    context: Arc<Context>,
    guard: Arc<Guard>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    // 伺服器停止時（這個 future 被丟掉）連線一起結束。
    let mut connections = tokio::task::JoinSet::new();
    loop {
        // 先等到有名額再收，滿了就讓對方在系統的佇列裡等。
        let Ok(slot) = Arc::clone(&slots).acquire_owned().await else { return };
        match listener.accept().await {
            Ok((stream, peer)) => {
                let _ = stream.set_nodelay(true);
                let (context, guard, tls) = (Arc::clone(&context), Arc::clone(&guard), tls.clone());
                connections.spawn(async move {
                    let _slot = slot;
                    match tls {
                        None => serve(stream, peer, context, guard).await,
                        Some(tls) => {
                            let hello = tokio::time::timeout(HEADER_TIMEOUT, tls.accept(stream)).await;
                            if let Ok(Ok(stream)) = hello {
                                serve(stream, peer, context, guard).await;
                            }
                        }
                    }
                });
            }
            // 例如開了太多檔案：等一下再試，不要空轉。
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
        while connections.try_join_next().is_some() {}
    }
}

async fn serve<S>(stream: S, peer: SocketAddr, context: Arc<Context>, guard: Arc<Guard>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn(move |request| {
        let (context, guard) = (Arc::clone(&context), Arc::clone(&guard));
        async move { Ok::<_, Infallible>(respond(request, peer, context, guard).await) }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

type Answer = Response<Full<Bytes>>;

async fn respond(request: Request<Incoming>, peer: SocketAddr, context: Arc<Context>, guard: Arc<Guard>) -> Answer {
    let mut headers = common_headers();
    let gzip = pages::accepts_gzip(request.headers());
    let result = handle(request, peer, context, guard, &mut headers).await;
    let mut response = match result {
        Ok(reply) => reply.into_response(),
        Err(error) => error.into_response(),
    };
    if gzip {
        response = compress(response).await;
    }
    response.headers_mut().extend(headers);
    response
}

/// 壓縮大的文字：5000 個 torrent 時，一次同步可以到 1 MB。
async fn compress(response: Answer) -> Answer {
    use hyper::body::Body;
    let worth = response.body().size_hint().exact().is_some_and(|size| size > 1400);
    let text = response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| {
        [&b"application/json"[..], b"text/plain"].iter().any(|known| kind.as_bytes().starts_with(known))
    });
    if !worth || !text {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let Ok(body) = body.collect().await;
    let body = body.to_bytes();
    let plain = body.clone();
    let packed = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(&plain).and_then(|()| out.finish())
    });
    let body = match packed.await {
        Ok(Ok(packed)) => {
            parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            parts.headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
            packed.into()
        }
        _ => body,
    };
    Response::from_parts(parts, Full::new(body))
}

/// 每個回應都有的標頭（qBittorrent `WebApplication::configure`）。
fn common_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        (header::REFERRER_POLICY, "same-origin"),
        (header::CACHE_CONTROL, "no-store"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'none'; form-action 'self'; \
             frame-ancestors 'self'",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert("cross-origin-opener-policy", HeaderValue::from_static("same-origin"));
    headers
}

async fn handle(
    request: Request<Incoming>,
    peer: SocketAddr,
    context: Arc<Context>,
    guard: Arc<Guard>,
    out: &mut HeaderMap,
) -> Result<Reply, ApiError> {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path().to_string();
    let uses_key = guard::has_key(&parts.headers);
    guard.check_origin(&parts.headers, &path, uses_key, peer.ip())?;

    let caller = if uses_key {
        if !guard.key_matches(&parts.headers) {
            out.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"Web API\""));
            return Err(ApiError::unauthorized(""));
        }
        Caller::Key
    } else {
        match guard.session(&parts.headers) {
            Some((session, cookie)) => {
                if let Some(cookie) = cookie {
                    out.insert(header::SET_COOKIE, cookie);
                }
                Caller::Session(session)
            }
            None => Caller::Nobody,
        }
    };

    let Some(endpoint) = path.strip_prefix("/api/v2/") else {
        if matches!(caller, Caller::Key) {
            return Err(ApiError::not_found(""));
        }
        if !matches!(parts.method, Method::GET | Method::HEAD) {
            return Err(ApiError::method_not_allowed());
        }
        if let Some(page) = pages::find(&path, &parts.headers) {
            // 可以留著，但每次都要問有沒有變：更新程式後不會用到舊的網頁。
            out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            return Ok(Reply::Page(page));
        }
        return match path.as_str() {
            "/" | "/index.html" if !pages::included() => {
                Ok(Reply::Text("這個 qbt-rs 建置時沒有包含網頁，API 在 /api/v2/".into()))
            }
            _ => Err(ApiError::not_found("")),
        };
    };
    let auth = endpoint.strip_prefix("auth/");
    if matches!(caller, Caller::Key) && auth.is_some() {
        return Err(ApiError::forbidden(""));
    }
    if matches!(caller, Caller::Nobody) && auth != Some("login") {
        return Err(ApiError::forbidden(""));
    }
    match auth {
        Some("login") => {
            only_post(&parts.method)?;
            if matches!(caller, Caller::Session(_)) {
                return Ok(Reply::Text("Ok.".into()));
            }
            let params = read(&parts.headers, body, api::SMALL_BODY).await?;
            let cookie = guard.login(peer.ip(), params.text("username"), params.text("password")).await?;
            out.insert(header::SET_COOKIE, cookie);
            return Ok(Reply::Text("Ok.".into()));
        }
        Some("logout") => {
            only_post(&parts.method)?;
            if let Caller::Session(session) = &caller {
                out.insert(header::SET_COOKIE, guard.logout(session));
            }
            return Ok(Reply::Text(String::new()));
        }
        Some(_) => return Err(ApiError::not_found("")),
        None => {}
    }

    let action = api::find(endpoint).ok_or_else(|| ApiError::not_found(""))?;
    let params = match parts.method {
        Method::POST => read(&parts.headers, body, action.body_limit).await?,
        Method::GET | Method::HEAD if !action.changes => Params::from_query(parts.uri.query().unwrap_or_default()),
        _ => return Err(ApiError::method_not_allowed()),
    };
    // 後端的方法都是同步的，有些會碰到磁碟或資料庫：不要佔住負責網路的執行緒。
    let sync = match caller {
        Caller::Session(session) => Arc::clone(&session.sync),
        // 金鑰沒有工作階段：每次都拿完整的資料。
        _ => Arc::default(),
    };
    tokio::task::spawn_blocking(move || (action.run)(&api::Call { context: &context, params: &params, sync: &sync }))
        .await
        .unwrap_or_else(|_| Err(ApiError::internal()))
}

fn only_post(method: &Method) -> Result<(), ApiError> {
    if method == Method::POST {
        Ok(())
    } else {
        Err(ApiError::method_not_allowed())
    }
}

/// 讀進要求的內容：表單或含檔案的 multipart。
async fn read(headers: &HeaderMap, body: Incoming, limit: usize) -> Result<Params, ApiError> {
    let too_large = || ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, "送來的資料太大了");
    let read = tokio::time::timeout(BODY_TIMEOUT, Limited::new(body, limit).collect()).await;
    let bytes = read.map_err(|_| ApiError::new(StatusCode::REQUEST_TIMEOUT, ""))?.map_err(|_| too_large())?.to_bytes();
    let kind = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    match multer::parse_boundary(kind) {
        Ok(boundary) => Params::from_multipart(bytes, boundary).await,
        Err(_) => Ok(Params::from_query(&String::from_utf8_lossy(&bytes))),
    }
}

/// 要使用者貼到別處的隨機文字（臨時密碼、金鑰）。
pub fn random_text(bytes: usize) -> Option<String> {
    use base64::Engine;
    let mut random = vec![0u8; bytes];
    aws_lc_rs::rand::fill(&mut random).ok()?;
    Some(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random))
}

#[cfg(test)]
mod tests;
