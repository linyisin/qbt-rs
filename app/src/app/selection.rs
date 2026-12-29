// qbt-rs — 主程式：列表的選取、鍵盤游標與捲動
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 可見範圍上下各多畫幾列，捲動時才不會看到空白。
pub(super) const OVERSCAN_ROWS: usize = 6;

/// 詳細面板表格（使用者、Tracker）的多選：同 qBittorrent 的 ExtendedSelection。鍵是每一列的識別文字。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListSelection {
    pub selected: BTreeSet<String>,
    /// Shift 選取的起點，也是鍵盤目前所在的那一列。
    pub anchor: Option<String>,
}

impl ListSelection {
    /// 點一列：單擊只選它；Ctrl 切換；Shift 從起點選到它。
    pub fn click(&mut self, keys: &[String], key: String, ctrl: bool, shift: bool) {
        let index = |k: &String| keys.iter().position(|x| x == k);
        if shift {
            if let (Some(from), Some(to)) = (self.anchor.as_ref().and_then(index), index(&key)) {
                let (low, high) = if from <= to { (from, to) } else { (to, from) };
                self.selected = keys[low..=high].iter().cloned().collect();
                return;
            }
        }
        if ctrl {
            if !self.selected.remove(&key) {
                self.selected.insert(key.clone());
            }
        } else {
            self.selected = BTreeSet::from([key.clone()]);
        }
        self.anchor = Some(key);
    }

    /// 右鍵：在沒選取的列上先只選它（在選取的列上保留多選）。
    pub fn right_press(&mut self, key: String) {
        if !self.selected.contains(&key) {
            self.selected = BTreeSet::from([key.clone()]);
            self.anchor = Some(key);
        }
    }

    /// 鍵盤：↑↓／PageUp／PageDown 移動、Home／End 到頭尾，`extend`（Shift）時延伸選取。
    pub fn navigate(&mut self, keys: &[String], key: Named, extend: bool) {
        if keys.is_empty() {
            return;
        }
        let last = keys.len() - 1;
        let current = self.anchor.as_ref().and_then(|a| keys.iter().position(|k| k == a));
        let target = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => last,
            (_, None) => 0,
            (Named::ArrowUp, Some(i)) => i.saturating_sub(1),
            (Named::PageUp, Some(i)) => i.saturating_sub(10),
            (Named::ArrowDown, Some(i)) => (i + 1).min(last),
            (_, Some(i)) => (i + 10).min(last),
        };
        if extend {
            self.selected.insert(keys[target].clone());
        } else {
            self.selected = BTreeSet::from([keys[target].clone()]);
        }
        self.anchor = Some(keys[target].clone());
    }

    /// 只留還在清單裡的。
    pub fn retain(&mut self, keys: &BTreeSet<String>) {
        self.selected.retain(|k| keys.contains(k));
        if self.anchor.as_ref().is_some_and(|a| !keys.contains(a)) {
            self.anchor = None;
        }
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    /// 照 `keys` 的順序列出選取的。
    pub fn in_order(&self, keys: &[String]) -> Vec<String> {
        keys.iter().filter(|k| self.selected.contains(*k)).cloned().collect()
    }
}

/// 正在拖曳調整寬度的欄位。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Resize {
    pub(super) column: Column,
    /// 開始拖曳時的游標 x 座標（第一次收到游標位置時才知道）。
    pub(super) origin_x: Option<f32>,
    pub(super) origin_width: f32,
}

/// 由捲動位置算出要畫的列範圍。`viewport_height` 可以用視窗高度當上限（列表一定比視窗矮）。
pub fn visible_range(scroll_y: f32, viewport_height: f32, total: usize) -> std::ops::Range<usize> {
    let first = (scroll_y.max(0.0) / size::ROW_HEIGHT).floor() as usize;
    let count = (viewport_height.max(0.0) / size::ROW_HEIGHT).ceil() as usize + 1;
    let start = first.saturating_sub(OVERSCAN_ROWS).min(total);
    let end = (first + count + OVERSCAN_ROWS).min(total);
    start..end
}

/// 要讓第 `index` 列完整出現在可見範圍內，需要捲到哪個位置；已經看得見就回傳 `None`。
pub fn scroll_target(index: usize, scroll_y: f32, view_height: f32) -> Option<f32> {
    let top = index as f32 * size::ROW_HEIGHT;
    let bottom = top + size::ROW_HEIGHT;
    if top < scroll_y {
        Some(top)
    } else if bottom > scroll_y + view_height {
        Some((bottom - view_height).max(0.0))
    } else {
        None
    }
}

