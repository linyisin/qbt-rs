// qbt-rs — 主程式：向後端取得資料，整理成介面要的樣子
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;

use super::*;

/// 側欄各篩選項目的數量。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counts {
    pub total: usize,
    /// 順序同 `StatusFilter::ALL`。
    pub status: [usize; 14],
    pub categories: Vec<(String, usize)>,
    pub uncategorized: usize,
    pub tags: Vec<(String, usize)>,
    pub untagged: usize,
    pub trackers: Vec<(String, usize)>,
    pub trackerless: usize,
}

/// 目前選取的 torrent 的詳細資料（只在選取改變或 Tick 時向後端取一次）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DetailData {
    pub id: Option<TorrentId>,
    pub details: Option<TorrentDetails>,
    pub peers: Vec<PeerInfo>,
    pub files: Vec<FileEntry>,
    pub web_seeds: Vec<WebSeedEntry>,
}

/// `recount` 用到的資料都一樣。
fn same_counts(old: &TorrentSnapshot, new: &TorrentSnapshot) -> bool {
    StatusFilter::ALL.iter().all(|status| status.matches(old) == status.matches(new))
        && old.category == new.category
        && old.tags == new.tags
        && old.trackers.iter().map(|t| &t.url).eq(new.trackers.iter().map(|t| &t.url))
}

impl App {
    /// 向後端取得變動並更新本地狀態（只處理有變動的 torrent）。
    pub(super) fn refresh(&mut self) {
        // 啟動時載入的 torrent 直接顯示，不淡入。
        let first = self.revision == 0 || self.starting;
        let delta = self.backend.poll(self.revision);
        // 側欄的數量、列表的順序要不要重算：有好幾千個 torrent 時，每秒重算是不小的負擔。
        let mut counts_changed = !delta.removed.is_empty();
        let mut order_changed = false;

        let mut just_finished = false;
        for torrent in delta.changed {
            // 有 torrent 剛下載完成（同 qBittorrent handleTorrentFinished 之後檢查全部完成）。
            if self.torrents.get(&torrent.id).is_some_and(crate::power::is_unfinished) && torrent.state.is_completed() {
                just_finished = true;
            }
            let group = StatusGroup::of(torrent.state);
            let previous = self.torrents.get(&torrent.id).map(|t| StatusGroup::of(t.state));
            // 只在狀態群組改變（例如下載完成轉為做種）或新加入時做淡入。
            if !first && previous != Some(group) && !self.settings.reduce_motion {
                self.flash.insert(torrent.id.clone(), Instant::now());
                self.now = Instant::now();
            }
            match self.torrents.get(&torrent.id) {
                Some(old) => {
                    counts_changed |= !same_counts(old, &torrent);
                    order_changed |= !self.same_place(old, &torrent);
                }
                None => counts_changed = true,
            }
            self.torrents.insert(torrent.id.clone(), torrent);
        }
        if just_finished && !self.torrents.values().any(crate::power::is_unfinished) {
            self.all_finished = true;
        }
        for id in delta.removed {
            self.torrents.remove(&id);
            self.selection.remove(&id);
            self.flash.remove(&id);
            if self.cursor.as_ref() == Some(&id) {
                self.cursor = None;
            }
            if self.anchor.as_ref() == Some(&id) {
                self.anchor = None;
            }
        }
        self.revision = delta.revision;
        self.session = delta.session;
        if let Some(error) = delta.errors.last() {
            self.report(error);
        }
        self.queued_duplicates.extend(delta.duplicates);
        if self.dialog.is_none() && !self.locked {
            if let Some(duplicate) = self.queued_duplicates.pop_front() {
                self.dialog = Some(Dialog::MergeTrackers(duplicate));
            }
        }

        if first || delta.labels_changed {
            self.categories = self.backend.categories();
            self.tags = self.backend.tags();
        }
        counts_changed |= first || delta.labels_changed;
        if counts_changed {
            self.recount();
        }
        if counts_changed || order_changed {
            self.rebuild_order();
        }
        if let Some(index) = self.startup_select {
            if let Some(id) = self.order.get(index).cloned() {
                self.startup_select = None;
                self.select_only(id);
            }
        }
        self.refresh_details();
        if self.log_page.enabled {
            self.log_page.sync();
        }
    }

    pub(super) fn push_speed_sample(&mut self, rates: (u64, u64)) {
        if self.speed_history.len() >= size::SPEED_HISTORY_SECS {
            self.speed_history.pop_front();
        }
        self.speed_history.push_back(rates);
    }

    /// 這個 torrent 變成 `new` 之後，在列表上的位置不變（或一樣不在列表上）。
    fn same_place(&self, old: &TorrentSnapshot, new: &TorrentSnapshot) -> bool {
        self.sort.ordering(old, new).is_eq()
            && self.filter.matches(old) == self.filter.matches(new)
            && (self.search.is_empty() || old.name == new.name)
    }

