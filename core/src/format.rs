// qbt-rs — 數字與單位的顯示格式
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 規則來源：CLAUDE.md「視覺風格規則 §6 數字與單位」。
// 大小的小數位數與「不到真的完成不顯示 100%」的做法，對照 qBittorrent 的
// src/base/utils/misc.cpp（friendlyUnitPrecision）與 src/base/utils/string.cpp。

/// 無資料時顯示的字元（不可顯示 0 或空白）。
pub const NO_DATA: &str = "—";
/// 無限（例如剩餘時間無法估計、分享率無限大）。
pub const INFINITE: &str = "∞";
/// qBittorrent 以 100 天（8,640,000 秒）當作「無限」的剩餘時間。
pub const MAX_ETA_SECS: u64 = 8_640_000;

/// 單位制：二進位（KiB、MiB、GiB）或十進位（KB、MB、GB）。預設二進位。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UnitSystem {
    #[default]
    Binary,
    Decimal,
}

impl UnitSystem {
    fn base(self) -> f64 {
        match self {
            UnitSystem::Binary => 1024.0,
            UnitSystem::Decimal => 1000.0,
        }
    }

    fn names(self) -> &'static [&'static str; 7] {
        match self {
            UnitSystem::Binary => &["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"],
            UnitSystem::Decimal => &["B", "KB", "MB", "GB", "TB", "PB", "EB"],
        }
    }
}

/// 把位元組數換成 (數值, 單位索引)。
fn scale(bytes: u64, system: UnitSystem) -> (f64, usize) {
    let base = system.base();
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= base && unit < 6 {
        value /= base;
        unit += 1;
    }
    (value, unit)
}

/// 依小數位數四捨五入後若進位到下一個單位（例如 1023.96 KiB → 1024.0 KiB），就升一級。
fn normalize(
    mut value: f64,
    mut unit: usize,
    precision: usize,
    system: UnitSystem,
) -> (f64, usize) {
    let factor = 10f64.powi(precision as i32);
    if (value * factor).round() / factor >= system.base() && unit < 6 {
        value /= system.base();
        unit += 1;
    }
    (value, unit)
}

/// 大小的小數位數：B 0 位、KiB/MiB 1 位、GiB 2 位、TiB 以上 3 位（同 qBittorrent）。
fn size_precision(unit: usize) -> usize {
    match unit {
        0 => 0,
        1 | 2 => 1,
        3 => 2,
        _ => 3,
    }
}

/// 檔案或資料大小，例如 `1.46 GiB`；無資料顯示 `—`。
pub fn format_size(bytes: Option<u64>, system: UnitSystem) -> String {
    let Some(bytes) = bytes else {
        return NO_DATA.to_string();
    };
    let (value, unit) = scale(bytes, system);
    let (value, unit) = normalize(value, unit, size_precision(unit), system);
    let precision = size_precision(unit);
    format!("{value:.precision$} {}", system.names()[unit])
}

/// 速度，例如 `12.4 MiB/s`；0 顯示 `0 B/s`；無資料顯示 `—`。
pub fn format_speed(bytes_per_sec: Option<u64>, system: UnitSystem) -> String {
    let Some(bps) = bytes_per_sec else {
        return NO_DATA.to_string();
    };
    let (value, unit) = scale(bps, system);
    let precision = usize::from(unit > 0);
    let (value, unit) = normalize(value, unit, precision, system);
    let precision = usize::from(unit > 0);
    format!("{value:.precision$} {}/s", system.names()[unit])
}

/// 限速值：0 代表不限速，顯示 `∞`。
pub fn format_speed_limit(bytes_per_sec: u64, system: UnitSystem) -> String {
    if bytes_per_sec == 0 {
        INFINITE.to_string()
    } else {
        format_speed(Some(bytes_per_sec), system)
    }
}

/// 剩餘時間或經過時間：取最大的兩個單位（`2h 41m`、`3m 12s`）；
/// 無資料顯示 `—`，達到或超過 [`MAX_ETA_SECS`] 顯示 `∞`。
pub fn format_eta(seconds: Option<u64>) -> String {
    match seconds {
        None => NO_DATA.to_string(),
        Some(s) if s >= MAX_ETA_SECS => INFINITE.to_string(),
        Some(s) => format_duration(s),
    }
}

