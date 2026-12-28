// qbt-rs — 執行紀錄（qBittorrent「檢視 → 執行紀錄」的資料來源）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/base/logger.{h,cpp}：訊息分成一般、資訊、警告、嚴重四類；一般訊息與使用者（被封鎖的 IP）
//     各自保留最近的 20000 筆（MAX_LOG_MESSAGES），每筆有遞增的編號，讀取時只取上次之後的新紀錄
//     （getMessages(lastKnownId)）。
//   - LogMsg() 這個全域的小工具：程式各處都可以寫紀錄。
//   - 2026-12-01：每則也交給 file_logger（記錄檔）。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2015  sledgehammer999 <hammered999@gmail.com>
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, write to the Free Software
// Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
//
// In addition, as a special exception, the copyright holders give permission to
// link this program with the OpenSSL project's "OpenSSL" library (or with
// modified versions of it that use the same license as the "OpenSSL" library),
// and distribute the linked executables. You must obey the GNU General Public
// License in all respects for all of the code used other than "OpenSSL".  If you
// modify file(s), you may extend this exception to your version of the file(s),
// but you are not obligated to do so. If you do not wish to do so, delete this
// exception statement from your version.

use std::collections::VecDeque;
use std::sync::Mutex;

/// 每一類保留的筆數（qBittorrent `MAX_LOG_MESSAGES`）。
pub const MAX_LOG_MESSAGES: usize = 20_000;

/// 訊息類型（qBittorrent `Log::MsgType`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MsgType {
    Normal,
    Info,
    Warning,
    Critical,
}

impl MsgType {
    pub const ALL: [MsgType; 4] = [MsgType::Normal, MsgType::Info, MsgType::Warning, MsgType::Critical];

    /// 「檢視 → 執行紀錄」裡的選項名稱。
    pub fn label(self) -> &'static str {
        match self {
            MsgType::Normal => "一般訊息",
            MsgType::Info => "資訊訊息",
            MsgType::Warning => "警告訊息",
            MsgType::Critical => "嚴重錯誤訊息",
        }
    }

    /// 列表裡每一列前面的短標籤（不只靠顏色區分類型）。
    pub fn tag(self) -> &'static str {
        match self {
            MsgType::Normal => "一般",
            MsgType::Info => "資訊",
            MsgType::Warning => "警告",
            MsgType::Critical => "嚴重",
        }
    }

    fn bit(self) -> u8 {
        match self {
            MsgType::Normal => 0x1,
            MsgType::Info => 0x2,
            MsgType::Warning => 0x4,
            MsgType::Critical => 0x8,
        }
    }
}

/// 要顯示哪幾類（qBittorrent `Log::MsgTypes`，預設全部）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsgTypes(u8);

impl Default for MsgTypes {
    fn default() -> Self {
        MsgTypes(0xF)
    }
}

impl MsgTypes {
    pub fn contains(self, kind: MsgType) -> bool {
        self.0 & kind.bit() != 0
    }

    /// 存檔用的數字（同 qBittorrent 的 Log::MsgTypes 旗標）。
    pub fn bits(self) -> u8 {
        self.0
    }

    pub fn from_bits(bits: u8) -> Self {
        MsgTypes(bits & 0xF)
    }

    pub fn set(&mut self, kind: MsgType, on: bool) {
        if on {
            self.0 |= kind.bit();
        } else {
            self.0 &= !kind.bit();
        }
    }
}

/// 一則訊息（qBittorrent `Log::Msg`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub id: u64,
    pub kind: MsgType,
    /// Unix 秒。
    pub timestamp: i64,
    pub text: String,
}

/// 被封鎖的使用者（qBittorrent `Log::Peer`）。`blocked` 是 IP 過濾擋下的（附原因），否則是封鎖。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub id: u64,
    pub blocked: bool,
    pub timestamp: i64,
    pub ip: String,
    pub reason: String,
}

impl Peer {
    /// 列表顯示的文字（qBittorrent `LogPeerModel::handleNewMessage`）。
    pub fn text(&self) -> String {
        if self.blocked {
            format!("{} 被擋下了，原因：{}。", self.ip, self.reason)
        } else {
            format!("{} 已被封鎖", self.ip)
        }
    }
}

