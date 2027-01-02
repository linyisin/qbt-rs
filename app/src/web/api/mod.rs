// qbt-rs — WebUI API（qBittorrent WebUI API v2）：參數、錯誤與所有的功能
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 路徑、參數與狀態碼對照 qBittorrent（commit d9aae7f）src/webui/。做了什麼、沒做什麼見 docs/web-api.md。

mod app;
pub mod creator;
mod log;
mod rss;
mod search;
mod torrents;
mod transfer;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http_body_util::Full;
use hyper::header::{self, HeaderValue};
use hyper::{Response, StatusCode};
use serde_json::Value;

use super::{sync, Context};
use crate::backend::BackendError;

/// 對應哪一版的 WebUI API。照 2.17.0 的格式（狀態名稱、欄位）；沒做的功能回 404。
pub const API_VERSION: &str = "2.17.0";
/// 工具用這個判斷支援什麼，所以是有這一版 API 的 qBittorrent，不是 qbt-rs 的版本（在 `app/buildInfo`）。
pub const QBITTORRENT_VERSION: &str = "v5.3.2";

pub const SMALL_BODY: usize = 64 * 1024;
/// 一般的操作：好幾千個 torrent 的編號、封鎖的 IP 清單。
const BODY: usize = 8 * 1024 * 1024;
/// 上傳 .torrent 檔。
const UPLOAD: usize = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        ApiError { status, message: message.into() }
    }
    pub fn bad_params(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }
    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }
    pub fn method_not_allowed() -> Self {
        Self::new(StatusCode::METHOD_NOT_ALLOWED, "")
    }
    pub fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "")
    }

    pub fn into_response(self) -> Response<Full<Bytes>> {
        let text = match self.message.as_str() {
            "" => self.status.canonical_reason().unwrap_or_default().to_string(),
            message => message.to_string(),
        };
        answer(self.status, "text/plain; charset=utf-8", text.into())
    }
}

impl From<BackendError> for ApiError {
    fn from(error: BackendError) -> Self {
        ApiError::conflict(error.message())
    }
}

pub enum Reply {
    Text(String),
    Json(Value),
    /// 已經接受，還在處理。
    Accepted(Value),
    File {
        name: String,
        kind: &'static str,
        data: Vec<u8>,
    },
    /// 網頁的檔案。
    Page(Response<Full<Bytes>>),
}

fn answer(status: StatusCode, kind: &'static str, body: Bytes) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(body));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

impl Reply {
    pub fn into_response(self) -> Response<Full<Bytes>> {
        match self {
            Reply::Page(page) => page,
            Reply::Text(text) => answer(StatusCode::OK, "text/plain; charset=utf-8", text.into()),
            Reply::Json(value) => answer(StatusCode::OK, "application/json", value.to_string().into()),
            Reply::Accepted(value) => answer(StatusCode::ACCEPTED, "application/json", value.to_string().into()),
            Reply::File { name, kind, data } => {
                let mut response = answer(StatusCode::OK, kind, data.into());
                // 檔名可以是任何文字：照 RFC 5987 編碼，不會跑出標頭。
                let value = format!("attachment; filename*=UTF-8''{}", super::serialize::url_encode(&name));
                if let Ok(value) = HeaderValue::from_str(&value) {
                    response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
                }
                response
            }
        }
    }
}

/// 要求的參數：網址的 `?a=b`、表單或 multipart。
#[derive(Debug, Default)]
pub struct Params {
    values: HashMap<String, String>,
    /// 上傳的檔案（檔名、內容）。
    pub files: Vec<(String, Bytes)>,
}

impl Params {
    pub fn from_query(text: &str) -> Params {
        // 同一個名稱出現好幾次時用最後一個。
        let values = form_urlencoded::parse(text.trim().as_bytes()).into_owned().collect();
        Params { values, files: Vec::new() }
    }

    pub async fn from_multipart(body: Bytes, boundary: String) -> Result<Params, ApiError> {
        let bad = |_| ApiError::bad_params("看不懂送來的資料");
        let stream = iced::futures::stream::once(async move { Ok::<_, std::io::Error>(body) });
        let mut form = multer::Multipart::new(stream, boundary);
        let mut params = Params::default();
        while let Some(field) = form.next_field().await.map_err(bad)? {
            let (name, file) = (field.name().unwrap_or_default().to_string(), field.file_name().map(str::to_string));
            let data = field.bytes().await.map_err(bad)?;
            match file {
                Some(file) => params.files.push((file, data)),
                None => {
                    params.values.insert(name, String::from_utf8_lossy(&data).into_owned());
                }
            }
        }
        Ok(params)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// 沒有就是空的。
    pub fn text(&self, name: &str) -> &str {
        self.get(name).unwrap_or_default()
    }

    /// 一定要有的參數。
    pub fn need(&self, name: &str) -> Result<&str, ApiError> {
        self.get(name).ok_or_else(|| ApiError::bad_params(format!("缺少參數 {name}")))
    }

    /// 看不懂的當作沒有（qBittorrent `parseBool`）。
    pub fn bool(&self, name: &str) -> Option<bool> {
        match self.get(name)?.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        }
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.get(name)?.trim().parse().ok()
    }

    /// 用 `|` 分開的清單。
    pub fn list(&self, name: &str) -> Vec<&str> {
        split(self.text(name), '|')
    }
}

pub fn split(text: &str, separator: char) -> Vec<&str> {
    text.split(separator).map(str::trim).filter(|s| !s.is_empty()).collect()
}

/// 一次呼叫。
pub struct Call<'a> {
    pub context: &'a Context,
    pub params: &'a Params,
    pub sync: &'a Arc<Mutex<sync::State>>,
}

