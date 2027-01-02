// qbt-rs — 資料模型（與 GUI、引擎都無關的純資料與規則）
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod column;
pub mod file_sort;
pub mod filter;
pub mod pieces;
pub mod search;
pub mod share_limits;
pub mod speed_schedule;
pub mod status_group;
pub mod torrent;
pub mod torrent_state;

pub use column::{natural_cmp, Align, Column, SortSpec};
pub use file_sort::{FileColumn, FileSort, PreviewFile};
pub use filter::{tracker_host_of, StatusFilter, TorrentFilter};
pub use status_group::{StatusGroup, StatusIcon};
pub use torrent::{
    ConnectionStatus, DownloadPriority, FileEntry, PeerInfo, SessionStats, TorrentDetails, TorrentId, TorrentSnapshot,
    TrackerEndpoint, TrackerEntry, TrackerState, WebSeedEntry, WebSeedState, MAX_RATIO,
};
pub use torrent_state::{derive_state, StateInputs, TorrentState};

/// 單元測試共用的輔助函式。
#[cfg(test)]
pub(crate) mod test_support {
    use super::{TorrentId, TorrentSnapshot, TorrentState};

    /// 建立一筆只有 id 與狀態、其餘皆為預設值的快照。
    pub fn snapshot(id: &str, state: TorrentState) -> TorrentSnapshot {
        TorrentSnapshot::new(TorrentId::from(id), id, state)
    }
}
