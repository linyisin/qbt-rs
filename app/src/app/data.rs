// qbt-rs — 主程式：向後端取得資料，整理成介面要的樣子
// SPDX-License-Identifier: GPL-3.0-or-later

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

impl App {
    /// 向後端取得變動並更新本地狀態（只處理有變動的 torrent）。
    pub(super) fn refresh(&mut self) {
        let first = self.revision == 0;
        let delta = self.backend.poll(self.revision);
        let changed = !delta.changed.is_empty() || !delta.removed.is_empty();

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
        if first || changed || delta.labels_changed {
            self.recount();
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

    pub(super) fn push_speed_sample(&mut self) {
        if self.speed_history.len() >= size::SPEED_HISTORY_SECS {
            self.speed_history.pop_front();
        }
        self.speed_history.push_back((self.session.download_rate, self.session.upload_rate));
    }

    /// 重新計算側欄各項目的數量。
    pub(super) fn recount(&mut self) {
        let mut counts = Counts { total: self.torrents.len(), ..Counts::default() };

        let mut categories: BTreeSet<String> = self.categories.iter().cloned().collect();
        let mut tags: BTreeSet<String> = self.tags.iter().cloned().collect();
        let mut trackers: HashMap<String, usize> = HashMap::new();

        for torrent in self.torrents.values() {
            for (index, status) in StatusFilter::ALL.iter().enumerate() {
                if status.matches(torrent) {
                    counts.status[index] += 1;
                }
            }
            if torrent.category.is_empty() {
                counts.uncategorized += 1;
            } else {
                categories.insert(torrent.category.clone());
            }
            if torrent.tags.is_empty() {
                counts.untagged += 1;
            }
            tags.extend(torrent.tags.iter().cloned());
            if torrent.trackers.is_empty() {
                counts.trackerless += 1;
            }
            let hosts: BTreeSet<String> =
                torrent.trackers.iter().map(|t| crate::model::tracker_host_of(&t.url)).collect();
            for host in hosts {
                *trackers.entry(host).or_default() += 1;
            }
        }

        // 分類的數量包含子分類（同 `belongsToCategory`）。
        counts.categories = categories
            .into_iter()
            .map(|category| {
                let n = self.torrents.values().filter(|t| t.belongs_to_category(&category)).count();
                (category, n)
            })
            .collect();
        counts.tags = tags
            .into_iter()
            .map(|tag| {
                let n = self.torrents.values().filter(|t| t.tags.contains(&tag)).count();
                (tag, n)
            })
            .collect();
        let mut trackers: Vec<(String, usize)> = trackers.into_iter().collect();
        trackers.sort_by(|a, b| crate::model::natural_cmp(&a.0, &b.0));
        counts.trackers = trackers;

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
        if let Some(id) = id {
            // 只取目前分頁需要的資料。
            match self.active_tab {
                DetailTab::General => detail.details = self.backend.details(&id),
                DetailTab::Peers => {
                    detail.peers = self.backend.peers(&id);
                    self.resolve_peer_countries(&mut detail.peers);
                }
                DetailTab::Content => detail.files = self.backend.files(&id),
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
