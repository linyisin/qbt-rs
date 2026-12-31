// qbt-rs — 搜尋引擎的測試：本機的假伺服器，不連外部網路
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let dir = std::env::temp_dir().join(format!("qbt-rs-search-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const RSS: &str = r#"<rss xmlns:torznab="t"><channel><item><title>debian 13</title><link>/dl/redirect</link>
<torznab:attr name="seeders" value="3"/></item></channel></rss>"#;

/// 迷你 HTTP 伺服器：依路徑回應，順便記下收到的請求。
async fn server() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut request = vec![0u8; 8192];
                let n = stream.read(&mut request).await.unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..n]).split(' ').nth(1).unwrap_or_default().to_string();
                log.lock().unwrap().push(path.clone());
                let ok = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let to = |place: &str| format!("HTTP/1.1 302 Found\r\nLocation: {place}\r\nContent-Length: 0\r\n\r\n");
                let response = match path.split('?').next().unwrap_or_default() {
                    "/api" if path.contains("t=caps") && path.contains("apikey=good") => {
                        ok(r#"<caps><server title="假伺服器"/><categories><category id="2000"/></categories></caps>"#)
                    }
                    "/api" if path.contains("apikey=good") => ok(RSS),
                    "/api" => ok(r#"<error code="100" description="Invalid API Key"/>"#),
                    "/list" => ok(r#"{"rows": [{"n": "arch linux", "l": "/page"}]}"#),
                    "/page" => ok(r#"<a class="t" href="/file.torrent">下載</a>"#),
                    "/dl/redirect" => to("magnet:?xt=urn:btih:abc"),
                    "/file.torrent" => ok("d4:infod4:name1:aee"),
                    "/login" => ok("<html>請先登入</html>"),
                    "/loop" => to("/loop"),
                    "/local" => to("file:///etc/passwd"),
                    // 說有很多，其實一直不送。
                    "/huge" => "HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n".into(),
                    _ => "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n".into(),
                };
                // 每個連線只回應一次：要先說會關閉，不然對方可能沿用正在關閉的連線。
                let response = response.replacen("\r\n", "\r\nConnection: close\r\n", 1);
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    (base, seen)
}

fn torznab(url: &str, key: &str) -> Torznab {
    Torznab { url: url.into(), api_key: key.into(), categories: vec!["movies".into()] }
}

fn definition(id: &str, base: &str, path: &str) -> String {
    json!({
        "format": 1, "id": id, "name": id, "url": base,
        "search": { "url": format!("{base}{path}?q={{query}}") },
        "results": { "type": "json", "rows": "rows", "name": "{n}", "link": "{l}" },
        "download": "{a.t@href}"
    })
    .to_string()
}

async fn collect(engine: &SearchEngine, ids: &[String]) -> (Vec<SearchResult>, SearchOutcome) {
    let mut results = Vec::new();
    let events: Vec<SearchEvent> = engine.search(ids, "all".into(), "a b".into()).collect().await;
    let mut outcome = None;
    for event in events {
        match event {
            SearchEvent::Results(r) => results.extend(r),
            SearchEvent::Finished(o) => outcome = Some(o),
        }
    }
    results.sort_by(|a, b| a.name.cmp(&b.name));
    (results, outcome.expect("一定要有結束事件"))
}

#[tokio::test]
async fn searches_all_sources_and_reports_failures() {
    let dir = TempDir::new();
    let (base, seen) = server().await;
    let mut engine = SearchEngine::new(Some(&dir.0));
    engine.sources.clear();
    engine.add_torznab("", "Jackett", torznab(&base, "good")).unwrap();
    engine.import(&definition("site", &base, "/list")).unwrap();
    let ids: Vec<String> = engine.sources.iter().map(|s| s.id.clone()).collect();
    let (results, outcome) = collect(&engine, &ids).await;
    assert_eq!(outcome, SearchOutcome::Done);
    assert_eq!(results.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["arch linux", "debian 13"]);
    assert!(seen.lock().unwrap().iter().any(|p| p == "/list?q=a%20b"));

    // 說明頁裡的連結、轉址到磁力連結，都能下載。
    let Fetched::File(path) = engine.download_task(&results[0]).await.unwrap() else { panic!() };
    assert_eq!(std::fs::read(&path).unwrap(), b"d4:infod4:name1:aee");
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(&path).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600, "可能有私人 tracker 的通行碼");
    }
    let _ = std::fs::remove_file(path);
    let magnet = engine.download_task(&results[1]).await.unwrap();
    assert_eq!(magnet, Fetched::Magnet("magnet:?xt=urn:btih:abc".into()));

    // 一個來源失敗不影響其他的；全部失敗才算失敗。說明裡有來源的名稱，沒有 API 金鑰。
    engine.add_torznab("壞的", "", torznab(&format!("{base}/x"), "SECRET")).unwrap();
    let ids: Vec<String> = engine.sources.iter().map(|s| s.id.clone()).collect();
    let (results, outcome) = collect(&engine, &ids).await;
    assert_eq!(results.len(), 2);
    let SearchOutcome::Partial(text) = outcome else { panic!("{outcome:?}") };
    assert!(text.contains("壞的") && !text.contains("SECRET"), "{text}");
    let (_, outcome) = collect(&engine, &ids[2..]).await;
    assert!(matches!(outcome, SearchOutcome::Failed(_)), "{outcome:?}");
}

#[tokio::test]
async fn bad_downloads_are_explained() {
    let (base, _) = server().await;
    for (path, reason) in [
        ("/login", "不是 .torrent"),
        ("/loop", "一直轉址"),
        ("/local", "不能下載"),
        ("/huge", "太大"),
        ("/nothing", "HTTP 500"),
    ] {
        let error = fetch_torrent(&format!("{base}{path}")).await.unwrap_err();
        assert!(error.contains(reason), "{path}：{error}");
    }
    assert!(fetch_torrent("http://127.0.0.1:1/x").await.unwrap_err().contains("連不上"));
}

#[tokio::test]
async fn checks_torznab_servers() {
    let (base, _) = server().await;
    let (t, title) = check_torznab(format!(" {base} "), " good ".into()).await.unwrap();
    assert_eq!((title.as_str(), t.categories), ("假伺服器", vec!["movies".to_string()]));
    assert!(check_torznab(base.clone(), "bad".into()).await.unwrap_err().contains("API 金鑰"));
    assert!(check_torznab(format!("{base}/x"), "good".into()).await.is_err());
    assert!(check_torznab("不是網址".into(), String::new()).await.unwrap_err().contains("http"));
}

#[test]
fn sources_are_saved() {
    let dir = TempDir::new();
    let mut engine = SearchEngine::new(Some(&dir.0));
    assert!(engine.sources.iter().all(|s| s.built_in && s.enabled), "一開始只有內建的");
    let built_in = engine.sources[0].id.clone();
    engine.set_enabled(&built_in, false).unwrap();
    engine.add_torznab("  ", "", torznab("http://example.org/a", "k")).unwrap();
    engine.add_torznab("新名稱", "", torznab("http://example.org/a", "k2")).unwrap();
    engine.import(&definition("site", "https://example.org", "/list")).unwrap();
    engine.set_enabled("site", false).unwrap();
    engine.import(&definition("site", "https://example.org", "/new")).unwrap();
    assert!(engine.import(&definition(&built_in, "https://example.org", "/x")).is_err(), "不能換掉內建的");

    let mut again = SearchEngine::new(Some(&dir.0));
    assert_eq!(again.sources, engine.sources);
    assert_eq!(again.sources.len(), BUILT_IN.len() + 2, "同一個網址、同一個代碼是更新，不是多一個");
    assert_eq!(again.sources[1].name, "新名稱");
    assert!(!again.get("site").unwrap().enabled, "更新設定檔不改變啟用與否");
    #[cfg(unix)]
    {
        let mode = std::fs::metadata(sources_file(&dir.0)).unwrap().permissions();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&mode) & 0o777, 0o600, "裡面有 API 金鑰");
    }
    again.remove("site").unwrap();
    again.remove(&built_in).unwrap();
    assert!(again.get("site").is_none() && again.get(&built_in).is_some(), "內建的不能移除");

    // 壞掉的檔案留著，不會被蓋掉。
    std::fs::write(sources_file(&dir.0), "{壞掉").unwrap();
    let mut broken = SearchEngine::new(Some(&dir.0));
    assert_eq!(broken.sources.len(), BUILT_IN.len());
    broken.set_enabled(&built_in, true).unwrap();
    assert_eq!(std::fs::read_to_string(dir.0.join("search/sources.json.broken")).unwrap(), "{壞掉");
}

