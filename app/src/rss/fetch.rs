// qbt-rs — 下載 feed
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對應 qBittorrent 用 `Net::DownloadManager` 下載 feed 的部分（src/base/net）。大小上限同 qBittorrent
// 讀 RSS 設定檔的 10 MiB；錯誤訊息照 CLAUDE.md：說明發生什麼事與怎麼處理，原始錯誤只放在 detail。

use std::time::Duration;

/// feed 內容的大小上限。
const MAX_SIZE: usize = 10 * 1024 * 1024;

/// HTTP client：依設定裡的 proxy（「用於 RSS」或「一般用途」）。
fn client(purpose: crate::net::Purpose) -> reqwest::Client {
    crate::net::client(purpose, Duration::from_secs(30))
}

/// 下載失敗的說明。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchError {
    pub message: String,
    pub detail: String,
}

/// 下載一個 feed 的內容（「用於 RSS」的 proxy）。
pub async fn fetch(url: String) -> Result<Vec<u8>, FetchError> {
    fetch_for(crate::net::Purpose::Rss, url).await
}

/// 下載一個網址的內容，用指定用途的 proxy（tracker 清單用「一般用途」）。
pub async fn fetch_for(purpose: crate::net::Purpose, url: String) -> Result<Vec<u8>, FetchError> {
    let fail = |message: &str, detail: String| FetchError { message: message.to_string(), detail };
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(fail("只支援 http:// 或 https:// 開頭的網址，請確認訂閱的網址", url));
    }
    let response = client(purpose).get(&url).send().await.map_err(|e| {
        if e.is_timeout() {
            fail("網站太久沒有回應，稍後會再自動更新；一直失敗的話請確認網址", e.to_string())
        } else {
            fail("連不上這個網站，請確認網址與網路連線", e.to_string())
        }
    })?;
    let status = response.status();
    if !status.is_success() {
        let message = match status.as_u16() {
            404 | 410 => "網站上找不到這個 feed（HTTP 404），請確認網址是否正確".to_string(),
            401 | 403 => format!("網站拒絕存取（HTTP {}），這個 feed 可能需要登入或已經不公開", status.as_u16()),
            code => format!("網站回應錯誤（HTTP {code}），稍後會再自動更新"),
        };
        return Err(FetchError { message, detail: status.to_string() });
    }
    crate::net::read_limited(response, MAX_SIZE).await.map_err(|e| match e {
        crate::net::ReadError::TooLarge => fail("feed 超過 10 MiB，太大了，請確認網址是不是 RSS feed", url),
        crate::net::ReadError::Interrupted(detail) => fail("下載到一半中斷了，稍後會再自動更新", detail),
    })
}

/// 網址的主機名稱（同一個主機的抓取要間隔一段時間）。
pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority.rsplit('@').next().unwrap_or(authority).to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 連網測試：抓幾個真的 feed（RSS 2.0、Atom）並解析，再抓網站圖示。RSS 1.0（RDF）同 qBittorrent
    /// 的 rss_parser.cpp 不支援，要回報錯誤。
    /// `cargo test online_feeds -- --ignored --nocapture`
    #[test]
    #[ignore = "需要網路"]
    fn online_feeds() {
        let feeds = [
            "https://distrowatch.com/news/torrents.xml",
            "https://www.kernel.org/feeds/kdist.xml",
            "https://github.com/qbittorrent/qBittorrent/releases.atom",
        ];
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let now = 1_763_000_000_000;
        for url in feeds {
            let data = rt.block_on(fetch(url.to_string())).unwrap_or_else(|e| panic!("{url}: {e:?}"));
            let parsed = crate::rss::parser::parse(&data, "", now);
            println!("{url}\n  標題「{}」 文章 {} 篇 錯誤 {:?}", parsed.title, parsed.articles.len(), parsed.error);
            for a in parsed.articles.iter().take(3) {
                println!("  - {} | {} | torrent={} | 日期 {:?}", a.title, a.link, a.torrent_url, a.date);
            }
            assert!(parsed.error.is_none(), "{url}: {:?}", parsed.error);
            assert!(!parsed.title.is_empty() && !parsed.articles.is_empty(), "{url}");
            assert!(
                parsed.articles.iter().all(|a| !a.title.is_empty() && a.date.is_some_and(|d| d != now)),
                "{url}：每篇都要有標題與日期"
            );
            let icon = rt.block_on(crate::rss::icon::fetch_icon(url.to_string()));
            match &icon {
                Ok(bytes) => println!(
                    "  圖示 {} bytes，解碼 {:?}",
                    bytes.len(),
                    crate::rss::icon::decode(bytes).map(|i| (i.width, i.height))
                ),
                Err(e) => println!("  圖示失敗：{e}"),
            }
        }
        // RSS 1.0（RDF）：同原版回報格式錯誤，不當掉。
        let data = rt.block_on(fetch("https://www.debian.org/News/news".to_string())).unwrap();
        let rdf = crate::rss::parser::parse(&data, "", now);
        println!("Debian（RDF）：{:?}", rdf.error);
        assert!(rdf.error.is_some() && rdf.articles.is_empty());
        // distrowatch 的 torrent feed：每篇都要有 .torrent 連結（enclosure 或 link）。
        let data = rt.block_on(fetch(feeds[0].to_string())).unwrap();
        let parsed = crate::rss::parser::parse(&data, "", now);
        assert!(parsed.articles.iter().all(|a| !a.torrent_url.is_empty()));
    }

    #[test]
    fn hosts() {
        assert_eq!(host_of("https://Example.com/rss?x=1"), "example.com");
        assert_eq!(host_of("http://user:pw@host:8080/a"), "host:8080");
        assert_eq!(host_of("https://host"), "host");
    }

    #[tokio::test]
    async fn rejects_other_schemes() {
        let error = fetch("ftp://example.com/rss".into()).await.unwrap_err();
        assert!(error.message.contains("http://"));
    }

    /// 本機 HTTP 伺服器：回傳 feed、404。
    #[tokio::test]
    async fn downloads_and_reports_http_errors() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let mut buf = vec![0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let response = if request.starts_with("GET /feed ") {
                    let body = "<rss><channel><title>t</title></channel></rss>";
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        let body = fetch(format!("http://{addr}/feed")).await.unwrap();
        assert!(String::from_utf8(body).unwrap().contains("<title>t</title>"));
        let error = fetch(format!("http://{addr}/missing")).await.unwrap_err();
        assert!(error.message.contains("404"));
    }
}