impl App {
    /// 滑鼠點一個 peer：單擊只選它；Ctrl 切換；Shift 從起點選到它（同 qBittorrent 的 ExtendedSelection）。
    pub(super) fn click_peer(&mut self, key: String) {
        let keys: Vec<String> = self.detail.peers.iter().map(PeerInfo::address).collect();
        let (ctrl, shift) = (self.modifiers.command(), self.modifiers.shift());
        self.peer_list.click(&keys, key, ctrl, shift);
    }

    /// 鍵盤（使用者分頁有焦點）：↑↓ 移動選取，Shift 延伸；Home／End 到頭尾。
    pub(super) fn navigate_peers(&mut self, key: Named, extend: bool) {
        let keys: Vec<String> = self.detail.peers.iter().map(PeerInfo::address).collect();
        self.peer_list.navigate(&keys, key, extend);
    }

    pub(super) fn select_only(&mut self, id: TorrentId) {
        self.selection.clear();
        self.selection.insert(id.clone());
        self.anchor = Some(id.clone());
        self.cursor = Some(id);
        self.refresh_details();
    }

    pub(super) fn index_of(&self, id: &TorrentId) -> Option<usize> {
        self.order.iter().position(|x| x == id)
    }

    pub(super) fn select_range(&mut self, from: usize, to: usize) {
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        self.selection = self.order[low..=high.min(self.order.len().saturating_sub(1))].iter().cloned().collect();
    }

    /// 滑鼠點一列：單擊只選該列；Ctrl 切換；Shift 從起點選到該列。
    pub(super) fn click_row(&mut self, id: TorrentId) {
        if self.modifiers.shift() {
            let anchor = self.anchor.clone().and_then(|a| self.index_of(&a));
            if let (Some(from), Some(to)) = (anchor, self.index_of(&id)) {
                self.select_range(from, to);
                self.cursor = Some(id);
                self.refresh_details();
                return;
            }
        }
        if self.modifiers.command() {
            if !self.selection.remove(&id) {
                self.selection.insert(id.clone());
            }
            self.anchor = Some(id.clone());
            self.cursor = Some(id);
            self.refresh_details();
            return;
        }
        self.select_only(id);
    }

    /// 鍵盤移動游標。`extend`（Shift）時延伸選取範圍。
    pub(super) fn move_cursor(&mut self, target: usize, extend: bool) -> Task<Message> {
        let Some(id) = self.order.get(target).cloned() else {
            return Task::none();
        };
        let anchor = self.anchor.clone().and_then(|a| self.index_of(&a));
        match (extend, anchor) {
            (true, Some(from)) => {
                self.select_range(from, target);
                self.cursor = Some(id);
                self.refresh_details();
            }
            _ => self.select_only(id),
        }
        self.scroll_into_view(target)
    }

    pub(super) fn scroll_into_view(&self, index: usize) -> Task<Message> {
        let view_height = self.table_viewport_height.unwrap_or(240.0);
        match scroll_target(index, self.scroll.y, view_height) {
            Some(y) => operation::scroll_to(Id::new(TABLE_BODY_ID), scrollable::AbsoluteOffset { x: None, y: Some(y) }),
            None => Task::none(),
        }
    }

    pub(super) fn page_rows(&self) -> usize {
        ((self.table_viewport_height.unwrap_or(240.0) / size::ROW_HEIGHT) as usize).saturating_sub(1).max(1)
    }

    pub(super) fn on_resize_drag(&mut self, x: f32) {
        let Some(resize) = &mut self.resizing else {
            return;
        };
        let origin = *resize.origin_x.get_or_insert(x);
        let width = (resize.origin_width + (x - origin)).max(size::COLUMN_MIN_WIDTH);
        let column = resize.column;
        if let Some(state) = self.columns.iter_mut().find(|c| c.column == column) {
            state.width = width;
        }
    }

    pub(super) fn navigate_table(&mut self, key: Named, extend: bool) -> Task<Message> {
        if self.order.is_empty() {
            return Task::none();
        }
        let last = self.order.len() - 1;
        let current = self.cursor.clone().and_then(|id| self.index_of(&id));
        let page = self.page_rows();
        let target = match (key, current) {
            (Named::Home, _) => 0,
            (Named::End, _) => last,
            (Named::ArrowDown | Named::PageDown, None) => 0,
            (Named::ArrowUp | Named::PageUp, None) => last,
            (Named::ArrowDown, Some(i)) => (i + 1).min(last),
            (Named::ArrowUp, Some(i)) => i.saturating_sub(1),
            (Named::PageDown, Some(i)) => (i + page).min(last),
            (Named::PageUp, Some(i)) => i.saturating_sub(page),
            (_, Some(i)) => i,
            (_, None) => 0,
        };
        self.move_cursor(target, extend)
    }
}
