// qbt-rs — 佇列：決定哪些 torrent 該執行、哪些排隊（與引擎無關的純邏輯）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// librqbit 沒有佇列，所以在 App 層實作，規則照 qBittorrent／libtorrent：
//   - 預設值（qBittorrent src/base/bittorrent/sessionimpl.cpp，commit d9aae7f7）：
//     佇列預設關閉；同時下載 3、同時上傳 3、同時執行 5；-1（這裡是 `None`）表示不限制。
//   - libtorrent include/libtorrent/settings_pack.hpp（commit a53f32a8）：
//     「強制開始」（非 auto managed）的 torrent 不算在上限裡；同時執行的目標數是
//     min(下載上限 + 上傳上限, 總上限)；`auto_manage_prefer_seeds` 預設 false，所以下載中的先分配名額。
//   - 佇列位置只給還沒下載完的 torrent（已完成的顯示 *），從 0 起算、連續。
//
// 和 libtorrent 不同、刻意簡化的地方：
//   - 做種的 torrent 依加入時間排先後（libtorrent 用 seed rank）。
//   - 還沒有「不計算慢速 torrent」（`dont_count_slow_torrents`，qBittorrent 預設也是關閉）。

use std::collections::HashSet;

/// 佇列設定。上限是 `None` 表示不限制。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueSettings {
    pub enabled: bool,
    pub max_downloads: Option<u32>,
    pub max_uploads: Option<u32>,
    pub max_active: Option<u32>,
}

impl Default for QueueSettings {
    fn default() -> Self {
        QueueSettings { enabled: false, max_downloads: Some(3), max_uploads: Some(3), max_active: Some(5) }
    }
}

/// 排程需要知道的每個 torrent 的狀況。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueEntry {
    pub id: String,
    /// 使用者按了「停止」。
    pub user_stopped: bool,
    /// 使用者按了「強制開始」：不受佇列限制，也不佔名額。
    pub forced: bool,
    /// 已下載完成（做種）。
    pub finished: bool,
    /// 引擎回報錯誤（不能開始，也不佔名額）。
    pub errored: bool,
    /// 佇列位置（還沒完成的才有）。
    pub queue_position: Option<u32>,
    /// 加入時間（做種的排序用）。
    pub added_on: i64,
}

fn under(limit: Option<u32>, count: u32) -> bool {
    limit.is_none_or(|limit| count < limit)
}

/// 回傳應該執行的 torrent。
pub fn schedule(settings: &QueueSettings, entries: &[QueueEntry]) -> HashSet<String> {
    let mut run = HashSet::new();
    let mut downloads: Vec<&QueueEntry> = Vec::new();
    let mut seeds: Vec<&QueueEntry> = Vec::new();

    for entry in entries {
        if entry.user_stopped || entry.errored {
            continue;
        }
        if entry.forced || !settings.enabled {
            run.insert(entry.id.clone());
        } else if entry.finished {
            seeds.push(entry);
        } else {
            downloads.push(entry);
        }
    }
    if !settings.enabled {
        return run;
    }

    downloads.sort_by_key(|e| (e.queue_position.unwrap_or(u32::MAX), e.added_on));
    seeds.sort_by_key(|e| (e.added_on, e.id.clone()));

    let (mut active, mut downloading, mut seeding) = (0u32, 0u32, 0u32);
    for entry in downloads {
        if under(settings.max_downloads, downloading) && under(settings.max_active, active) {
            run.insert(entry.id.clone());
            downloading += 1;
            active += 1;
        }
    }
    for entry in seeds {
        if under(settings.max_uploads, seeding) && under(settings.max_active, active) {
            run.insert(entry.id.clone());
            seeding += 1;
            active += 1;
        }
    }
    run
}

/// 重新整理佇列位置：已完成的拿掉位置；其餘依目前的位置排好、連續編號，沒有位置的（新加入）排最後。
/// 回傳每個 torrent 的新位置（順序同 `entries`）。
pub fn renumber(entries: &[QueueEntry]) -> Vec<Option<u32>> {
    let mut waiting: Vec<(usize, &QueueEntry)> = entries.iter().enumerate().filter(|(_, e)| !e.finished).collect();
    waiting.sort_by_key(|(_, e)| (e.queue_position.unwrap_or(u32::MAX), e.added_on, e.id.clone()));
    let mut positions = vec![None; entries.len()];
    for (position, (index, _)) in waiting.into_iter().enumerate() {
        positions[index] = Some(position as u32);
    }
    positions
}

/// 佇列操作（同 qBittorrent 的四個佇列按鈕）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMove {
    Top,
    Up,
    Down,
    Bottom,
}

