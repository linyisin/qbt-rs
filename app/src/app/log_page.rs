// qbt-rs — 執行紀錄分頁的狀態與更新邏輯
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent（commit d9aae7f）：
//   - src/gui/executionlogwidget.cpp：兩個分頁「一般」與「封鎖的 IP」；右鍵選單「複製」（有選取時）
//     與「清除」（只清掉畫面上的，不影響紀錄本身）。
//   - src/gui/log/logmodel.cpp：最新的在最上面；時間用系統的短格式。
//   - src/gui/log/logfiltermodel.cpp：一般分頁依「檢視 → 執行紀錄」勾選的類型篩選。
//   - src/gui/mainwindow.cpp：「檢視 → 執行紀錄 → 顯示」開關分頁（預設關閉）、Alt+4 切換過去。

use std::collections::BTreeSet;

use iced::widget::scrollable;
use iced::Task;

use super::{App, Message, Page};
use crate::log::{Msg, MsgType, MsgTypes, Peer};

/// 執行紀錄的兩個分頁。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogTab {
    #[default]
    General,
    Blocked,
}

/// 執行紀錄分頁的狀態。紀錄本身在 `crate::log`；這裡是畫面上的副本（「清除」只清這份）。
#[derive(Debug, Default)]
pub struct LogPageState {
    /// 「檢視 → 執行紀錄 → 顯示」（qBittorrent 預設關閉）。
    pub enabled: bool,
    pub types: MsgTypes,
    pub tab: LogTab,
    pub messages: Vec<Msg>,
    pub peers: Vec<Peer>,
    last_message: Option<u64>,
    last_peer: Option<u64>,
    /// 選取的紀錄（編號）；目前分頁的。
    pub selection: BTreeSet<u64>,
    /// 鍵盤移動與 Shift 選取的起點。
    pub cursor: Option<u64>,
    /// 列表的捲動位置與高度（只畫看得見的列）。
    pub scroll_y: f32,
    pub viewport_height: f32,
}

#[derive(Clone, Debug)]
pub enum LogMessage {
    /// 「檢視 → 執行紀錄 → 顯示」。
    Toggle,
    /// 「檢視 → 執行紀錄」的四種訊息類型。
    ToggleType(MsgType),
    SelectTab(LogTab),
    /// 點一列（Ctrl 切換、Shift 範圍）。
    Pressed(u64),
    /// 右鍵：在沒選取的列上先只選它。
    RightPressed(u64),
    Copy,
    Clear,
    Scrolled(scrollable::Viewport),
}

impl LogPageState {
    /// 從 `crate::log` 取新的紀錄（每次輪詢）。
    pub fn sync(&mut self) {
        let messages = crate::log::messages(self.last_message);
        if let Some(last) = messages.last() {
            self.last_message = Some(last.id);
        }
        self.messages.extend(messages);
        let peers = crate::log::peers(self.last_peer);
        if let Some(last) = peers.last() {
            self.last_peer = Some(last.id);
        }
        self.peers.extend(peers);
        // 同 qBittorrent：畫面上最多保留 MAX_LOG_MESSAGES 筆。
        trim(&mut self.messages);
        trim(&mut self.peers);
    }

    /// 目前分頁要顯示的列（最新的在最上面）：(編號, 時間, 類型, 文字)。類型在「封鎖的 IP」是
    /// `None`。
    pub fn rows(&self) -> Vec<LogRow> {
        match self.tab {
            LogTab::General => self
                .messages
                .iter()
                .rev()
                .filter(|m| self.types.contains(m.kind))
                .map(|m| LogRow {
                    id: m.id,
                    timestamp: m.timestamp,
                    kind: Some(m.kind),
                    blocked: false,
                    text: m.text.clone(),
                })
                .collect(),
            LogTab::Blocked => self
                .peers
                .iter()
                .rev()
                .map(|p| LogRow { id: p.id, timestamp: p.timestamp, kind: None, blocked: p.blocked, text: p.text() })
                .collect(),
        }
    }

