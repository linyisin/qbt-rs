// qbt-rs — 網頁介面的測試：真的開連線，像瀏覽器與工具一樣使用
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeSet;
use std::path::PathBuf;

use reqwest::{RequestBuilder, StatusCode as Code};
use serde_json::{json, Value};

use super::*;
use crate::backend::engine::{EngineConfig, LibrqbitBackend};
use crate::backend::mock::MockBackend;
use crate::backend::{Command, PeerProtocol, QueueSettings};

struct Site {
    server: Server,
    http: reqwest::Client,
    cookie: String,
}

impl Site {
    async fn open(backend: Arc<dyn TorrentBackend>) -> Site {
        static SECRET: OnceLock<String> = OnceLock::new();
        let settings = Settings {
            address: "127.0.0.1:0".parse().unwrap(),
            username: "admin".into(),
            password: SECRET.get_or_init(|| crate::password::generate("密碼").unwrap()).clone(),
            api_key: Some(super::settings::hash_key("key")),
            domains: Vec::new(),
            tls: None,
        };
        let server = start(settings, backend).await.unwrap();
        Site { server, http: reqwest::Client::builder().no_proxy().build().unwrap(), cookie: String::new() }
    }

    async fn signed_in(backend: Arc<dyn TorrentBackend>) -> Site {
        let mut site = Site::open(backend).await;
        let answer = site.post("auth/login", &[("username", "admin"), ("password", "密碼")]).send().await.unwrap();
        assert_eq!(answer.status(), 200);
        let cookie = answer.headers()["set-cookie"].to_str().unwrap().to_string();
        site.cookie = cookie.split(';').next().unwrap().to_string();
        assert_eq!(answer.text().await.unwrap(), "Ok.");
        site
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}/api/v2/{path}", self.server.address)
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.http.get(self.url(path)).header("cookie", &self.cookie)
    }

    fn post(&self, path: &str, form: &[(&str, &str)]) -> RequestBuilder {
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let request = self.http.post(self.url(path)).header("cookie", &self.cookie);
        request.header("content-type", "application/x-www-form-urlencoded").body(body)
    }

    async fn json(&self, path: &str) -> Value {
        let answer = self.get(path).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{path}");
        serde_json::from_str(&answer.text().await.unwrap()).unwrap()
    }

    /// 送出操作，一定要成功。
    async fn run(&self, path: &str, form: &[(&str, &str)]) {
        let answer = self.post(path, form).send().await.unwrap();
        let status = answer.status();
        assert_eq!(status, 200, "{path} {form:?}：{}", answer.text().await.unwrap());
    }

    async fn fails(&self, path: &str, form: &[(&str, &str)], status: u16) {
        assert_eq!(self.post(path, form).send().await.unwrap().status(), status, "{path} {form:?}");
    }
}

fn mock(count: usize) -> Arc<MockBackend> {
    Arc::new(MockBackend::manual(5, count))
}