#[test]
fn old_python_plugins_are_mentioned_once() {
    let dir = TempDir::new();
    let engines = dir.0.join("nova3").join("engines");
    std::fs::create_dir_all(&engines).unwrap();
    for name in ["__init__.py", "eztv.py", "abc.py", "versions.txt"] {
        std::fs::write(engines.join(name), "").unwrap();
    }
    let notice = SearchEngine::new(Some(&dir.0)).take_notice().unwrap();
    assert!(notice.contains("abc、eztv") && !notice.contains("init"), "{notice}");
    assert!(engines.join("eztv.py").exists(), "舊檔案不刪");
    assert_eq!(SearchEngine::new(Some(&dir.0)).take_notice(), None, "只說一次");
    assert_eq!(SearchEngine::new(Some(&TempDir::new().0)).take_notice(), None);
}

/// 連網測試：用內建的 Internet Archive 搜尋，並下載一個 .torrent。
/// `cargo test online_search -- --ignored --nocapture`
#[tokio::test]
#[ignore = "需要網路"]
async fn online_search() {
    let dir = TempDir::new();
    let engine = SearchEngine::new(Some(&dir.0));
    let events: Vec<SearchEvent> =
        engine.search(&["internet-archive".into()], "movies".into(), "night of the living dead".into()).collect().await;
    let results: Vec<SearchResult> = events
        .iter()
        .filter_map(|e| match e {
            SearchEvent::Results(r) => Some(r.clone()),
            SearchEvent::Finished(_) => None,
        })
        .flatten()
        .collect();
    println!("{} 筆，{:?}", results.len(), events.last());
    results.iter().take(3).for_each(|r| println!("{r:?}"));
    assert!(matches!(events.last(), Some(SearchEvent::Finished(SearchOutcome::Done))));
    let fetched = engine.download_task(&results[0]).await.unwrap();
    println!("{fetched:?}");
    let Fetched::File(path) = fetched else { panic!() };
    assert!(librqbit::torrent_from_bytes(&std::fs::read(&path).unwrap()).is_ok());
    let _ = std::fs::remove_file(path);
}
