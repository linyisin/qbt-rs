// qbt-rs — 解析 peer 的國家／地區（IP 地理位置資料庫）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent 的 src/base/net/geoipmanager.{h,cpp}（Copyright (C) 2015 Vladimir Golovnev，GPLv2+）：
//   - 設定「解析 peer 的國家」（`Preferences/Connection/ResolvePeerCountries`，預設關閉）。
//   - 開啟時讀資料資料夾的 GeoDB/dbip-country-lite.mmdb；沒有檔案或已經過期就下載
//     https://download.db-ip.com/free/dbip-country-lite-<年>-<月>.mmdb.gz（DB-IP 每月更新），
//     解壓縮、載入，比現有的新才換掉並存檔。
//   - 過期的判斷照原版 `manageDatabaseUpdate`。
// 資料庫是 DB-IP 的 IP to Country Lite，授權 CC BY 4.0，「關於」對話框要標示出處（同原版）。

pub mod countries;
pub mod database;

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Datelike, Utc};

pub use countries::country_name;
pub use database::GeoIpDatabase;

/// 資料庫放在資料資料夾的哪裡（同原版 GEODB_FOLDER／GEODB_FILENAME）。
const FOLDER: &str = "GeoDB";
const FILENAME: &str = "dbip-country-lite.mmdb";
/// 記住「解析 peer 的國家」設定的檔案（放在資料資料夾，同「顯示搜尋分頁」的作法）。
const SETTING_FILE: &str = "resolve_peer_countries.txt";
/// 下載的壓縮檔大小上限（解壓縮後的上限是 `database::MAX_FILE_SIZE`）。
const MAX_DOWNLOAD_SIZE: usize = 32 * 1024 * 1024;

pub fn database_path(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER).join(FILENAME)
}

/// 讀「解析 peer 的國家」設定；沒存過是關閉（同 qBittorrent 預設）。
pub fn load_setting(data_dir: &Path) -> bool {
    std::fs::read_to_string(data_dir.join(SETTING_FILE)).is_ok_and(|t| t.trim() == "true")
}

pub fn save_setting(data_dir: &Path, enabled: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(data_dir.join(SETTING_FILE), enabled.to_string())
}

/// 讀資料庫檔案（同原版 `GeoIPManager::loadDatabase`）。
pub fn load_file(path: &Path) -> Result<GeoIpDatabase, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    file.take(database::MAX_FILE_SIZE as u64 + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    GeoIpDatabase::load(data).map_err(|e| e.0)
}

/// 資料庫需要更新嗎（照原版 `manageDatabaseUpdate` 的 `expired`：建置時間的年或月比今天早，
/// 而且今天不是 1 號；1 號當天 DB-IP 可能還沒放出新的一期）。
pub fn expired(build_epoch: u64, now: DateTime<Utc>) -> bool {
    let Some(built) = DateTime::<Utc>::from_timestamp(build_epoch.min(i64::MAX as u64) as i64, 0) else {
        return true;
    };
    let (built, today) = (built.date_naive(), now.date_naive());
    (built.year() < today.year() && today.day() > 1) || (built.month() < today.month() && today.day() > 1)
}

/// 這個月的下載網址（同原版 DATABASE_URL，年月用 UTC）。
pub fn download_url(now: DateTime<Utc>) -> String {
    format!("https://download.db-ip.com/free/dbip-country-lite-{}.mmdb.gz", now.format("%Y-%m"))
}

/// 解壓縮 gzip（限制解壓縮後的大小，避免壓縮炸彈）。
pub fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(database::MAX_FILE_SIZE as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() > database::MAX_FILE_SIZE {
        return Err("解壓縮後超過 64 MiB".into());
    }
    Ok(out)
}

/// 下載失敗的說明（「發生什麼事＋怎麼處理」；原始錯誤放在 detail）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateError {
    pub message: String,
    pub detail: String,
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("qbt-rs/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(120))
            .build()
            .unwrap_or_default()
    })
}