/// 在 `order`（依佇列位置排好的 id）裡移動選取的 torrent，選取的彼此之間維持原本的相對順序。
pub fn move_in_queue(order: &mut Vec<String>, selected: &HashSet<String>, how: QueueMove) {
    match how {
        QueueMove::Top | QueueMove::Bottom => {
            let (picked, rest): (Vec<String>, Vec<String>) = order.drain(..).partition(|id| selected.contains(id));
            *order = if how == QueueMove::Top { [picked, rest].concat() } else { [rest, picked].concat() };
        }
        QueueMove::Up => {
            for i in 1..order.len() {
                if selected.contains(&order[i]) && !selected.contains(&order[i - 1]) {
                    order.swap(i, i - 1);
                }
            }
        }
        QueueMove::Down => {
            for i in (0..order.len().saturating_sub(1)).rev() {
                if selected.contains(&order[i]) && !selected.contains(&order[i + 1]) {
                    order.swap(i, i + 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, finished: bool, position: Option<u32>, added_on: i64) -> QueueEntry {
        QueueEntry {
            id: id.into(),
            user_stopped: false,
            forced: false,
            finished,
            errored: false,
            queue_position: position,
            added_on,
        }
    }

    fn set(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(std::string::ToString::to_string).collect()
    }

    fn enabled(downloads: u32, uploads: u32, active: u32) -> QueueSettings {
        QueueSettings {
            enabled: true,
            max_downloads: Some(downloads),
            max_uploads: Some(uploads),
            max_active: Some(active),
        }
    }

    #[test]
    fn defaults_follow_qbittorrent() {
        let d = QueueSettings::default();
        assert!(!d.enabled, "qBittorrent 預設不開佇列");
        assert_eq!((d.max_downloads, d.max_uploads, d.max_active), (Some(3), Some(3), Some(5)));
    }

    #[test]
    fn disabled_queue_runs_everything_not_stopped() {
        let mut entries: Vec<QueueEntry> = (0..10).map(|i| entry(&format!("d{i}"), false, Some(i), 0)).collect();
        entries[3].user_stopped = true;
        entries[4].errored = true;
        let run = schedule(&QueueSettings::default(), &entries);
        assert_eq!(run.len(), 8);
        assert!(!run.contains("d3") && !run.contains("d4"));
    }

    #[test]
    fn libtorrent_example_four_and_four() {
        // settings_pack.hpp 的例子：10 個做種、10 個下載，上限 4／4 → 4 個下載、4 個做種。
        let mut entries: Vec<QueueEntry> = (0..10).map(|i| entry(&format!("d{i}"), false, Some(i), i as i64)).collect();
        entries.extend((0..10).map(|i| entry(&format!("s{i}"), true, None, i as i64)));
        let run = schedule(&enabled(4, 4, 100), &entries);
        assert_eq!(run, set(&["d0", "d1", "d2", "d3", "s0", "s1", "s2", "s3"]));

        // 2／4 → 2 個下載、4 個做種。
        let run = schedule(&enabled(2, 4, 100), &entries);
        assert_eq!(run, set(&["d0", "d1", "s0", "s1", "s2", "s3"]));
    }

    #[test]
    fn total_limit_prefers_downloads() {
        let mut entries: Vec<QueueEntry> = (0..5).map(|i| entry(&format!("d{i}"), false, Some(i), 0)).collect();
        entries.extend((0..5).map(|i| entry(&format!("s{i}"), true, None, i as i64)));
        // qBittorrent 預設 3／3／5：3 個下載先拿名額，剩 2 個給做種。
        let run = schedule(&enabled(3, 3, 5), &entries);
        assert_eq!(run, set(&["d0", "d1", "d2", "s0", "s1"]));
    }

    #[test]
    fn queue_position_decides_who_downloads() {
        let entries = vec![entry("a", false, Some(2), 0), entry("b", false, Some(0), 0), entry("c", false, Some(1), 0)];
        assert_eq!(schedule(&enabled(2, 3, 5), &entries), set(&["b", "c"]));
    }

    #[test]
    fn forced_and_stopped_do_not_take_slots() {
        let mut entries: Vec<QueueEntry> = (0..4).map(|i| entry(&format!("d{i}"), false, Some(i), 0)).collect();
        entries[0].forced = true;
        entries[1].user_stopped = true;
        // 上限 1：d0 強制開始不佔名額、d1 停止不算 → d2 拿到唯一的名額，d3 排隊。
        let run = schedule(&enabled(1, 1, 1), &entries);
        assert_eq!(run, set(&["d0", "d2"]));
    }

    #[test]
    fn unlimited() {
        let entries: Vec<QueueEntry> = (0..50).map(|i| entry(&format!("d{i}"), false, Some(i), 0)).collect();
        let settings = QueueSettings { enabled: true, max_downloads: None, max_uploads: None, max_active: None };
        assert_eq!(schedule(&settings, &entries).len(), 50);
    }

    #[test]
    fn renumbering_is_contiguous_and_new_ones_go_last() {
        let entries = vec![
            entry("a", false, Some(5), 0),
            entry("done", true, Some(0), 0),
            entry("new", false, None, 100),
            entry("b", false, Some(2), 0),
        ];
        assert_eq!(renumber(&entries), vec![Some(1), None, Some(2), Some(0)]);
    }

    #[test]
    fn moving_in_the_queue_keeps_relative_order() {
        let ids = |v: &[&str]| v.iter().map(std::string::ToString::to_string).collect::<Vec<_>>();
        let mut order = ids(&["a", "b", "c", "d", "e"]);
        move_in_queue(&mut order, &set(&["c", "e"]), QueueMove::Top);
        assert_eq!(order, ids(&["c", "e", "a", "b", "d"]));
        move_in_queue(&mut order, &set(&["c", "e"]), QueueMove::Bottom);
        assert_eq!(order, ids(&["a", "b", "d", "c", "e"]));
        move_in_queue(&mut order, &set(&["b", "c"]), QueueMove::Up);
        assert_eq!(order, ids(&["b", "a", "c", "d", "e"]));
        // 已經在最上面的不動，緊接在後的選取項目也不會越過它。
        move_in_queue(&mut order, &set(&["b", "a"]), QueueMove::Up);
        assert_eq!(order, ids(&["b", "a", "c", "d", "e"]));
        move_in_queue(&mut order, &set(&["a", "e"]), QueueMove::Down);
        assert_eq!(order, ids(&["b", "c", "a", "d", "e"]));
    }
}
