// qbt-rs — 網頁介面：請桌面程式做事
// SPDX-License-Identifier: GPL-3.0-or-later
//
// RSS、搜尋與它們的設定由桌面程式（`App`）保管，只有它的執行緒能改。網頁的要求包成一個工作送過去，做完把結果
// 送回來；送出要求的是處理網頁的執行緒，可以等。

use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hyper::StatusCode;
use iced::Task;

use super::api::{ApiError, Call};
use super::Event;
use crate::app::{App, Message};

/// 畫面正在忙時最多等多久。
const WAIT: Duration = Duration::from_secs(10);

type Work = Box<dyn FnOnce(&mut App) -> Task<Message> + Send>;

/// 一個工作；只會做一次。
#[derive(Clone)]
pub struct Job(Arc<Mutex<Option<Work>>>);

impl Job {
    pub fn run(self, app: &mut App) -> Task<Message> {
        let work = self.0.lock().ok().and_then(|mut w| w.take());
        work.map_or_else(Task::none, |work| work(app))
    }
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Job")
    }
}

impl PartialEq for Job {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Job {}

impl Call<'_> {
    /// 在桌面程式的執行緒上做 `work`，並等它的結果；`work` 另外回傳之後要在背景做的事（例如抓 feed）。
    pub fn on_desktop<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut App) -> (T, Task<Message>) + Send + 'static,
    ) -> Result<T, ApiError> {
        let busy = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "qbt-rs 正在忙，請稍後再試");
        let (sender, answer) = sync_channel(1);
        let work: Work = Box::new(move |app| {
            let (result, task) = work(app);
            let _ = sender.send(result);
            task
        });
        let job = Job(Arc::new(Mutex::new(Some(work))));
        self.context.events.send(Event::Job(job)).map_err(|_| busy())?;
        answer.recv_timeout(WAIT).map_err(|_| busy())
    }
}
