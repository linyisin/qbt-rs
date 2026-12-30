// qbt-rs — 傳輸速率的平滑（照 libtorrent 的算法）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 為什麼不用 librqbit 自己算的速率：
//   librqbit 每 100 毫秒取一次單一 torrent 的速率樣本，但 `SpeedEstimator` 只保留 5 筆
//   （它是照「每秒一筆」設計的，參數就叫 window_seconds），結果等於只平均最近 0.5 秒，
//   顯示出來的數字忽高忽低。
//
// libtorrent（qBittorrent 用的引擎）的做法，src/stat.cpp `stat_channel::second_tick`（commit a53f32a8）：
//   每秒取一次「這一秒傳了多少」，再做指數移動平均：平均 = 平均 × 4/5 + 這一秒 × 1/5，從 0 開始。
//   時間常數約 5 秒。這裡照做，樣本來源是 librqbit 的累計位元組數（payload），自己相減。

use std::time::{Duration, Instant};

/// 兩次取樣至少要隔這麼久才算一秒（命令觸發的額外輪詢不要多算一次）。
const MIN_TICK: Duration = Duration::from_millis(900);

/// 一個方向（下載或上傳）的平均速率。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RateAverager {
    /// 上次取樣時的累計位元組數與時間。
    last: Option<(u64, Instant)>,
    /// 目前的平均（bytes/s）。
    average: f64,
}

impl RateAverager {
    /// 傳入目前的累計位元組數。距離上次不到約一秒時忽略。
    pub fn sample(&mut self, total_bytes: u64, now: Instant) {
        let Some((previous, at)) = self.last else {
            self.last = Some((total_bytes, now));
            return;
        };
        let elapsed = now.saturating_duration_since(at);
        if elapsed < MIN_TICK {
            return;
        }
        // 累計值變小表示引擎重新建立了執行狀態（例如停止再開始），計數從 0 重來。
        let delta = if total_bytes >= previous { total_bytes - previous } else { total_bytes };
        let rate = delta as f64 / elapsed.as_secs_f64();
        self.average = self.average * 4.0 / 5.0 + rate / 5.0;
        self.last = Some((total_bytes, now));
    }

    /// 到 `at` 為止都沒有傳輸（所以沒有取樣），從那時候開始算下一次。
    fn idle_until(&mut self, at: Instant) {
        if let Some((_, last)) = &mut self.last {
            *last = at.max(*last);
        }
    }

    /// 停止傳輸（暫停、佇列中、錯誤）時歸零，同 qBittorrent 顯示 0。
    pub fn reset(&mut self) {
        *self = RateAverager::default();
    }

    /// 平均速率（bytes/s）。小於 1 B/s 的尾數當作 0。
    pub fn rate(&self) -> u64 {
        if self.average < 1.0 {
            0
        } else {
            self.average.round() as u64
        }
    }
}

/// 下載與上傳兩個方向。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    pub download: RateAverager,
    pub upload: RateAverager,
}

impl Rates {
    pub fn sample(&mut self, downloaded: u64, uploaded: u64, now: Instant) {
        self.download.sample(downloaded, now);
        self.upload.sample(uploaded, now);
    }

    /// 平均是 0 的時候可以不取樣；再取樣之前先說明到什麼時候為止都沒有傳輸，否則會平均到整段時間。
    pub fn idle_until(&mut self, at: Instant) {
        self.download.idle_until(at);
        self.upload.idle_until(at);
    }

    pub fn reset(&mut self) {
        self.download.reset();
        self.upload.reset();
    }

    /// (下載, 上傳) bytes/s。
    pub fn get(&self) -> (u64, u64) {
        (self.download.rate(), self.upload.rate())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEC: Duration = Duration::from_secs(1);

    #[test]
    fn follows_libtorrent_moving_average() {
        let t0 = Instant::now();
        let mut r = RateAverager::default();
        r.sample(0, t0);
        assert_eq!(r.rate(), 0, "第一筆只是基準");
        // 穩定 1000 B/s：第一秒平均 200、第二秒 360……（平均 × 4/5 + 1000 / 5）。
        r.sample(1000, t0 + SEC);
        assert_eq!(r.rate(), 200);
        r.sample(2000, t0 + SEC * 2);
        assert_eq!(r.rate(), 360);
        for i in 3..=30 {
            r.sample(1000 * i, t0 + SEC * i as u32);
        }
        assert!((990..=1000).contains(&r.rate()), "收斂到實際速率：{}", r.rate());
    }

    #[test]
    fn bursts_are_smoothed() {
        // 一秒 5000、一秒 0 交替（平均 2500）：0.5 秒窗口會在 0 和 5000 之間跳，這裡只在 2500 附近小幅擺動。
        let t0 = Instant::now();
        let mut r = RateAverager::default();
        let mut total = 0;
        r.sample(total, t0);
        let mut seen = Vec::new();
        for i in 1..=60u32 {
            total += if i % 2 == 1 { 5000 } else { 0 };
            r.sample(total, t0 + SEC * i);
            if i > 30 {
                seen.push(r.rate());
            }
        }
        let (min, max) = (*seen.iter().min().unwrap(), *seen.iter().max().unwrap());
        assert!(min >= 1700 && max <= 3300, "擺動範圍 {min}–{max}");
    }

    #[test]
    fn extra_polls_and_counter_resets() {
        let t0 = Instant::now();
        let mut r = RateAverager::default();
        r.sample(0, t0);
        r.sample(1000, t0 + SEC);
        let after_one = r.rate();
        // 不到一秒的額外輪詢不算。
        r.sample(1500, t0 + SEC + Duration::from_millis(300));
        assert_eq!(r.rate(), after_one);
        // 計數歸零（停止再開始）：用新的累計值，不會出現負數或天文數字。
        r.sample(800, t0 + SEC * 2);
        assert!(r.rate() > 0 && r.rate() < 1000);
        r.reset();
        assert_eq!(r.rate(), 0);
    }

    #[test]
    fn tiny_remainders_become_zero() {
        let t0 = Instant::now();
        let mut r = RateAverager::default();
        r.sample(0, t0);
        r.sample(10, t0 + SEC);
        for i in 2..40u32 {
            r.sample(10, t0 + SEC * i);
        }
        assert_eq!(r.rate(), 0, "停止傳輸後逐漸降到 0");
    }
}