    /// 選取的紀錄（照畫面順序，一行一則；同 qBittorrent `LogListView::copySelection`）。
    pub fn selected_text(&self) -> String {
        self.rows()
            .iter()
            .filter(|r| self.selection.contains(&r.id))
            .map(|r| format!("{} - {}", format_time(r.timestamp), r.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn click(&mut self, id: u64, ctrl: bool, shift: bool) {
        let ids: Vec<u64> = self.rows().iter().map(|r| r.id).collect();
        let index = |x: u64| ids.iter().position(|i| *i == x);
        if shift {
            if let (Some(from), Some(to)) = (self.cursor.and_then(index), index(id)) {
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                self.selection = ids[low..=high].iter().copied().collect();
                return;
            }
        }
        if ctrl {
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
        } else {
            self.selection = BTreeSet::from([id]);
        }
        self.cursor = Some(id);
    }

    /// 鍵盤：↑↓／Home／End／PageUp／PageDown 移動選取，Shift 延伸。
    pub fn navigate(&mut self, key: iced::keyboard::key::Named, extend: bool) {
        use iced::keyboard::key::Named;
        let ids: Vec<u64> = self.rows().iter().map(|r| r.id).collect();
        if ids.is_empty() {
            return;
        }
        let last = ids.len() - 1;
        let current = self.cursor.and_then(|c| ids.iter().position(|i| *i == c));
        let page = ((self.viewport_height / crate::theme::size::ROW_HEIGHT) as usize).max(1);
        let target = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => last,
            (_, None) => 0,
            (Named::ArrowUp, Some(i)) => i.saturating_sub(1),
            (Named::PageUp, Some(i)) => i.saturating_sub(page),
            (Named::ArrowDown, Some(i)) => (i + 1).min(last),
            (_, Some(i)) => (i + page).min(last),
        };
        if extend {
            self.selection.insert(ids[target]);
        } else {
            self.selection = BTreeSet::from([ids[target]]);
        }
        self.cursor = Some(ids[target]);
    }
}

/// 一列。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRow {
    pub id: u64,
    pub timestamp: i64,
    pub kind: Option<MsgType>,
    pub blocked: bool,
    pub text: String,
}

fn trim<T>(list: &mut Vec<T>) {
    if list.len() > crate::log::MAX_LOG_MESSAGES {
        let excess = list.len() - crate::log::MAX_LOG_MESSAGES;
        list.drain(..excess);
    }
}

/// 時間（當地時間，年-月-日 時:分:秒）。
pub fn format_time(timestamp: i64) -> String {
    chrono::DateTime::from_timestamp(timestamp, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default()
}

impl App {
    pub(super) fn update_log(&mut self, message: LogMessage) -> Task<Message> {
        let log = &mut self.log_page;
        match message {
            LogMessage::Toggle => {
                log.enabled = !log.enabled;
                if log.enabled {
                    log.sync();
                } else if self.page == Page::Log {
                    self.page = Page::Transfers;
                }
            }
            LogMessage::ToggleType(kind) => {
                let on = !log.types.contains(kind);
                log.types.set(kind, on);
                // 篩掉的不能再保持選取。
                let visible: BTreeSet<u64> = log.rows().iter().map(|r| r.id).collect();
                log.selection.retain(|id| visible.contains(id));
            }
            LogMessage::SelectTab(tab) => {
                if log.tab != tab {
                    log.tab = tab;
                    log.selection.clear();
                    log.cursor = None;
                    log.scroll_y = 0.0;
                }
            }
            LogMessage::Pressed(id) => {
                let (ctrl, shift) = (self.modifiers.command(), self.modifiers.shift());
                self.log_page.click(id, ctrl, shift);
            }
            LogMessage::RightPressed(id) => {
                if !log.selection.contains(&id) {
                    log.selection = BTreeSet::from([id]);
                    log.cursor = Some(id);
                }
            }
            LogMessage::Copy => {
                self.menu = None;
                let text = self.log_page.selected_text();
                if !text.is_empty() {
                    return iced::clipboard::write(text);
                }
            }
            LogMessage::Clear => {
                self.menu = None;
                // 同 qBittorrent：只清掉畫面上的（BaseLogModel::reset），紀錄本身不動。
                match log.tab {
                    LogTab::General => log.messages.clear(),
                    LogTab::Blocked => log.peers.clear(),
                }
                log.selection.clear();
                log.cursor = None;
            }
            LogMessage::Scrolled(viewport) => {
                log.scroll_y = viewport.absolute_offset().y;
                log.viewport_height = viewport.bounds().height;
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> LogPageState {
        let mut s = LogPageState::default();
        for (i, kind) in [MsgType::Normal, MsgType::Info, MsgType::Warning, MsgType::Critical].into_iter().enumerate() {
            s.messages.push(Msg { id: i as u64 + 10, kind, timestamp: 1_800_000_000, text: format!("訊息{i}") });
        }
        s
    }

    #[test]
    fn newest_first_and_filtered_by_type() {
        let mut s = state();
        let ids: Vec<u64> = s.rows().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![13, 12, 11, 10], "最新的在最上面");
        s.types.set(MsgType::Info, false);
        assert_eq!(s.rows().len(), 3);
        assert!(s.rows().iter().all(|r| r.kind != Some(MsgType::Info)));
    }

    #[test]
    fn selection_and_copy() {
        let mut s = state();
        s.click(13, false, false);
        s.click(11, false, true);
        assert_eq!(s.selection, BTreeSet::from([11, 12, 13]));
        s.click(12, true, false);
        assert_eq!(s.selection, BTreeSet::from([11, 13]));
        let text = s.selected_text();
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().next().unwrap().ends_with(" - 訊息3"), "照畫面順序：最新的先");
        s.navigate(iced::keyboard::key::Named::End, false);
        assert_eq!(s.selection, BTreeSet::from([10]));
        s.navigate(iced::keyboard::key::Named::ArrowUp, true);
        assert_eq!(s.selection, BTreeSet::from([10, 11]));
    }
}