/// 下載並換上新的資料庫（同原版 `downloadDatabaseFile`＋`downloadFinished`）。
/// 比 `current_epoch` 新才存檔並回傳；沒有比較新時回傳 `None`。
pub async fn update(data_dir: PathBuf, current_epoch: Option<u64>) -> Result<Option<Arc<GeoIpDatabase>>, UpdateError> {
    let fail = |message: &str, detail: String| UpdateError { message: message.to_string(), detail };
    let url = download_url(Utc::now());
    let response = client()
        .get(&url)
        .send()
        .await
        .map_err(|e| fail("無法下載 IP 地理位置資料庫，請確認網路連線；下次啟動時會再試一次", e.to_string()))?;
    if !response.status().is_success() {
        return Err(fail(
            "DB-IP 網站沒有提供這個月的 IP 地理位置資料庫，下次啟動時會再試一次",
            format!("{url}: {}", response.status()),
        ));
    }
    if response.content_length().is_some_and(|len| len as usize > MAX_DOWNLOAD_SIZE) {
        return Err(fail("下載的 IP 地理位置資料庫大小不對，已經略過", url));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|e| fail("IP 地理位置資料庫下載到一半中斷了，下次啟動時會再試一次", e.to_string()))?;
    if bytes.len() > MAX_DOWNLOAD_SIZE {
        return Err(fail("下載的 IP 地理位置資料庫大小不對，已經略過", url));
    }
    // 解壓縮、解析、存檔都是 CPU／磁碟工作，不佔 iced 的執行緒。
    tokio::task::spawn_blocking(move || install(&data_dir, &bytes, current_epoch))
        .await
        .map_err(|e| fail("無法處理下載的 IP 地理位置資料庫", e.to_string()))?
}

/// 解壓縮、載入，比現有的新就存成 GeoDB/dbip-country-lite.mmdb（先寫暫存檔再改名）。
fn install(data_dir: &Path, gz: &[u8], current_epoch: Option<u64>) -> Result<Option<Arc<GeoIpDatabase>>, UpdateError> {
    let fail = |message: &str, detail: String| UpdateError { message: message.to_string(), detail };
    let data = gunzip(gz).map_err(|e| fail("無法解壓縮下載的 IP 地理位置資料庫，已經略過", e))?;
    let db = GeoIpDatabase::load(data.clone()).map_err(|e| fail("下載的 IP 地理位置資料庫無法使用，已經略過", e.0))?;
    if current_epoch.is_some_and(|epoch| db.build_epoch <= epoch) {
        return Ok(None);
    }
    let path = database_path(data_dir);
    let save = || -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("mmdb.part");
        std::fs::write(&tmp, &data)?;
        std::fs::rename(&tmp, &path)
    };
    if let Err(e) = save() {
        // 同原版：存不了檔也照樣用新的資料庫，只是下次啟動要重新下載。
        eprintln!("無法儲存 IP 地理位置資料庫（{}）：{e}", path.display());
    }
    Ok(Some(Arc::new(db)))
}

#[cfg(test)]
mod tests {
    use super::database::writer::{build, v4};
    use super::*;
    use chrono::TimeZone;

    fn at(y: i32, m: u32, d: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap()
    }

    fn epoch(y: i32, m: u32, d: u32) -> u64 {
        at(y, m, d).timestamp() as u64
    }

    #[test]
    fn expiry_follows_qbittorrent() {
        // 同一個月：不用更新。
        assert!(!expired(epoch(2026, 11, 1), at(2026, 11, 22)));
        // 上個月的：2 號以後才更新，1 號當天不更新。
        assert!(expired(epoch(2026, 10, 3), at(2026, 11, 2)));
        assert!(!expired(epoch(2026, 10, 3), at(2026, 11, 1)));
        // 跨年。
        assert!(expired(epoch(2025, 12, 1), at(2026, 1, 5)));
        assert!(!expired(epoch(2025, 12, 1), at(2026, 1, 1)));
    }

    #[test]
    fn url_uses_year_and_month() {
        assert_eq!(download_url(at(2026, 3, 9)), "https://download.db-ip.com/free/dbip-country-lite-2026-03.mmdb.gz");
    }