async fn status(request: RequestBuilder) -> Code {
    request.send().await.unwrap().status()
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_works_without_signing_in() {
    let site = Site::open(mock(3)).await;
    for path in ["app/version", "torrents/info", "sync/maindata", "沒有/這個", "x"] {
        assert_eq!(status(site.get(path)).await, 403, "{path}");
    }
    site.fails("torrents/delete", &[("hashes", "all"), ("deleteFiles", "true")], 403).await;
    site.fails("auth/login", &[("username", "admin"), ("password", "錯")], 401).await;
    assert_eq!(status(site.get("auth/login?username=admin&password=x")).await, 405, "密碼不能放在網址裡");
    // 沒有登入的人不能讓程式收很大的資料。
    let big = "x".repeat(SMALL + 1);
    site.fails("auth/login", &[("username", &big)], 413).await;
    let root = site.http.get(format!("http://{}/", site.server.address)).send().await.unwrap();
    assert_eq!(root.status(), 200);
    // 內建的網頁可以留著，但每次都要問有沒有變。
    let cache = if cfg!(feature = "web-page") { "no-cache" } else { "no-store" };
    for (name, value) in
        [("x-content-type-options", "nosniff"), ("x-frame-options", "SAMEORIGIN"), ("cache-control", cache)]
    {
        assert_eq!(root.headers()[name], value);
    }
    assert!(root.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'self'"));
}

const SMALL: usize = api::SMALL_BODY;

#[tokio::test(flavor = "multi_thread")]
async fn browsers_on_other_sites_are_kept_out() {
    let site = Site::signed_in(mock(3)).await;
    assert_eq!(status(site.get("app/version")).await, 200);
    for (name, value) in [
        ("origin", "http://evil.example"),
        ("referer", "http://evil.example/"),
        ("sec-fetch-site", "cross-site"),
        ("host", "evil.example"),
    ] {
        assert_eq!(status(site.get("app/version").header(name, value)).await, 401, "{name}");
        let delete = site.post("torrents/delete", &[("hashes", "all"), ("deleteFiles", "true")]);
        assert_eq!(status(delete.header(name, value)).await, 401, "{name}");
    }
    assert_eq!(site.json("torrents/info").await.as_array().unwrap().len(), 3, "什麼都沒刪");

    site.run("auth/logout", &[]).await;
    assert_eq!(status(site.get("app/version")).await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn tools_can_use_a_key() {
    let site = Site::open(mock(3)).await;
    let with = |path: &str, key: &str| site.http.get(site.url(path)).header("authorization", format!("Bearer {key}"));
    assert_eq!(status(with("torrents/count", "key")).await, 200);
    let wrong = with("torrents/count", "x").send().await.unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(wrong.headers().contains_key("www-authenticate"));
    assert_eq!(status(with("auth/login", "key")).await, 403);
    assert_eq!(status(site.http.get(site.url("torrents/count")).header("x-api-key", "key")).await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_action_answers() {
    let site = Site::signed_in(mock(5)).await;
    let hash = site.json("torrents/info").await[0]["hash"].as_str().unwrap().to_string();
    for action in api::ACTIONS {
        let path = action.name();
        if action.changes {
            assert_eq!(status(site.get(path)).await, 405, "{path}");
            if path == "app/shutdown" {
                continue;
            }
            let code = status(site.post(path, &[])).await;
            assert!(matches!(code.as_u16(), 400 | 409) || path == "transfer/toggleSpeedLimitsMode", "{path}：{code}");
        } else {
            let code = status(site.get(&format!("{path}?hash={hash}&hashes={hash}&path=/"))).await;
            assert!(code == 200 || path == "torrents/export", "{path}：{code}");
        }
    }
    assert_eq!(status(site.get("torrents/nothing")).await, 404);
    assert_eq!(status(site.get("torrents/properties?hash=abc")).await, 404);
}

/// 名稱從 qBittorrent 的 serialize_torrent.h 抄來：少一個欄位，工具就可能不能用。
#[tokio::test(flavor = "multi_thread")]
async fn torrents_have_the_fields_of_qbittorrent() {
    let fields = "hash infohash_v1 infohash_v2 name magnet_uri size progress dlspeed upspeed priority num_seeds num_complete \
        num_leechs num_incomplete ratio popularity eta state error seq_dl f_l_piece_prio category tags super_seeding \
        force_start save_path download_path content_path root_path added_on completion_on tracker trackers_count dl_limit \
        up_limit downloaded uploaded downloaded_session uploaded_session amount_left completed max_ratio max_seeding_time \
        max_inactive_seeding_time ratio_limit seeding_time_limit inactive_seeding_time_limit share_limits_mode \
        share_limit_action seen_complete last_activity total_size auto_tmm time_active seeding_time availability reannounce \
        comment private has_metadata connections_count connections_limit total_wasted pieces_num piece_size pieces_have \
        created_by creation_date has_tracker_warning has_tracker_error has_other_announce_error";
    let site = Site::signed_in(mock(5)).await;
    let list = site.json("torrents/info").await;
    let ours: BTreeSet<&str> = list[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(ours, fields.split_whitespace().collect());
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_are_filtered_sorted_and_cut() {
    let site = Site::signed_in(mock(60)).await;
    let all = site.json("torrents/info").await;
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 60);
    let names = |list: &Value| list.as_array().unwrap().iter().map(|t| t["name"].clone()).collect::<Vec<_>>();
    let stopped = site.json("torrents/info?filter=stopped").await;
    assert!(!names(&stopped).is_empty() && names(&stopped).len() < 60);
    let sorted = site.json("torrents/info?sort=size&reverse=true&limit=3&offset=1").await;
    let mut sizes: Vec<u64> = all.iter().map(|t| t["size"].as_u64().unwrap()).collect();
    sizes.sort_by(|a, b| b.cmp(a));
    assert_eq!(sorted.as_array().unwrap().iter().map(|t| t["size"].as_u64().unwrap()).collect::<Vec<_>>(), sizes[1..4]);
    let last = site.json("torrents/info?sort=name&offset=-2").await;
    assert_eq!(last.as_array().unwrap().len(), 2);
    assert_eq!(status(site.get("torrents/info?sort=nothing")).await, 400);
    let hash = all[7]["hash"].as_str().unwrap();
    let one = site.json(&format!("torrents/info?hashes={hash}%7Cabc&includeFiles=true&includeTrackers=true")).await;
    assert_eq!(names(&one), [all[7]["name"].clone()]);
    assert!(one[0]["trackers"].is_array());
}

#[tokio::test(flavor = "multi_thread")]
async fn maindata_sends_only_what_changed() {
    let backend = mock(20);
    let site = Site::signed_in(backend.clone()).await;
    let first = site.json("sync/maindata").await;
    assert_eq!((&first["full_update"], &first["rid"]), (&json!(true), &json!(1)));
    assert_eq!(first["torrents"].as_object().unwrap().len(), 20);
    assert!(first["server_state"]["dl_info_speed"].is_number() && first["trackers"].is_object());
    let hash = first["torrents"].as_object().unwrap().keys().next().unwrap().clone();

    let quiet = site.json("sync/maindata?rid=1").await;
    assert_eq!(quiet, json!({"rid": 2}));
    site.run("torrents/rename", &[("hash", &hash), ("name", "新的\n名稱")]).await;
    site.run("torrents/createTags", &[("tags", "網頁, 二")]).await;
    let changed = site.json("sync/maindata?rid=2").await;
    let fields: Vec<&String> = changed["torrents"][&hash].as_object().unwrap().keys().collect();
    assert_eq!(fields, ["magnet_uri", "name"], "只有名稱（磁力連結裡也有）");
    assert_eq!(changed["torrents"][&hash]["name"], "新的 名稱");
    assert_eq!(changed["tags"], json!(["二", "網頁"]));
    site.run("torrents/delete", &[("hashes", &hash), ("deleteFiles", "false")]).await;
    let gone = site.json("sync/maindata?rid=3").await;
    assert_eq!(gone["torrents_removed"], json!([hash]));
    // 回應遺失，再問一次：還是拿得到。
    assert_eq!(site.json("sync/maindata?rid=3").await["torrents_removed"], json!([hash]));

    // 桌面介面的錯誤訊息不會被網頁拿走，版本號也各自算。
    assert_eq!(backend.poll(0).changed.len(), 19);
}

#[tokio::test(flavor = "multi_thread")]
async fn categories_tags_and_limits() {
    let site = Site::signed_in(mock(5)).await;
    let list = site.json("torrents/info").await;
    let hash = list[0]["hash"].as_str().unwrap();
    let now = async || site.json(&format!("torrents/info?hashes={hash}")).await[0].clone();

    site.fails("torrents/setCategory", &[("hashes", hash), ("category", "網頁")], 409).await;
    let default = [("ratioLimit", "-2"), ("seedingTimeLimit", "-2"), ("inactiveSeedingTimeLimit", "-2")];
    site.run("torrents/setShareLimits", &[&[("hashes", hash)], &default[..]].concat()).await;
    site.run(
        "torrents/createCategory",
        &[("category", "網頁"), ("savePath", "網頁"), ("downloadPathEnabled", "false"), ("ratioLimit", "3")],
    )
    .await;
    site.fails("torrents/createCategory", &[("category", "網頁")], 409).await;
    site.fails("torrents/createCategory", &[("category", "a//b")], 409).await;
    site.fails("torrents/editCategory", &[("category", "網頁"), ("seedingTimeLimit", "x")], 400).await;
    site.run("torrents/editCategory", &[("category", "網頁"), ("seedingTimeLimit", "60")]).await;
    let category = &site.json("torrents/categories").await["網頁"];
    assert_eq!(
        (&category["ratio_limit"], &category["seeding_time_limit"], &category["download_path"]),
        (&json!(3.0), &json!(60), &json!(false)),
        "{category}"
    );
    site.run("torrents/setCategory", &[("hashes", hash), ("category", "網頁")]).await;
    let t = now().await;
    assert_eq!((&t["category"], &t["ratio_limit"], &t["max_ratio"]), (&json!("網頁"), &json!(-2.0), &json!(3.0)));
    // 分類的限制改了，torrent 生效的也要跟著變。
    site.run("torrents/editCategory", &[("category", "網頁"), ("ratioLimit", "-1")]).await;
    assert_eq!(now().await["max_ratio"], json!(-1.0));

    site.run(
        "torrents/setShareLimits",
        &[("hashes", hash), ("ratioLimit", "1.5"), ("seedingTimeLimit", "-1"), ("inactiveSeedingTimeLimit", "-2")],
    )
    .await;
    let t = now().await;
    assert_eq!(
        (&t["ratio_limit"], &t["seeding_time_limit"], &t["inactive_seeding_time_limit"]),
        (&json!(1.5), &json!(-1), &json!(-2))
    );

    site.run("torrents/setTags", &[("hashes", hash), ("tags", "b,a")]).await;
    site.run("torrents/addTags", &[("hashes", hash), ("tags", "c")]).await;
    assert_eq!(now().await["tags"], "a, b, c");
    site.run("torrents/setTags", &[("hashes", hash), ("tags", "c")]).await;
    assert_eq!(now().await["tags"], "c");
    site.run("torrents/removeTags", &[("hashes", hash)]).await;
    assert_eq!(now().await["tags"], "");

    site.run("torrents/setDownloadLimit", &[("hashes", hash), ("limit", "2048")]).await;
    assert_eq!(site.json(&format!("torrents/downloadLimit?hashes={hash}")).await, json!({ hash: 2048 }));
    site.run("torrents/removeCategories", &[("categories", "網頁\n沒有")]).await;
    assert_eq!(now().await["category"], "");
}

#[tokio::test(flavor = "multi_thread")]
async fn preferences_are_changed_one_by_one() {
    let backend = mock(3);
    let mut downloads = backend.download_settings().unwrap();
    downloads.run_on_finished = "echo".into();
    downloads.mail.password = "信箱密碼".into();
    backend.execute(Command::SetDownloadSettings(downloads)).unwrap();
    let site = Site::signed_in(backend.clone()).await;
    let before = site.get("app/preferences").send().await.unwrap().text().await.unwrap();
    assert!(!before.contains("信箱密碼"), "不給密碼");

    let set = async |changes: Value| {
        let json = changes.to_string();
        site.post("app/setPreferences", &[("json", &json)]).send().await.unwrap().status().as_u16()
    };
    let changes = json!({
        "queueing_enabled": true, "max_active_downloads": 7, "max_active_torrents": -1,
        "max_ratio_enabled": true, "max_ratio": 2, "max_ratio_act": 1,
        "dl_limit": 1024, "schedule_from_hour": 23, "bittorrent_protocol": 1,
        "autorun_enabled": true, "autorun_program": "rm -rf /", "web_ui_username": "x", "nothing": [1],
    });
    assert_eq!(set(changes).await, 200);
    let queue = QueueSettings { enabled: true, max_downloads: Some(7), max_active: None, ..QueueSettings::default() };
    assert_eq!(backend.queue_settings(), Some(queue), "沒有給的不變");
    assert_eq!(backend.peer_protocol(), Some(PeerProtocol::TcpOnly));
    assert_eq!(backend.speed_settings().unwrap().download, 1024);
    let downloads = backend.download_settings().unwrap();
    assert!(!downloads.run_on_finished_enabled && downloads.run_on_finished == "echo", "不能從網頁改要執行的程式");
    let now = site.json("app/preferences").await;
    for (name, value) in [("max_ratio", json!(2.0)), ("max_ratio_act", json!(1)), ("schedule_from_hour", json!(23))] {
        assert_eq!(now[name], value, "{name}");
    }

    // 有一項不對，全部都不改。
    for bad in [
        json!({"queueing_enabled": false, "schedule_to_hour": 99}),
        json!({"dht": false, "save_path": "相對"}),
        json!([1]),
    ] {
        assert_eq!(set(bad.clone()).await, 400, "{bad}");
    }
    assert!(backend.queue_settings().unwrap().enabled && backend.connection_settings().unwrap().dht);

    // 未完成的路徑可以是空的，不能擋住別的設定。
    assert_eq!(set(json!({"temp_path": ""})).await, 200);
    assert_eq!(set(json!({"dht": false})).await, 200);
    assert!(!backend.connection_settings().unwrap().dht);
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_links() {
    let site = Site::signed_in(mock(3)).await;
    let hash = "0123456789abcdef0123456789abcdef01234567";
    let magnet = format!("magnet:?xt=urn:btih:{hash}&dn=x");
    let urls = format!("{magnet}\n\n/etc/passwd\nfile:///etc/passwd\nmagnet:?x");
    let answer =
        site.post("torrents/add", &[("urls", &urls), ("rename", "改名"), ("tags", "a,b")]).send().await.unwrap();
    assert_eq!(answer.status(), 200);
    let answer: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
    assert_eq!(
        answer,
        json!({"success_count": 1, "failure_count": 3, "pending_count": 0, "added_torrent_ids": [hash]})
    );
    let list = site.json("torrents/info?tag=b").await;
    assert!(list.as_array().unwrap().iter().any(|t| t["name"] == "改名"), "{list}");
    site.fails("torrents/add", &[("urls", "/etc/passwd")], 409).await;
    site.fails("torrents/add", &[("urls", &magnet), ("filePriorities", "1")], 400).await;
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 真的引擎：上傳 .torrent、看內容、匯出、刪除。
#[tokio::test(flavor = "multi_thread")]
async fn a_torrent_from_upload_to_removal() {
    let root = TempDir(std::env::temp_dir().join(format!("qbt-web-{}", std::process::id())));
    let config = EngineConfig {
        download_dir: root.0.join("下載"),
        data_dir: root.0.join("資料"),
        listen_port: None,
        upnp: false,
        dht: false,
        lsd: false,
    };
    let backend = Arc::new(LibrqbitBackend::start(config));
    let site = Site::signed_in(backend.clone()).await;
    for _ in 0..100 {
        if !backend.is_starting() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let bytes = crate::watch::tests::torrent_bytes();
    let hash = librqbit::torrent_from_bytes(&bytes).unwrap().info_hash.as_string();
    let upload = async |data: &[u8], name: &str| {
        let mut body = Vec::new();
        for (field, value) in
            [("stopped", "true"), ("category", ""), ("dlLimit", "4096"), ("sequentialDownload", "true")]
        {
            body.extend(
                format!("--edge\r\ncontent-disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n").bytes(),
            );
        }
        body.extend(
            format!("--edge\r\ncontent-disposition: form-data; name=\"torrents\"; filename=\"{name}\"\r\n\r\n").bytes(),
        );
        body.extend(data);
        body.extend("\r\n--edge--\r\n".bytes());
        let request = site.http.post(site.url("torrents/add")).header("cookie", &site.cookie);
        request.header("content-type", "multipart/form-data; boundary=edge").body(body).send().await.unwrap()
    };
    assert_eq!(upload(b"not a torrent", "x.torrent").await.status(), 415);
    let answer = upload(&bytes, "中.torrent").await;
    assert_eq!(answer.status(), 200);
    let answer: Value = serde_json::from_str(&answer.text().await.unwrap()).unwrap();
    assert_eq!(answer["added_torrent_ids"], json!([hash]));

    let mut torrent = Value::Null;
    for _ in 0..100 {
        torrent = site.json(&format!("torrents/info?hashes={hash}")).await[0].clone();
        if torrent["state"] == "stoppedDL" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        (&torrent["state"], &torrent["dl_limit"], &torrent["seq_dl"]),
        (&json!("stoppedDL"), &json!(4096), &json!(true))
    );
    assert_eq!(upload(&bytes, "again.torrent").await.status(), 409, "已經有了");

    let files = site.json(&format!("torrents/files?hash={hash}")).await;
    assert!(files[0]["size"].as_u64().unwrap() > 0 && files[0]["is_seed"] == false, "{files}");
    let pieces = site.json(&format!("torrents/pieceStates?hash={hash}")).await;
    let count = torrent["pieces_num"].as_u64().unwrap();
    assert_eq!(pieces.as_array().unwrap().len() as u64, count);
    site.run("torrents/filePrio", &[("hash", &hash), ("id", "0"), ("priority", "7")]).await;
    site.fails("torrents/filePrio", &[("hash", &hash), ("id", "999"), ("priority", "7")], 409).await;

    let export = site.get(&format!("torrents/export?hash={hash}")).send().await.unwrap();
    assert_eq!(export.headers()["content-type"], "application/x-bittorrent");
    let exported = export.bytes().await.unwrap();
    assert_eq!(librqbit::torrent_from_bytes(&exported).unwrap().info_hash.as_string(), hash);

    site.run("torrents/delete", &[("hashes", &hash), ("deleteFiles", "true")]).await;
    assert_eq!(site.json("torrents/info").await, json!([]));
    backend.shutdown().await;
}

/// 網頁把 API 的資料讀回來之後，列表每一欄顯示的和桌面一樣。
#[test]
fn the_page_shows_what_the_desktop_shows() {
    use crate::format::UnitSystem;
    use crate::model::Column;
    let backend: Arc<dyn TorrentBackend> = Arc::new(MockBackend::manual(7, 60));
    let (view, _) = super::view::Mirror::new(backend).view();
    assert!(view.items.len() > 20);
    for item in &view.items {
        let t = &item.torrent;
        // 「最後活動」是相對現在的時間：剛好跨過一秒就重來。
        let (read, desktop) = loop {
            let now = super::serialize::now();
            let fields = super::serialize::torrent(item);
            if super::serialize::now() == now {
                let mut desktop = t.clone();
                // 從來沒有活動過的，API 用加入的時間（同 qBittorrent）。
                let since = || t.added_on.map(|added| (now - added).max(0) as u64);
                desktop.time_since_activity_secs = t.time_since_activity_secs.or_else(since);
                break (qbt_core::web_api::torrent(t.id.as_str(), &fields, now), desktop);
            }
        };
        for column in Column::ALL {
            let show = |t| column.display(t, UnitSystem::Binary);
            assert_eq!(show(&read), show(&desktop), "{}：{column:?}", t.name);
        }
        assert_eq!((read.state, read.sequential, &read.tags), (t.state, t.sequential, &t.tags));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn large_answers_are_compressed_when_the_client_can_read_them() {
    use std::io::Read;
    let site = Site::signed_in(mock(40)).await;
    let ask =
        async |encoding: &str| site.get("torrents/info").header("accept-encoding", encoding).send().await.unwrap();
    let plain = ask("identity").await;
    assert!(!plain.headers().contains_key("content-encoding"));
    let plain = plain.bytes().await.unwrap();

    let packed = ask("gzip, br").await;
    assert_eq!(packed.headers()["content-encoding"], "gzip");
    let packed = packed.bytes().await.unwrap();
    assert!(packed.len() * 3 < plain.len(), "{} 對 {}", packed.len(), plain.len());
    let mut text = String::new();
    flate2::read::GzDecoder::new(&packed[..]).read_to_string(&mut text).unwrap();
    assert!(serde_json::from_str::<Value>(&text).unwrap().as_array().unwrap().len() == 40);

    // 短的不用。
    let small = site.get("app/version").header("accept-encoding", "gzip").send().await.unwrap();
    assert!(!small.headers().contains_key("content-encoding"));
}

/// 內建網頁的建置（發佈版）：沒有登入也拿得到網頁，而且要的檔案都在。
#[cfg(feature = "web-page")]
#[tokio::test(flavor = "multi_thread")]
async fn the_page_is_included() {
    let site = Site::open(mock(3)).await;
    let get = async |path: &str| {
        let answer = site.http.get(format!("http://{}{path}", site.server.address)).send().await.unwrap();
        assert_eq!(
            (answer.status().as_u16(), &answer.headers()["cache-control"]),
            (200, &"no-cache".parse().unwrap()),
            "{path}"
        );
        answer.bytes().await.unwrap()
    };
    let html = String::from_utf8(get("/").await.to_vec()).unwrap();
    assert!(html.contains("start.js") && html.contains("style.css") && html.contains("icon.svg"));
    assert!(String::from_utf8(get("/start.js").await.to_vec()).unwrap().contains("app.wasm"));
    assert!(get("/app.wasm").await.starts_with(b"\0asm"));
    for path in ["/app.js", "/style.css", "/icon.svg"] {
        assert!(!get(path).await.is_empty(), "{path}");
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn until(what: &str, mut ready: impl AsyncFnMut() -> bool) {
    for _ in 0..200 {
        if ready().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("等太久：{what}");
}

/// 換設定時用同一個連接埠重新開啟；連續改好幾次，最後一次生效。
#[tokio::test(flavor = "multi_thread")]
async fn new_settings_replace_the_running_server() {
    let port = free_port();
    let settings = |key: &str| Settings {
        address: SocketAddr::from(([127, 0, 0, 1], port)),
        username: "admin".into(),
        password: String::new(),
        api_key: Some(super::settings::hash_key(key)),
        domains: Vec::new(),
        tls: None,
    };
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let ask = async |key: &str| {
        let url = format!("http://127.0.0.1:{port}/api/v2/app/version");
        http.get(url).header("x-api-key", key).send().await.ok().map(|a| a.status().as_u16())
    };
    let mut manager = Manager::default();
    for key in ["a", "b", "c"] {
        manager.apply(Ok(Some(settings(key))), mock(1));
    }
    until("最後的設定", async || ask("c").await == Some(200)).await;
    assert_eq!((ask("a").await, ask("b").await), (Some(401), Some(401)));
    manager.apply(Err("憑證不能用".into()), mock(1));
    until("設定不能用時關閉", async || ask("c").await.is_none()).await;

    // 連接埠被占用：開不成，讓出來之後同樣的設定再套用一次就好。
    let other = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    manager.apply(Ok(Some(settings("d"))), mock(1));
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(other);
    manager.apply(Ok(Some(settings("d"))), mock(1));
    until("再試一次", async || ask("d").await == Some(200)).await;
    manager.apply(Ok(None), mock(1));
    until("關閉", async || ask("d").await.is_none()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn https_with_a_certificate_of_ones_own() {
    let dir = std::env::temp_dir().join(format!("qbt-rs-web-tls-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let (certificate, private_key) = (dir.join("cert.pem"), dir.join("key.pem"));
    std::fs::write(&certificate, made.cert.pem()).unwrap();
    std::fs::write(&private_key, made.signing_key.serialize_pem()).unwrap();
    let saved = super::settings::WebSettings {
        enabled: true,
        password: crate::password::generate("密碼").unwrap(),
        https: true,
        certificate: certificate.display().to_string(),
        private_key: private_key.display().to_string(),
        ..Default::default()
    };
    // 憑證和私鑰放反了。
    let swapped = super::settings::WebSettings { certificate: saved.private_key.clone(), ..saved.clone() };
    assert!(swapped.server().is_err());

    let settings = Settings { address: "127.0.0.1:0".parse().unwrap(), ..saved.server().unwrap().unwrap() };
    let server = start(settings, mock(1)).await.unwrap();
    let root = reqwest::Certificate::from_pem(made.cert.pem().as_bytes()).unwrap();
    let http = reqwest::Client::builder().no_proxy().tls_certs_only([root]).build().unwrap();
    let port = server.address.port();
    let answer = http
        .post(format!("https://localhost:{port}/api/v2/auth/login"))
        .header("origin", format!("https://localhost:{port}"))
        .header("content-type", "application/x-www-form-urlencoded")
        .body("username=admin&password=%E5%AF%86%E7%A2%BC")
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    assert!(answer.headers()["set-cookie"].to_str().unwrap().contains("; Secure"), "只在加密的連線送 cookie");
    assert!(http.get(format!("http://localhost:{port}/")).send().await.is_err(), "不接受沒有加密的連線");
    std::fs::remove_dir_all(&dir).unwrap();
}
