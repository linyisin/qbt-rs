// qbt-rs — 網頁介面：後端資料的唯讀副本
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 每個 torrent 是一個 `Arc`，沒有變的就是同一個：所有工作階段共用，比較兩次的差別只要看指標，
// 好幾千個 torrent 時也不會一直複製或轉成 JSON。

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use crate::backend::{Revision, ShareLimits, TorrentBackend};
use crate::model::share_limits::parent_category;
use crate::model::{SessionStats, TorrentDetails, TorrentId, TorrentSnapshot};

/// 內容的位置，由檔案清單算出來的。
#[derive(Clone, Debug, Default, PartialEq)]
struct Root {
    /// 所有檔案都在這個資料夾裡；沒有共同的資料夾是 `None`。
    folder: Option<String>,
    /// 只有一個檔案時是它的路徑。
    only_file: Option<String>,
}

#[derive(Debug)]
pub struct Item {
    pub torrent: TorrentSnapshot,
    pub details: TorrentDetails,
    /// 生效的分享限制（自己的、分類的、全域的合起來）。
    pub limits: ShareLimits,
    root: Root,
}

impl Item {
    /// 下載完了。不能看 `progress`：檢查檔案時它是檢查到哪裡，不是有多少資料。
    pub fn is_finished(&self) -> bool {
        self.torrent.state.is_completed()
    }

    /// 現在放在哪裡。完成過的已經搬到儲存的資料夾，重新檢查時也還在那裡（同 qBittorrent `isFinished() || m_hasFinishedStatus`）。
    fn base(&self) -> &str {
        let t = &self.torrent;
        let finished = self.is_finished() || t.completed_on.is_some();
        if !finished && !t.download_path.is_empty() {
            &t.download_path
        } else {
            &t.save_path
        }
    }

    fn join(&self, inside: &str) -> String {
        // API 一律用 `/`，同 qBittorrent 的 `Path::toString`。
        format!("{}/{inside}", self.base().trim_end_matches(['/', '\\']))
    }

    /// 內容的根資料夾；沒有的話是空的。
    pub fn root_path(&self) -> String {
        self.root.folder.as_ref().map(|f| self.join(f)).unwrap_or_default()
    }

    /// 單一檔案是檔案，不然是根資料夾，再不然是儲存的資料夾。
    pub fn content_path(&self) -> String {
        match (&self.root.only_file, &self.root.folder) {
            (Some(inside), _) | (None, Some(inside)) => self.join(inside),
            (None, None) if self.torrent.has_metadata => self.base().to_string(),
            _ => String::new(),
        }
    }
}

/// 某一刻的所有 torrent，依編號排序。
#[derive(Debug, Default)]
pub struct View {
    pub items: Vec<Arc<Item>>,
    /// 每個 tracker 有哪些 torrent。
    pub trackers: Arc<BTreeMap<String, Vec<String>>>,
}

impl View {
    pub fn get(&self, id: &str) -> Option<&Arc<Item>> {
        self.items.binary_search_by(|i| i.torrent.id.as_str().cmp(id)).ok().map(|i| &self.items[i])
    }
}

/// 全域與每個分類的分享限制：改了的話，每個 torrent 生效的都要重算。
#[derive(Clone, Debug, Default, PartialEq)]
struct Limits {
    global: ShareLimits,
    categories: HashMap<String, ShareLimits>,
}

impl Limits {
    fn effective(&self, torrent: &TorrentSnapshot) -> ShareLimits {
        let mut limits = torrent.share_limits;
        let mut category = torrent.category.as_str();
        while !category.is_empty() {
            if let Some(own) = self.categories.get(category) {
                limits = limits.resolve(own);
            }
            category = parent_category(category);
        }
        limits.resolve(&self.global)
    }
}

#[derive(Default)]
struct Current {
    view: Arc<View>,
    revision: Revision,
    limits: Limits,
}

pub struct Mirror {
    backend: Arc<dyn TorrentBackend>,
    current: Mutex<Current>,
}

impl Mirror {
    pub fn new(backend: Arc<dyn TorrentBackend>) -> Self {
        Mirror { backend, current: Mutex::default() }
    }

