// qbt-rs — 每秒的更新；沒有動靜時少做幾次
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 每次更新都要重建整個畫面，閒置時這是最大的負擔。所以引擎說沒有動靜、畫面上也沒有要逐秒更新的東西時，
// 隔 `QUIET_FOR` 才更新一次；一有動靜，下一秒就恢復。

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use iced::futures::{stream, Stream, StreamExt};
use iced::Subscription;

use super::{App, Message, Page};
use crate::backend::TorrentBackend;

const SECOND: Duration = Duration::from_secs(1);
/// 沒有動靜時，狀態列（DHT 節點數、可用空間）、RSS 的排程等最多晚這麼久更新。
const QUIET_FOR: u32 = 5;

struct Ticks {
    backend: Arc<dyn TorrentBackend>,
    every_second: bool,
}

/// 用來判斷是不是同一個訂閱；後端不會換。
impl Hash for Ticks {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.every_second.hash(state);
    }
}

fn stream(ticks: &Ticks) -> impl Stream<Item = Message> {
    let backend = Arc::clone(&ticks.backend);
    updates(ticks.every_second, move || backend.is_quiet()).map(|()| Message::Tick)
}

fn updates(every_second: bool, is_quiet: impl Fn() -> bool) -> impl Stream<Item = ()> {
    let mut timer = tokio::time::interval_at(tokio::time::Instant::now() + SECOND, SECOND);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    stream::unfold((timer, is_quiet), move |(mut timer, is_quiet)| async move {
        let mut seconds = 0;
        loop {
            timer.tick().await;
            seconds += 1;
            if every_second || seconds >= QUIET_FOR || !is_quiet() {
                return Some(((), (timer, is_quiet)));
            }
        }
    })
}

impl App {
    pub(super) fn ticks(&self) -> Subscription<Message> {
        let data = Ticks { backend: Arc::clone(&self.backend), every_second: self.needs_every_second() };
        Subscription::run_with(data, stream)
    }

    /// 畫面上有就算引擎沒有動靜也會逐秒改變的東西：速度圖、選取的 torrent 的時間、倒數的對話框、
    /// 執行紀錄。
    fn needs_every_second(&self) -> bool {
        self.dialog.is_some()
            || self.page != Page::Transfers
            || (self.settings.show_details && (self.active_tab == super::DetailTab::Speed || self.current().is_some()))
    }

    /// 距離上次更新幾秒。
    pub(super) fn seconds_since_tick(&mut self) -> u32 {
        let now = std::time::Instant::now();
        let elapsed = self.last_tick.replace(now).map_or(SECOND, |last| now - last);
        (elapsed.as_secs_f64().round() as u32).clamp(1, QUIET_FOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[tokio::test]
    async fn quiet_seconds_are_skipped() {
        tokio::time::pause();
        let quiet = AtomicBool::new(true);
        let is_quiet = || quiet.load(Ordering::Relaxed);
        let start = tokio::time::Instant::now();
        let mut ticks = Box::pin(updates(false, is_quiet));
        ticks.next().await;
        assert_eq!(start.elapsed().as_secs(), 5);
        // 有動靜：下一秒。
        quiet.store(false, Ordering::Relaxed);
        ticks.next().await;
        assert_eq!(start.elapsed().as_secs(), 6);
        quiet.store(true, Ordering::Relaxed);
        ticks.next().await;
        assert_eq!(start.elapsed().as_secs(), 11);

        let start = tokio::time::Instant::now();
        Box::pin(updates(true, is_quiet)).next().await;
        assert_eq!(start.elapsed().as_secs(), 1);
    }
}
