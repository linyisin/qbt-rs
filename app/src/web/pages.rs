// qbt-rs — 網頁介面的靜態檔案（web/，由 tools/build-web 產生）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 沒有登入也拿得到：裡面只有介面，沒有任何資料（同 qBittorrent 的公開頁面）。
// 平常的建置不含網頁；加上 `--features web-page` 才編進來，要先執行 `cargo run -p build-web`。

use std::io::Read;

use bytes::Bytes;
use http_body_util::Full;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Response, StatusCode};

struct Page {
    path: &'static str,
    kind: &'static str,
    /// gzip 壓縮過的內容。
    data: &'static [u8],
}

#[cfg(feature = "web-page")]
macro_rules! page {
    ($path:literal, $file:literal, $kind:literal) => {
        Page { path: $path, kind: $kind, data: include_bytes!(concat!("../../../web/dist/", $file, ".gz")) }
    };
}

#[cfg(feature = "web-page")]
static PAGES: &[Page] = &[
    page!("/", "index.html", "text/html; charset=utf-8"),
    page!("/index.html", "index.html", "text/html; charset=utf-8"),
    page!("/start.js", "start.js", "text/javascript; charset=utf-8"),
    page!("/app.js", "app.js", "text/javascript; charset=utf-8"),
    page!("/app.wasm", "app.wasm", "application/wasm"),
    page!("/style.css", "style.css", "text/css; charset=utf-8"),
    page!("/icon.svg", "icon.svg", "image/svg+xml"),
];

#[cfg(not(feature = "web-page"))]
static PAGES: &[Page] = &[];

/// 有沒有內建網頁。
pub fn included() -> bool {
    !PAGES.is_empty()
}

impl Page {
    /// gzip 結尾的 CRC-32 與長度：內容變了就會不同。
    fn etag(&self) -> String {
        let end = &self.data[self.data.len().saturating_sub(8)..];
        let hex: String = end.iter().map(|b| format!("{b:02x}")).collect();
        format!("\"{hex}\"")
    }

    fn respond(&self, request: &HeaderMap) -> Response<Full<Bytes>> {
        let text = |name| request.get(name).and_then(|v: &HeaderValue| v.to_str().ok()).unwrap_or_default();
        let etag = self.etag();
        let mut response = Response::new(Full::default());
        let headers = response.headers_mut();
        headers.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
        if let Ok(etag) = HeaderValue::from_str(&etag) {
            headers.insert(header::ETAG, etag);
        }
        if text(header::IF_NONE_MATCH).split(',').any(|t| t.trim().trim_start_matches("W/") == etag) {
            *response.status_mut() = StatusCode::NOT_MODIFIED;
            return response;
        }
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(self.kind));
        if accepts_gzip(request) {
            headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
            *response.body_mut() = Full::new(Bytes::from_static(self.data));
        } else {
            let mut plain = Vec::new();
            // 自己編進來的內容，一定解得開。
            let _ = flate2::read::GzDecoder::new(self.data).read_to_end(&mut plain);
            *response.body_mut() = Full::new(plain.into());
        }
        response
    }
}

pub fn accepts_gzip(request: &HeaderMap) -> bool {
    let accepts = request.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).unwrap_or_default();
    accepts.split(',').any(|e| e.split(';').next().is_some_and(|e| e.trim().eq_ignore_ascii_case("gzip")))
}

pub fn find(path: &str, request: &HeaderMap) -> Option<Response<Full<Bytes>>> {
    PAGES.iter().find(|p| p.path == path).map(|p| p.respond(request))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Page {
        // `printf hi | gzip -n`
        let data = &[31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 203, 200, 4, 0, 172, 42, 147, 216, 2, 0, 0, 0];
        Page { path: "/a", kind: "text/plain", data }
    }

    #[tokio::test]
    async fn compressed_plain_or_unchanged() {
        use http_body_util::BodyExt;
        let ask = |name: header::HeaderName, value: &str| {
            page().respond(&HeaderMap::from_iter([(name, HeaderValue::from_str(value).unwrap())]))
        };
        let packed = ask(header::ACCEPT_ENCODING, "br, gzip;q=0.5");
        assert_eq!(packed.headers()[header::CONTENT_ENCODING], "gzip");
        let plain = ask(header::ACCEPT_ENCODING, "br");
        assert!(!plain.headers().contains_key(header::CONTENT_ENCODING));
        let etag = plain.headers()[header::ETAG].to_str().unwrap().to_string();
        assert_eq!(plain.into_body().collect().await.unwrap().to_bytes(), "hi");

        let same = ask(header::IF_NONE_MATCH, &format!("W/{etag}"));
        assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(ask(header::IF_NONE_MATCH, "\"other\"").status(), StatusCode::OK);
    }
}