pub type Answer = Result<Reply, ApiError>;

pub struct Action {
    name: &'static str,
    /// 會改變東西的只接受 POST。
    pub changes: bool,
    pub body_limit: usize,
    pub run: fn(&Call) -> Answer,
}

impl Action {
    #[cfg(test)]
    pub fn name(&self) -> &'static str {
        self.name
    }
}

const fn read(name: &'static str, run: fn(&Call) -> Answer) -> Action {
    Action { name, changes: false, body_limit: BODY, run }
}

const fn write(name: &'static str, run: fn(&Call) -> Answer) -> Action {
    Action { name, changes: true, body_limit: BODY, run }
}

pub fn find(path: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.name == path)
}

pub static ACTIONS: &[Action] = &[
    read("app/version", app::version),
    read("app/webapiVersion", app::api_version),
    read("app/buildInfo", app::build_info),
    read("app/defaultSavePath", app::default_save_path),
    read("app/getFreeSpaceAtPath", app::free_space),
    read("app/preferences", app::preferences),
    write("app/setPreferences", app::set_preferences),
    write("app/shutdown", app::shutdown),
    read("app/getDirectoryContent", app::directory_content),
    read("log/main", log::main),
    read("log/peers", log::peers),
    read("sync/maindata", torrents::maindata),
    read("sync/torrentPeers", torrents::peers),
    read("torrents/count", torrents::count),
    read("torrents/info", torrents::info),
    read("torrents/properties", torrents::properties),
    read("torrents/trackers", torrents::trackers),
    read("torrents/webseeds", torrents::web_seeds),
    read("torrents/files", torrents::files),
    read("torrents/pieceStates", torrents::piece_states),
    read("torrents/export", torrents::export),
    read("torrents/categories", torrents::categories),
    read("torrents/tags", torrents::tags),
    read("torrents/downloadLimit", torrents::download_limit),
    read("torrents/uploadLimit", torrents::upload_limit),
    Action { name: "torrents/add", changes: true, body_limit: UPLOAD, run: torrents::add },
    write("torrents/start", torrents::start),
    write("torrents/stop", torrents::stop),
    write("torrents/setForceStart", torrents::set_force_start),
    write("torrents/delete", torrents::delete),
    write("torrents/recheck", torrents::recheck),
    write("torrents/reannounce", torrents::reannounce),
    write("torrents/rename", torrents::rename),
    write("torrents/setLocation", torrents::set_location),
    write("torrents/setSavePath", torrents::set_save_path),
    write("torrents/setDownloadPath", torrents::set_download_path),
    write("torrents/setAutoManagement", torrents::set_auto_management),
    write("torrents/setCategory", torrents::set_category),
    write("torrents/createCategory", torrents::create_category),
    write("torrents/editCategory", torrents::edit_category),
    write("torrents/removeCategories", torrents::remove_categories),
    write("torrents/addTags", torrents::add_tags),
    write("torrents/setTags", torrents::set_tags),
    write("torrents/removeTags", torrents::remove_tags),
    write("torrents/createTags", torrents::create_tags),
    write("torrents/deleteTags", torrents::delete_tags),
    write("torrents/addTrackers", torrents::add_trackers),
    write("torrents/editTracker", torrents::edit_tracker),
    write("torrents/removeTrackers", torrents::remove_trackers),
    write("torrents/addPeers", torrents::add_peers),
    write("torrents/addWebSeeds", torrents::add_web_seeds),
    write("torrents/editWebSeed", torrents::edit_web_seed),
    write("torrents/removeWebSeeds", torrents::remove_web_seeds),
    write("torrents/filePrio", torrents::file_priority),
    write("torrents/setDownloadLimit", torrents::set_download_limit),
    write("torrents/setUploadLimit", torrents::set_upload_limit),
    write("torrents/setShareLimits", torrents::set_share_limits),
    write("torrents/toggleSequentialDownload", torrents::toggle_sequential),
    write("torrents/toggleFirstLastPiecePrio", torrents::toggle_first_last),
    write("torrents/setSuperSeeding", torrents::set_super_seeding),
    // qbt-rs 才有的。
    write("torrents/setPeerDiscovery", torrents::set_peer_discovery),
    write("torrents/topPrio", torrents::queue_top),
    write("torrents/increasePrio", torrents::queue_up),
    write("torrents/decreasePrio", torrents::queue_down),
    write("torrents/bottomPrio", torrents::queue_bottom),
    read("transfer/info", transfer::info),
    read("transfer/downloadLimit", transfer::download_limit),
    read("transfer/uploadLimit", transfer::upload_limit),
    write("transfer/setDownloadLimit", transfer::set_download_limit),
    write("transfer/setUploadLimit", transfer::set_upload_limit),
    read("transfer/getSpeedLimits", transfer::speed_limits),
    write("transfer/setSpeedLimits", transfer::set_speed_limits),
    read("transfer/speedLimitsMode", transfer::mode),
    write("transfer/setSpeedLimitsMode", transfer::set_mode),
    write("transfer/toggleSpeedLimitsMode", transfer::toggle_mode),
    write("transfer/banPeers", transfer::ban_peers),
    read("rss/items", rss::items),
    write("rss/addFolder", rss::add_folder),
    write("rss/addFeed", rss::add_feed),
    write("rss/setFeedURL", rss::set_feed_url),
    write("rss/setFeedRefreshInterval", rss::set_feed_interval),
    write("rss/removeItem", rss::remove_item),
    write("rss/moveItem", rss::move_item),
    write("rss/markAsRead", rss::mark_read),
    write("rss/refreshItem", rss::refresh),
    read("rss/rules", rss::rules),
    write("rss/setRule", rss::set_rule),
    write("rss/renameRule", rss::rename_rule),
    write("rss/cloneRule", rss::clone_rule),
    write("rss/removeRule", rss::remove_rule),
    read("rss/exportRules", rss::export),
    write("rss/importRules", rss::import),
    read("rss/matchingArticles", rss::matching_articles),
    write("search/start", search::start),
    write("search/stop", search::stop),
    read("search/status", search::status),
    read("search/results", search::results),
    write("search/delete", search::delete),
    write("search/downloadTorrent", search::download),
    read("search/plugins", search::plugins),
    write("search/enablePlugin", search::enable),
    write("search/installPlugin", search::install),
    write("search/uninstallPlugin", search::uninstall),
    // qbt-rs 才有的。
    write("search/addTorznab", search::add_torznab),
    write("search/testPlugin", search::test),
    write("torrentcreator/addTask", creator::add),
    read("torrentcreator/status", creator::status),
    read("torrentcreator/torrentFile", creator::file),
    write("torrentcreator/deleteTask", creator::delete),
];

/// 沒有內容的成功。
fn done() -> Answer {
    Ok(Reply::Text(String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameters() {
        let p = Params::from_query("a=1%7C2&b=%E4%B8%AD+x&c&d=TRUE&a=3%7C%7C4");
        assert_eq!(p.list("a"), ["3", "4"]);
        assert_eq!((p.text("b"), p.get("c"), p.bool("d"), p.bool("b")), ("中 x", Some(""), Some(true), None));
        assert!(p.need("z").is_err());
        assert_eq!(p.number::<i64>("a"), None);
        assert_eq!(Params::from_query("a=x#y&b=1").bool("b"), Some(true));
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in ACTIONS.iter().enumerate() {
            assert!(ACTIONS[i + 1..].iter().all(|b| a.name != b.name), "{}", a.name);
        }
    }

    #[test]
    fn a_file_name_cannot_add_headers() {
        let file = Reply::File { name: "a\"\r\nX: 中.torrent".into(), kind: "application/x-bittorrent", data: vec![] };
        let response = file.into_response();
        let value = response.headers()[header::CONTENT_DISPOSITION].to_str().unwrap();
        assert_eq!(value, "attachment; filename*=UTF-8''a%22%0D%0AX%3A%20%E4%B8%AD.torrent");
    }
}