    /// 更新到現在。
    pub fn view(&self) -> (Arc<View>, SessionStats) {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let limits = Limits {
            global: self.backend.global_share_limits().unwrap_or(ShareLimits::GLOBAL_DEFAULT),
            categories: self.backend.category_share_limits().unwrap_or_default(),
        };
        // 生效的限制變了：全部重新讀。
        let since = if limits == current.limits { current.revision } else { 0 };
        let delta = self.backend.peek(since);
        if since == 0 || !delta.changed.is_empty() || !delta.removed.is_empty() {
            let old = &current.view;
            let mut items: HashMap<TorrentId, Arc<Item>> = if since == 0 {
                HashMap::new()
            } else {
                old.items.iter().map(|i| (i.torrent.id.clone(), Arc::clone(i))).collect()
            };
            for id in &delta.removed {
                items.remove(id);
            }
            let mut same_trackers = since != 0 && delta.removed.is_empty();
            for torrent in delta.changed {
                let before = old.get(torrent.id.as_str());
                let urls = |t: &TorrentSnapshot| t.trackers.iter().map(|e| e.url.clone()).collect::<Vec<_>>();
                same_trackers &= before.is_some_and(|b| urls(&b.torrent) == urls(&torrent));
                let root = match before.filter(|b| b.torrent.has_metadata == torrent.has_metadata) {
                    Some(before) => before.root.clone(),
                    None => self.root(&torrent.id),
                };
                let details = self.backend.details(&torrent.id).unwrap_or_default();
                // 分塊的圖用不到，另外有 `pieces`。
                let details = TorrentDetails { pieces: Vec::new(), ..details };
                let limits = limits.effective(&torrent);
                items.insert(torrent.id.clone(), Arc::new(Item { torrent, details, limits, root }));
            }
            let mut items: Vec<Arc<Item>> = items.into_values().collect();
            items.sort_unstable_by(|a, b| a.torrent.id.as_str().cmp(b.torrent.id.as_str()));
            let trackers = if same_trackers { Arc::clone(&old.trackers) } else { Arc::new(trackers(&items)) };
            current.view = Arc::new(View { items, trackers });
        }
        current.revision = delta.revision;
        current.limits = limits;
        (Arc::clone(&current.view), delta.session)
    }

    fn root(&self, id: &TorrentId) -> Root {
        let files = self.backend.files(id);
        let first = |path: &str| path.split_once('/').map(|(folder, _)| folder.to_string());
        let folder = files.first().and_then(|f| first(&f.path));
        let shared = folder.filter(|folder| files.iter().all(|f| first(&f.path).as_ref() == Some(folder)));
        let only_file = if let [file] = files.as_slice() { Some(file.path.clone()) } else { None };
        Root { folder: shared, only_file }
    }
}

fn trackers(items: &[Arc<Item>]) -> BTreeMap<String, Vec<String>> {
    let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for item in items {
        for tracker in &item.torrent.trackers {
            all.entry(tracker.url.clone()).or_default().push(item.torrent.id.0.clone());
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::torrent::TorrentId;
    use crate::model::torrent_state::TorrentState;

    /// 檢查檔案時 `progress` 是檢查到哪裡：到 100% 也不代表下載完了。
    #[test]
    fn checking_progress_does_not_mean_finished() {
        let item = |state, completed_on| {
            let mut torrent = TorrentSnapshot::new(TorrentId("a".into()), "a", state);
            torrent.progress = 1.0;
            torrent.completed_on = completed_on;
            torrent.save_path = "/完成".into();
            torrent.download_path = "/未完成".into();
            Item { torrent, details: Default::default(), limits: Default::default(), root: Default::default() }
        };
        for state in [TorrentState::StoppedDownloading, TorrentState::CheckingDownloading] {
            let new = item(state, None);
            assert_eq!((new.is_finished(), new.base()), (false, "/未完成"), "{state:?}");
        }
        assert_eq!(item(TorrentState::StoppedUploading, Some(1)).base(), "/完成");
        // 完成過的重新檢查：檔案已經在儲存的資料夾。
        let mut again = item(TorrentState::CheckingUploading, Some(1));
        again.torrent.progress = 0.3;
        assert_eq!(again.base(), "/完成");
    }
}