    /// 重新計算側欄各項目的數量。
    pub(super) fn recount(&mut self) {
        let mut counts = Counts { total: self.torrents.len(), ..Counts::default() };
        let mut categories: BTreeMap<&str, usize> = self.categories.iter().map(|c| (c.as_str(), 0)).collect();
        let mut tags: BTreeMap<&str, usize> = self.tags.iter().map(|t| (t.as_str(), 0)).collect();
        // 很多 torrent 用同樣的 tracker：每個網址的主機名稱只解析一次。
        let mut hosts: HashMap<&str, String> = HashMap::new();
        for torrent in self.torrents.values() {
            if !torrent.category.is_empty() {
                categories.entry(&torrent.category).or_default();
            }
            for tracker in &torrent.trackers {
                hosts.entry(&tracker.url).or_insert_with_key(|url| crate::model::tracker_host_of(url));
            }
        }
        let mut trackers: HashMap<&str, usize> = HashMap::new();
        let mut seen: Vec<&str> = Vec::new();
        for torrent in self.torrents.values() {
            for (index, status) in StatusFilter::ALL.iter().enumerate() {
                if status.matches(torrent) {
                    counts.status[index] += 1;
                }
            }
            if torrent.category.is_empty() {
                counts.uncategorized += 1;
            } else {
                // 上層分類的數量包含子分類（同 `belongs_to_category`）；沒有在清單裡的上層分類不列出。
                for (at, _) in torrent.category.match_indices('/') {
                    if let Some(n) = categories.get_mut(&torrent.category[..at]) {
                        *n += 1;
                    }
                }
                *categories.entry(&torrent.category).or_default() += 1;
            }
            if torrent.tags.is_empty() {
                counts.untagged += 1;
            }
            for tag in &torrent.tags {
                *tags.entry(tag).or_default() += 1;
            }
            if torrent.trackers.is_empty() {
                counts.trackerless += 1;
            }
            // 同一個 torrent 有好幾個網址在同一台主機上時只算一次。
            seen.clear();
            for tracker in &torrent.trackers {
                let host = hosts[tracker.url.as_str()].as_str();
                if !seen.contains(&host) {
                    seen.push(host);
                    *trackers.entry(host).or_default() += 1;
                }
            }
        }

        let owned = |(name, n): (&str, usize)| (name.to_string(), n);
        counts.categories = categories.into_iter().map(owned).collect();
        counts.tags = tags.into_iter().map(owned).collect();
        counts.trackers = trackers.into_iter().map(owned).collect();
        counts.trackers.sort_by(|a, b| crate::model::natural_cmp(&a.0, &b.0));
        self.counts = counts;
    }

    /// 套用篩選與排序，重建顯示順序。
    pub(super) fn rebuild_order(&mut self) {
        let needle = self.search.trim().to_lowercase();
        let mut rows: Vec<&TorrentSnapshot> = self
            .torrents
            .values()
            .filter(|t| self.filter.matches(t))
            .filter(|t| needle.is_empty() || t.name.to_lowercase().contains(&needle))
            .collect();
        self.sort.sort(&mut rows);
        self.order = rows.into_iter().map(|t| t.id.clone()).collect();
    }

    pub(super) fn filter_changed(&mut self) -> Task<Message> {
        self.rebuild_order();
        // 篩掉的列不再是選取。
        let visible: HashSet<&TorrentId> = self.order.iter().collect();
        self.selection.retain(|id| visible.contains(id));
        if self.cursor.as_ref().is_some_and(|id| !visible.contains(id)) {
            self.cursor = None;
        }
        self.refresh_details();
        self.scroll.y = 0.0;
        operation::scroll_to(Id::new(TABLE_BODY_ID), scrollable::AbsoluteOffset { x: None, y: Some(0.0) })
    }

    pub(super) fn refresh_details(&mut self) {
        let id = self.current().map(|t| t.id.clone());
        // 詳細面板看不到的時候不取資料（使用者與檔案清單可能很大）；再出現時會重新取一次。
        let shown = self.window.is_some() && self.settings.show_details && self.page == Page::Transfers;
        if !shown && id == self.detail.id {
            return;
        }
        // 換了 torrent 或分頁：清掉使用者與 tracker 的選取；同一個 torrent 只留還在清單裡的。
        if id != self.detail.id || self.active_tab != DetailTab::Peers {
            self.peer_list.clear();
        }
        if id != self.detail.id || self.active_tab != DetailTab::Trackers {
            self.tracker_list.clear();
        } else {
            let keys: BTreeSet<String> = self.tracker_keys().into_iter().collect();
            self.tracker_list.retain(&keys);
        }
        let mut detail = DetailData { id: id.clone(), ..DetailData::default() };
        if let Some(id) = id.filter(|_| shown) {
            self.backend.watch(&id);
            // 只取目前分頁需要的資料。
            match self.active_tab {
                DetailTab::General => detail.details = self.backend.details(&id),
                DetailTab::Peers => {
                    detail.peers = self.backend.peers(&id);
                    self.resolve_peer_countries(&mut detail.peers);
                }
                DetailTab::Content => {
                    detail.files = self.backend.files(&id);
                    let same = self.detail.id.as_ref() == Some(&id) && self.detail.files.len() == detail.files.len();
                    if self.file_menu_open && same {
                        let place: HashMap<usize, usize> =
                            self.detail.files.iter().enumerate().map(|(place, f)| (f.index, place)).collect();
                        detail.files.sort_by_key(|f| place.get(&f.index).copied().unwrap_or(usize::MAX));
                    } else {
                        self.file_menu_open = false;
                        self.file_sort.sort(&mut detail.files);
                    }
                }
                DetailTab::HttpSources => detail.web_seeds = self.backend.web_seeds(&id),
                DetailTab::Trackers | DetailTab::Speed => {}
            }
        }
        if !self.peer_list.selected.is_empty() {
            let keys: BTreeSet<String> = detail.peers.iter().map(PeerInfo::address).collect();
            self.peer_list.selected.retain(|k| keys.contains(k));
        }
        self.detail = detail;
    }
}
