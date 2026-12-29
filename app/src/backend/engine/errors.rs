// qbt-rs — librqbit 後端：把引擎的錯誤換成「發生什麼事＋怎麼處理」
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// .torrent 檔超過大小上限（qBittorrent `DownloadHandlerImpl`：「檔案大小超過下載上限」）。
pub(super) fn torrent_too_large(len: Option<u64>, limit: u64) -> BackendError {
    let mib = |b: u64| format!("{:.1} MiB", b as f64 / (1024.0 * 1024.0));
    let what = match len {
        Some(len) => format!(".torrent 檔太大（{}），超過上限 {}", mib(len), mib(limit)),
        None => format!(".torrent 檔超過大小上限 {}", mib(limit)),
    };
    BackendError::new(what, "確定檔案沒問題的話，請到「設定 → 進階」調高「.torrent 檔大小上限」")
}

/// 引擎的錯誤是 fork 在下載 .torrent 時發現超過大小上限。
pub(super) fn is_torrent_too_large(detail: &str) -> bool {
    detail.contains("over the size limit")
}

/// 新增 torrent 失敗時，BitTorrent v2（BEP 52）特有的原因。
/// - 只有 btmh（v2）雜湊值的磁力連結：librqbit 需要 v1 雜湊值才能找 peer；
/// - 純 v2 torrent 缺少 piece layers（或不正確）：沒辦法驗證下載的資料。fork 不會向 peer 要
///   這些雜湊值（BEP 52 的 hash request），所以純 v2 的磁力連結也會走到這裡。
pub(super) fn v2_add_error(detail: &str) -> Option<BackendError> {
    if detail.contains("didn't contain a BTv1 infohash") {
        Some(BackendError::new(
            "這個磁力連結只有 BitTorrent v2 的雜湊值，目前還不支援",
            "請改用 .torrent 檔，或含有 v1 雜湊值（btih）的磁力連結",
        ))
    } else if detail.contains(librqbit::V2_PIECE_LAYERS_MISSING) {
        Some(BackendError::new(
            "這個 BitTorrent v2 torrent 缺少分塊雜湊值（piece layers），沒辦法驗證下載的資料",
            "請改用完整的 .torrent 檔；純 v2 的磁力連結目前還不支援",
        ))
    } else {
        None
    }
    .map(|e| e.with_detail(detail.to_string()))
}

/// librqbit 刪除 torrent 時會先把狀態取出（`take()`），這一瞬間讀狀態會得到「broken None state」。
/// torrent 下一次輪詢就不見了，不是真的錯誤：不記錄、也不在列表上顯示成錯誤。
pub(super) fn is_transient_engine_error(raw: &str) -> bool {
    raw.contains("broken \"None\" state")
}

/// 引擎的錯誤字串轉成「發生什麼事＋怎麼處理」（CLAUDE.md §8）；原始字串只寫進記錄。
pub(super) fn friendly_engine_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("no space") || lower.contains("disk full") {
        "磁碟空間不足，請清出空間後按「開始」".into()
    } else if lower.contains("permission denied") || lower.contains("access is denied") {
        "沒有寫入下載資料夾的權限，請檢查資料夾權限後按「開始」".into()
    } else if lower.contains("no such file") || lower.contains("not found") || lower.contains("cannot find") {
        "找不到下載的檔案，可能被移動或刪除了，請確認儲存路徑".into()
    } else {
        "下載時發生錯誤，請按「開始」重試；如果一再發生，請查看終端機的記錄".into()
    }
}

/// fork 回報的 web seed 錯誤（英文）轉成「發生什麼事＋怎麼處理」（CLAUDE.md §8）。
/// fork 在失敗後 30 秒（或伺服器 Retry-After 指定的時間）自動重試。
pub(super) fn friendly_web_seed_error(raw: &str) -> String {
    let lower = raw.to_lowercase();
    let status = lower.strip_prefix("http ").and_then(|rest| rest.get(..3)).and_then(|code| code.parse::<u16>().ok());
    match status {
        Some(404) | Some(410) => {
            return "伺服器上找不到這個檔案（HTTP 404），稍後會重試；如果一直這樣，這個來源可能已經失效".into()
        }
        Some(401) | Some(403) => {
            return format!(
                "伺服器拒絕下載（HTTP {}），稍後會重試；這個來源可能需要登入或已經不開放",
                status.unwrap_or(403)
            )
        }
        Some(code) if code >= 500 => return format!("伺服器暫時無法使用（HTTP {code}），稍後會自動重試"),
        Some(code) => return format!("伺服器回應錯誤（HTTP {code}），稍後會自動重試"),
        None => {}
    }
    if lower.contains("range requests") {
        "這個伺服器不支援分段下載，沒辦法當成 HTTP 來源；請改用其他來源".into()
    } else if lower.contains("bogus") || lower.contains("checksum") || lower.contains("hash") {
        "從這個來源下載的資料和 torrent 不符，稍後會重試；伺服器上的檔案可能不是同一個版本".into()
    } else if lower.contains("in time") || lower.contains("stopped sending") {
        "伺服器沒有回應，稍後會自動重試".into()
    } else if lower.contains("request failed") || lower.contains("download failed") {
        "連不上這個伺服器，稍後會自動重試；請確認網路連線".into()
    } else if lower.contains("url") {
        "有檔案的名稱沒辦法轉成網址，這個來源無法使用".into()
    } else {
        "從這個來源下載時發生錯誤，稍後會自動重試".into()
    }
}

pub(super) fn not_ready() -> BackendError {
    BackendError::new("BT 引擎還在啟動中", "請稍等幾秒再試一次")
}

pub(super) fn folder_hint() -> &'static str {
    if cfg!(windows) {
        "請輸入像「D:\\下載」這樣的路徑"
    } else {
        "請輸入像「/home/使用者/下載」這樣、以 / 開頭的路徑"
    }
}

pub(super) fn external_program_error(detail: String) -> BackendError {
    BackendError::new("無法執行設定裡的外部程式", "請確認程式路徑正確、可以執行（設定 → 下載 → 執行外部程式）")
        .with_detail(detail)
}
