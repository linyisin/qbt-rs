// qbt-rs — 從其他程式拖東西進視窗
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent `TransferListWidget::dropEvent` 與 `TorrentCreatorDialog::dropEvent`：
//   - 有 .torrent 檔、磁力連結或網址：全部加入（照設定顯示新增對話框），其他的不理。
//   - 都不是：用第一個開啟「製作 torrent」。
//   - 「製作 torrent」開著時：第一個當作來源。
//
// Windows、macOS、X11 由 winit 通知：一個檔案一個事件；連結與文字也是同一種事件，「路徑」就是內容
// （vendor/winit 的修改）。Wayland 見 drop_wayland.rs。

use std::path::PathBuf;
use std::time::Duration;

use iced::Task;

use super::dialogs::{is_link_source, is_torrent_path};
use super::{App, CreatorMessage, Dialog, Message};

/// 多個檔案是一個接一個通知的，等這麼久沒有新的才處理。
const COLLECT_FOR: Duration = Duration::from_millis(50);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropEvent {
    /// 拖到視窗上了。
    Hovered,
    /// 離開視窗，或取消了。
    Left,
    /// 放開了：檔案的路徑或連結。
    Dropped(Vec<String>),
    /// 放開了一個檔案，可能還有別的；不是完整路徑的是連結或一段文字。
    DroppedFile(PathBuf),
    /// 放開了，但讀不到內容。
    Failed,
}

/// 拖進來的內容是哪些檔案或連結。`uri_list`：text/uri-list（RFC 2483，# 開頭的是註解），否則是純文字，一行一個。
pub fn dropped_sources(data: &[u8], uri_list: bool) -> Vec<String> {
    String::from_utf8_lossy(data)
        .split(['\r', '\n', '\0'])
        .map(str::trim)
        .filter(|line| !line.is_empty() && !(uri_list && line.starts_with('#')))
        .map(crate::local_source)
        .collect()
}

impl App {
    pub(super) fn on_drop(&mut self, event: DropEvent) -> Task<Message> {
        self.drop_hovered = event == DropEvent::Hovered;
        match event {
            DropEvent::Hovered | DropEvent::Left => Task::none(),
            DropEvent::Dropped(sources) => self.accept_drop(sources),
            DropEvent::DroppedFile(path) => {
                let text = path.to_string_lossy();
                if path.is_absolute() {
                    self.dropped.push(text.into_owned());
                } else {
                    self.dropped.extend(dropped_sources(text.as_bytes(), false));
                }
                self.drops += 1;
                let count = self.drops;
                Task::perform(async { tokio::time::sleep(COLLECT_FOR).await }, move |()| Message::DropCollected(count))
            }
            DropEvent::Failed => {
                self.notice = Some("讀不到拖進來的東西，請再試一次，或改用「檔案 → 新增 torrent 檔案」".into());
                Task::none()
            }
        }
    }

    /// 過了 `COLLECT_FOR`；那之後又有新的檔案就等下一次。
    pub(super) fn drop_collected(&mut self, count: usize) -> Task<Message> {
        if count != self.drops {
            return Task::none();
        }
        self.drops = 0;
        let sources = std::mem::take(&mut self.dropped);
        if sources.is_empty() {
            return Task::none();
        }
        self.accept_drop(sources)
    }

    fn accept_drop(&mut self, sources: Vec<String>) -> Task<Message> {
        // 鎖定時不能操作（qBittorrent 鎖定時視窗是藏起來的）。
        if self.locked || sources.is_empty() {
            return Task::none();
        }
        if let Some(Dialog::Creator(form)) = &self.dialog {
            let file = sources.into_iter().find(|s| !is_link_source(s));
            return match file {
                Some(file) if form.job.is_none() => self.update_creator(CreatorMessage::Path(file)),
                _ => Task::none(),
            };
        }
        let (torrents, others): (Vec<_>, Vec<_>) =
            sources.into_iter().partition(|s| is_link_source(s) || is_torrent_path(s));
        if !torrents.is_empty() {
            self.menu = None;
            self.add_from_command_line(&torrents);
            return self.next_queued_add();
        }
        if self.dialog.is_some() {
            return Task::none();
        }
        let Some(file) = others.into_iter().find(|f| std::path::Path::new(f).is_absolute()) else {
            self.notice = Some("拖進來的不是 torrent 檔、磁力連結或網址，沒有新增任何東西".into());
            return Task::none();
        };
        self.menu = None;
        let open = self.update_creator(CreatorMessage::Open);
        Task::batch([open, self.update_creator(CreatorMessage::Path(file))])
    }

    /// 拖在視窗上時的說明；`None`：現在不能放。
    pub fn drop_hint(&self) -> Option<&'static str> {
        if !self.drop_hovered || self.locked {
            return None;
        }
        match &self.dialog {
            Some(Dialog::Creator(form)) => form.job.is_none().then_some("放開後當作製作 torrent 的來源"),
            Some(_) => Some("放開後排在目前的對話框之後新增"),
            None => Some("放開後新增 torrent"),
        }
    }
}