/// 很短的時間（微秒）：1 毫秒以上用毫秒，1 秒以上用秒，到小數一位。
pub fn format_micros(micros: u64) -> String {
    match micros {
        0..1_000 => format!("{micros} µs"),
        1_000..999_950 => format!("{:.1} ms", micros as f64 / 1e3),
        _ => format!("{:.1} s", micros as f64 / 1e6),
    }
}

/// 一段時間長度：取最大的兩個單位，不做「無限」判斷（做種時間、已啟用時間用）。
pub fn format_duration(seconds: u64) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const YEAR: u64 = 365 * DAY;

    if seconds < MINUTE {
        format!("{seconds}s")
    } else if seconds < HOUR {
        format!("{}m {}s", seconds / MINUTE, seconds % MINUTE)
    } else if seconds < DAY {
        format!("{}h {}m", seconds / HOUR, (seconds % HOUR) / MINUTE)
    } else if seconds < YEAR {
        format!("{}d {}h", seconds / DAY, (seconds % DAY) / HOUR)
    } else {
        format!("{}y {}d", seconds / YEAR, (seconds % YEAR) / DAY)
    }
}

/// 進度（0.0–1.0）轉成百分比，小數一位、無條件捨去：
/// 只有真的完成才會顯示 `100.0%`（99.99% 顯示 `99.9%`）。
pub fn format_progress(progress: f64) -> String {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if p >= 1.0 {
        return "100.0%".to_string();
    }
    // 加上極小值，避免 0.3 * 1000 = 299.99999999999994 這類浮點誤差被捨去成 29.9。
    let tenths = (p * 1000.0 + 1e-9).floor().min(999.0);
    format!("{:.1}%", tenths / 10.0)
}

/// 分享率：小數兩位；無資料顯示 `—`；無限大顯示 `∞`。
pub fn format_ratio(ratio: Option<f64>) -> String {
    match ratio {
        None => NO_DATA.to_string(),
        Some(r) if r.is_nan() => NO_DATA.to_string(),
        Some(r) if r.is_infinite() || r >= 9999.0 => INFINITE.to_string(),
        Some(r) => format!("{:.2}", r.max(0.0)),
    }
}

/// 日期時間（Unix 秒，UTC）轉成本地時間 `2026/11/17 14:05`；無資料顯示 `—`。
pub fn format_timestamp(unix_secs: Option<i64>) -> String {
    use chrono::{Local, TimeZone};
    match unix_secs.and_then(|s| Local.timestamp_opt(s, 0).single()) {
        Some(dt) => dt.format("%Y/%m/%d %H:%M").to_string(),
        None => NO_DATA.to_string(),
    }
}

/// 數量（種子數、下載者數等）：無資料顯示 `—`。
pub fn format_count(count: Option<u64>) -> String {
    match count {
        None => NO_DATA.to_string(),
        Some(n) => n.to_string(),
    }
}