    #[test]
    fn install_keeps_the_newer_database() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("qbt-rs-geoip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let gz = |epoch: u64| {
            let raw = build(&[(v4([61, 216, 0, 0]), 112, "TW")], 24, epoch);
            let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(&raw).unwrap();
            enc.finish().unwrap()
        };
        let first = install(&dir, &gz(100), None).unwrap().expect("第一次一定採用");
        assert_eq!(first.lookup("61.216.1.1".parse().unwrap()).as_deref(), Some("TW"));
        let saved = load_file(&database_path(&dir)).unwrap();
        assert_eq!(saved.build_epoch, 100);
        // 沒有比較新：不採用、不覆蓋。
        assert!(install(&dir, &gz(100), Some(100)).unwrap().is_none());
        assert!(install(&dir, &gz(200), Some(100)).unwrap().is_some());
        assert_eq!(load_file(&database_path(&dir)).unwrap().build_epoch, 200);
        // 壞掉的下載不影響現有的檔案。
        assert!(install(&dir, b"not gzip", Some(200)).is_err());
        assert_eq!(load_file(&database_path(&dir)).unwrap().build_epoch, 200);
        // 設定的保存。
        assert!(!load_setting(&dir));
        save_setting(&dir, true).unwrap();
        assert!(load_setting(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 用真的 DB-IP 資料庫測（要先下載）：
    /// `QBT_GEOIP_GZ=/路徑/dbip-country-lite-年-月.mmdb.gz cargo test real_dbip -- --ignored`
    #[test]
    #[ignore = "需要下載的 DB-IP 資料庫，用 QBT_GEOIP_GZ 指定"]
    fn real_dbip_database() {
        let Ok(path) = std::env::var("QBT_GEOIP_GZ") else { panic!("請用 QBT_GEOIP_GZ 指定 .mmdb.gz") };
        let gz = std::fs::read(&path).unwrap();
        let dir = std::env::temp_dir().join(format!("qbt-rs-real-geoip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = install(&dir, &gz, None).unwrap().expect("載入");
        println!("type={} build_epoch={}", db.database_type, db.build_epoch);
        assert_eq!(db.database_type, "DBIP-Country-Lite");
        let look = |ip: &str| db.lookup(ip.parse().unwrap());
        for ip in ["8.8.8.8", "168.95.1.1", "202.12.27.33", "2001:4860:4860::8888", "1.1.1.1", "192.168.1.1", "::ffff:168.95.1.1"] {
            println!("{ip} → {:?} {:?}", look(ip), look(ip).as_deref().and_then(country_name));
        }
        // Google 的公共 DNS 在美國；中華電信 HiNet 的 DNS 在台灣；M 根伺服器（WIDE）在日本。
        // （Google 的 IPv6 DNS 2001:4860:4860::8888 是 anycast，DB-IP 2026-11 版標成 CA，用另外寫的
        // Python 讀取器查也一樣，所以不拿來比。）
        assert_eq!(look("8.8.8.8").as_deref(), Some("US"));
        assert_eq!(look("2001:b000:168::1").as_deref(), Some("TW"));
        assert_eq!(look("168.95.1.1").as_deref(), Some("TW"));
        assert_eq!(look("::ffff:168.95.1.1").as_deref(), Some("TW"));
        assert_eq!(look("202.12.27.33").as_deref(), Some("JP"));
        assert_eq!(look("192.168.1.1"), None, "私人網段沒有國家");
        // 每個查到的代碼都要有中文名稱。
        let mut unknown = std::collections::BTreeSet::new();
        for a in (1u8..=223).step_by(3) {
            for b in (0u8..=255).step_by(17) {
                if let Some(code) = look(&format!("{a}.{b}.1.1")) {
                    if country_name(&code).is_none() {
                        unknown.insert(code);
                    }
                }
            }
        }
        println!("沒有中文名稱的代碼：{unknown:?}");
        // 存下來的檔案下次啟動讀得到。
        let saved = load_file(&database_path(&dir)).unwrap();
        assert_eq!(saved.build_epoch, db.build_epoch);
        assert!(!expired(db.build_epoch, Utc::now()), "這個月的資料庫不用更新");
        let started = std::time::Instant::now();
        for i in 0..100_000u32 {
            let _ = db.lookup(std::net::IpAddr::V4(std::net::Ipv4Addr::from(i.wrapping_mul(2_654_435_761))));
        }
        println!("10 萬次查詢：{:?}", started.elapsed());
        // 交叉比對用：把一批位址的查詢結果寫到 QBT_GEOIP_DUMP。
        if let Ok(out) = std::env::var("QBT_GEOIP_DUMP") {
            let mut lines = String::new();
            let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
            for i in 0..2000 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let ip: std::net::IpAddr = if i % 2 == 0 {
                    std::net::Ipv4Addr::from(x as u32).into()
                } else {
                    // 2000::/3 的全球單播位址。
                    std::net::Ipv6Addr::from(((x as u128) << 64 | u128::from(x.rotate_left(29))) >> 3 | (1u128 << 125)).into()
                };
                lines.push_str(&format!("{ip} {}\n", db.lookup(ip).unwrap_or_else(|| "-".into())));
            }
            std::fs::write(out, lines).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 真的從 DB-IP 下載（要連網）：`cargo test real_download -- --ignored`
    #[test]
    #[ignore = "會從 download.db-ip.com 下載約 4 MiB"]
    fn real_download() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-dl-geoip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let db = rt.block_on(update(dir.clone(), None)).unwrap().expect("第一次一定採用");
        assert_eq!(db.lookup("168.95.1.1".parse().unwrap()).as_deref(), Some("TW"));
        assert!(database_path(&dir).exists());
        // 同一期再下載一次：沒有比較新，不換。
        assert!(rt.block_on(update(dir.clone(), Some(db.build_epoch))).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gunzip_limits_size() {
        use std::io::Write;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..65 {
            enc.write_all(&zeros).unwrap();
        }
        let bomb = enc.finish().unwrap();
        assert!(bomb.len() < 1024 * 1024);
        assert!(gunzip(&bomb).is_err());
    }
}