#[derive(Default)]
struct Logger {
    messages: VecDeque<Msg>,
    peers: VecDeque<Peer>,
    next_message: u64,
    next_peer: u64,
}

static LOGGER: Mutex<Logger> =
    Mutex::new(Logger { messages: VecDeque::new(), peers: VecDeque::new(), next_message: 0, next_peer: 0 });

fn logger() -> std::sync::MutexGuard<'static, Logger> {
    LOGGER.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn push<T>(list: &mut VecDeque<T>, item: T) {
    if list.len() >= MAX_LOG_MESSAGES {
        list.pop_front();
    }
    list.push_back(item);
}

/// 寫一則紀錄（qBittorrent `LogMsg`）。
pub fn log_msg(text: impl Into<String>, kind: MsgType) {
    let msg = {
        let mut l = logger();
        let id = l.next_message;
        l.next_message += 1;
        let msg = Msg { id, kind, timestamp: now(), text: text.into() };
        push(&mut l.messages, msg.clone());
        msg
    };
    // 開著記錄檔時也寫進檔案（qBittorrent 的 FileLogger 接 Logger::newLogMessage）；先放開紀錄的鎖。
    crate::file_logger::write(&msg);
}

/// 記下一個被擋下或封鎖的使用者（qBittorrent `Logger::addPeer`）。
pub fn add_peer(ip: impl Into<String>, blocked: bool, reason: impl Into<String>) {
    let mut l = logger();
    let id = l.next_peer;
    l.next_peer += 1;
    push(&mut l.peers, Peer { id, blocked, timestamp: now(), ip: ip.into(), reason: reason.into() });
}

/// `after` 之後的訊息（`None` 表示全部），舊的在前。
pub fn messages(after: Option<u64>) -> Vec<Msg> {
    logger().messages.iter().filter(|m| after.is_none_or(|a| m.id > a)).cloned().collect()
}

pub fn peers(after: Option<u64>) -> Vec<Peer> {
    logger().peers.iter().filter(|p| after.is_none_or(|a| p.id > a)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // 紀錄是全域的，測試可能同時執行：只檢查自己寫的那幾則。
    #[test]
    fn ids_grow_and_reads_only_return_new_entries() {
        let before = messages(None).last().map(|m| m.id);
        log_msg("測試訊息一", MsgType::Info);
        log_msg("測試訊息二", MsgType::Warning);
        let new: Vec<Msg> = messages(before).into_iter().filter(|m| m.text.starts_with("測試訊息")).collect();
        assert_eq!(new.len(), 2);
        assert!(new[0].id < new[1].id);
        assert_eq!(new[1].kind, MsgType::Warning);
        assert!(messages(Some(new[1].id)).iter().all(|m| m.id > new[1].id));

        add_peer("192.0.2.1", true, "IP 過濾");
        add_peer("192.0.2.2", false, "");
        let p: Vec<Peer> = peers(None).into_iter().filter(|p| p.ip.starts_with("192.0.2.")).collect();
        assert_eq!(p[p.len() - 2].text(), "192.0.2.1 被擋下了，原因：IP 過濾。");
        assert_eq!(p[p.len() - 1].text(), "192.0.2.2 已被封鎖");
    }

    #[test]
    fn keeps_the_latest_messages() {
        let mut list = VecDeque::new();
        for i in 0..MAX_LOG_MESSAGES + 5 {
            push(&mut list, i);
        }
        assert_eq!(list.len(), MAX_LOG_MESSAGES);
        assert_eq!(list.front(), Some(&5));
    }

    #[test]
    fn type_filter() {
        let mut t = MsgTypes::default();
        assert!(MsgType::ALL.iter().all(|k| t.contains(*k)), "預設全部顯示");
        t.set(MsgType::Normal, false);
        assert!(!t.contains(MsgType::Normal) && t.contains(MsgType::Critical));
        t.set(MsgType::Normal, true);
        assert_eq!(t, MsgTypes::default());
    }
}