/// 「已連線 (總數)」格式，例如 `12 (340)`，用於種子與下載者欄位。
pub fn format_connected_total(connected: u64, total: Option<u64>) -> String {
    match total {
        Some(t) => format!("{connected} ({t})"),
        None => connected.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use UnitSystem::{Binary, Decimal};

    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    const GIB: u64 = 1024 * MIB;
    const TIB: u64 = 1024 * GIB;

    #[test]
    fn short_times() {
        let shown: Vec<String> = [0, 999, 1_000, 12_400, 999_949, 999_950, 2_500_000]
            .map(format_micros)
            .into();
        assert_eq!(
            shown,
            ["0 µs", "999 µs", "1.0 ms", "12.4 ms", "999.9 ms", "1.0 s", "2.5 s"]
        );
    }

    #[test]
    fn size_binary() {
        assert_eq!(format_size(None, Binary), "—");
        assert_eq!(format_size(Some(0), Binary), "0 B");
        assert_eq!(format_size(Some(1023), Binary), "1023 B");
        assert_eq!(format_size(Some(KIB), Binary), "1.0 KiB");
        assert_eq!(format_size(Some(1536), Binary), "1.5 KiB");
        assert_eq!(format_size(Some(700 * MIB), Binary), "700.0 MiB");
        assert_eq!(format_size(Some(GIB + GIB / 2), Binary), "1.50 GiB");
        assert_eq!(format_size(Some(3 * TIB), Binary), "3.000 TiB");
    }

    #[test]
    fn size_decimal() {
        assert_eq!(format_size(Some(999), Decimal), "999 B");
        assert_eq!(format_size(Some(1000), Decimal), "1.0 KB");
        assert_eq!(format_size(Some(1_500_000), Decimal), "1.5 MB");
        assert_eq!(format_size(Some(2_500_000_000), Decimal), "2.50 GB");
    }

    #[test]
    fn size_rounding_promotes_unit() {
        // 1023.96 KiB 四捨五入成 1024.0 KiB 時，要升級成 1.0 MiB。
        assert_eq!(format_size(Some(MIB - 40), Binary), "1.0 MiB");
        assert_eq!(format_size(Some(999_960), Decimal), "1.0 MB");
    }

    #[test]
    fn speed() {
        assert_eq!(format_speed(None, Binary), "—");
        assert_eq!(format_speed(Some(0), Binary), "0 B/s");
        assert_eq!(format_speed(Some(512), Binary), "512 B/s");
        assert_eq!(format_speed(Some(13_002_342), Binary), "12.4 MiB/s");
        assert_eq!(format_speed(Some(2 * GIB), Binary), "2.0 GiB/s");
        assert_eq!(format_speed(Some(12_400_000), Decimal), "12.4 MB/s");
        assert_eq!(format_speed(Some(MIB - 1), Binary), "1.0 MiB/s");
    }

    #[test]
    fn speed_limit() {
        assert_eq!(format_speed_limit(0, Binary), "∞");
        assert_eq!(format_speed_limit(100 * KIB, Binary), "100.0 KiB/s");
    }

    #[test]
    fn eta() {
        assert_eq!(format_eta(None), "—");
        assert_eq!(format_eta(Some(MAX_ETA_SECS)), "∞");
        assert_eq!(format_eta(Some(u64::MAX)), "∞");
        assert_eq!(format_eta(Some(0)), "0s");
        assert_eq!(format_eta(Some(45)), "45s");
        assert_eq!(format_eta(Some(192)), "3m 12s");
        assert_eq!(format_eta(Some(2 * 3600 + 41 * 60 + 5)), "2h 41m");
        assert_eq!(format_eta(Some(3600)), "1h 0m");
        assert_eq!(format_eta(Some(86_400 + 3 * 3600 + 59)), "1d 3h");
    }

    #[test]
    fn duration_years() {
        assert_eq!(format_duration(400 * 86_400), "1y 35d");
    }

    #[test]
    fn progress() {
        assert_eq!(format_progress(0.0), "0.0%");
        assert_eq!(format_progress(0.3), "30.0%");
        assert_eq!(format_progress(0.4537), "45.3%");
        assert_eq!(format_progress(0.9999), "99.9%");
        assert_eq!(format_progress(1.0), "100.0%");
        assert_eq!(format_progress(1.5), "100.0%");
        assert_eq!(format_progress(-0.2), "0.0%");
        assert_eq!(format_progress(f64::NAN), "0.0%");
    }

    #[test]
    fn ratio() {
        assert_eq!(format_ratio(None), "—");
        assert_eq!(format_ratio(Some(f64::NAN)), "—");
        assert_eq!(format_ratio(Some(f64::INFINITY)), "∞");
        assert_eq!(format_ratio(Some(0.0)), "0.00");
        assert_eq!(format_ratio(Some(1.2345)), "1.23");
    }

    #[test]
    fn timestamp() {
        assert_eq!(format_timestamp(None), "—");
        // 實際內容跟本機時區有關，只檢查格式：`YYYY/MM/DD HH:MM`。
        let s = format_timestamp(Some(1_795_000_000));
        assert_eq!(s.chars().count(), 16, "{s}");
        assert_eq!(s.chars().filter(|c| *c == '/').count(), 2);
        assert!(s.contains(':'));
    }

    #[test]
    fn counts() {
        assert_eq!(format_count(None), "—");
        assert_eq!(format_count(Some(7)), "7");
        assert_eq!(format_connected_total(12, Some(340)), "12 (340)");
        assert_eq!(format_connected_total(3, None), "3");
    }
}
