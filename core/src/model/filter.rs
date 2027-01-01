/*
 * qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * 本檔翻譯自 qBittorrent 的 src/base/torrentfilter.h 與 torrentfilter.cpp。
 *
 * 原始檔版權聲明：
 *   Bittorrent Client using Qt and libtorrent.
 *   Copyright (C) 2014-2025  Vladimir Golovnev <glassez@yandex.ru>
 *
 *   This program is free software; you can redistribute it and/or
 *   modify it under the terms of the GNU General Public License
 *   as published by the Free Software Foundation; either version 2
 *   of the License, or (at your option) any later version.
 *
 *   In addition, as a special exception, the copyright holders give permission to
 *   link this program with the OpenSSL project's "OpenSSL" library (or with
 *   modified versions of it that use the same license as the "OpenSSL" library),
 *   and distribute the linked executables.
 *
 * Rust 改寫：qbt-rs 作者，2026。
 */

use std::collections::HashSet;

use super::torrent::{AnnounceStatus, TorrentId, TorrentSnapshot, TrackerState};

/// 側欄「狀態」篩選的類型，對應 `TorrentFilter::Status`（順序同原始碼）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusFilter {
    #[default]
    All,
    Downloading,
    Seeding,
    Completed,
    Running,
    Stopped,
    Active,
    Inactive,
    Stalled,
    StalledUploading,
    StalledDownloading,
    Checking,
    Moving,
    Errored,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 14] = [
        StatusFilter::All,
        StatusFilter::Downloading,
        StatusFilter::Seeding,
        StatusFilter::Completed,
        StatusFilter::Running,
        StatusFilter::Stopped,
        StatusFilter::Active,
        StatusFilter::Inactive,
        StatusFilter::Stalled,
        StatusFilter::StalledUploading,
        StatusFilter::StalledDownloading,
        StatusFilter::Checking,
        StatusFilter::Moving,
        StatusFilter::Errored,
    ];

    /// 側欄顯示的名稱。
    pub fn label(self) -> &'static str {
        match self {
            StatusFilter::All => "全部",
            StatusFilter::Downloading => "下載中",
            StatusFilter::Seeding => "做種中",
            StatusFilter::Completed => "已完成",
            StatusFilter::Running => "執行中",
            StatusFilter::Stopped => "已停止",
            StatusFilter::Active => "活躍",
            StatusFilter::Inactive => "不活躍",
            StatusFilter::Stalled => "停滯",
            StatusFilter::StalledUploading => "停滯（上傳）",
            StatusFilter::StalledDownloading => "停滯（下載）",
            StatusFilter::Checking => "檢查中",
            StatusFilter::Moving => "搬移中",
            StatusFilter::Errored => "錯誤",
        }
    }

    /// 對應 `TorrentFilter::matchStatus()`。
    pub fn matches(self, torrent: &TorrentSnapshot) -> bool {
        use super::torrent_state::TorrentState;
        let state = torrent.state;
        match self {
            StatusFilter::All => true,
            StatusFilter::Downloading => state.is_downloading(),
            StatusFilter::Seeding => state.is_uploading(),
            StatusFilter::Completed => state.is_completed(),
            StatusFilter::Stopped => torrent.stopped,
            StatusFilter::Running => torrent.is_running(),
            StatusFilter::Active => torrent.is_active(),
            StatusFilter::Inactive => !torrent.is_active(),
            StatusFilter::Stalled => state.is_stalled(),
            StatusFilter::StalledUploading => state == TorrentState::StalledUploading,
            StatusFilter::StalledDownloading => state == TorrentState::StalledDownloading,
            StatusFilter::Checking => state.is_checking(),
            StatusFilter::Moving => state.is_moving(),
            StatusFilter::Errored => state.is_errored(),
        }
    }
}

/// 對應 `TorrentFilter`。各條件為 `None` 時代表「不限」（原始碼的 `AnyXxx`）。
///
/// - `category`：`Some("")` 代表「未分類」。
/// - `tag`：`Some("")` 代表「無標籤」。
/// - `tracker_host`：`Some("")` 代表「沒有 tracker」。
/// - `announce_status`：`Some(NO_PROBLEM)` 代表「沒有任何宣告問題」。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TorrentFilter {
    pub status: StatusFilter,
    pub id_set: Option<HashSet<TorrentId>>,
    pub category: Option<String>,
    pub tag: Option<String>,
    pub private: Option<bool>,
    pub tracker_host: Option<String>,
    pub announce_status: Option<AnnounceStatus>,
}

impl TorrentFilter {
    /// 對應 `TorrentFilter::match()`：所有條件都要符合。
    pub fn matches(&self, torrent: &TorrentSnapshot) -> bool {
        self.status.matches(torrent)
            && self.match_hash(torrent)
            && self.match_category(torrent)
            && self.match_tag(torrent)
            && self.match_private(torrent)
            && self.match_tracker(torrent)
    }

    fn match_hash(&self, torrent: &TorrentSnapshot) -> bool {
        match &self.id_set {
            None => true,
            Some(set) => set.contains(&torrent.id),
        }
    }

    fn match_category(&self, torrent: &TorrentSnapshot) -> bool {
        match &self.category {
            None => true,
            Some(category) => torrent.belongs_to_category(category),
        }
    }

    fn match_tag(&self, torrent: &TorrentSnapshot) -> bool {
        match &self.tag {
            None => true,
            // 空字串是特殊值：篩選沒有任何標籤的 torrent。
            Some(tag) if tag.is_empty() => torrent.tags.is_empty(),
            Some(tag) => torrent.tags.contains(tag),
        }
    }

    fn match_private(&self, torrent: &TorrentSnapshot) -> bool {
        match self.private {
            None => true,
            Some(private) => private == torrent.is_private,
        }
    }

    fn match_tracker(&self, torrent: &TorrentSnapshot) -> bool {
        let Some(tracker_host) = &self.tracker_host else {
            let Some(test) = self.announce_status else {
                return true;
            };
            let status = torrent.announce_status();
            if test.is_empty() {
                return status.is_empty();
            }
            return status.intersects(test);
        };

        // 沒有 tracker 的 torrent。
        if tracker_host.is_empty() {
            return torrent.trackers.is_empty() && self.announce_status.is_none();
        }

        torrent.trackers.iter().any(|tracker| {
            if &tracker_host_of(&tracker.url) != tracker_host {
                return false;
            }
            let Some(test) = self.announce_status else {
                return true;
            };
            match tracker.state {
                TrackerState::Working => {
                    if tracker.has_warning_message() {
                        test.contains(AnnounceStatus::HAS_WARNING)
                    } else {
                        test.is_empty()
                    }
                }
                TrackerState::NotWorking | TrackerState::Unreachable => {
                    test.contains(AnnounceStatus::HAS_OTHER_ERROR)
                }
                TrackerState::TrackerError => test.contains(AnnounceStatus::HAS_TRACKER_ERROR),
                TrackerState::NotContacted => false,
            }
        })
    }
}

/// 對應 `getTrackerHost()`：取出網址的主機名稱；解析失敗就原樣回傳。
///
/// 原始碼用 `QUrl(url).host()`。這裡手動解析 `scheme://[user@]host[:port]/…`，
/// IPv6 位址去掉中括號（推測與 QUrl 行為一致，未對照 Qt 原始碼驗證）。
pub fn tracker_host_of(url: &str) -> String {
    let Some((_, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);

    let host = if let Some(stripped) = host_port.strip_prefix('[') {
        // IPv6：`[::1]:6969`
        stripped.split(']').next().unwrap_or("")
    } else {
        host_port.rsplit_once(':').map_or(host_port, |(h, port)| {
            if port.chars().all(|c| c.is_ascii_digit()) {
                h
            } else {
                host_port
            }
        })
    };

    if host.is_empty() {
        url.to_string()
    } else {
        host.to_ascii_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_support::snapshot;
    use crate::model::torrent::{TrackerEndpoint, TrackerEntry};
    use crate::model::torrent_state::TorrentState::{self, *};

    fn matching(filter: StatusFilter, stopped: bool, rates: (u64, u64)) -> Vec<TorrentState> {
        TorrentState::ALL
            .iter()
            .copied()
            .filter(|state| {
                let mut t = snapshot("a", *state);
                t.stopped = stopped;
                t.download_rate = rates.0;
                t.upload_rate = rates.1;
                filter.matches(&t)
            })
            .collect()
    }

    #[test]
    fn there_are_14_status_filters() {
        assert_eq!(StatusFilter::ALL.len(), 14);
        assert_eq!(StatusFilter::default(), StatusFilter::All);
    }

    #[test]
    fn all_matches_every_state() {
        assert_eq!(matching(StatusFilter::All, false, (0, 0)).len(), 19);
    }

    #[test]
    fn state_based_filters() {
        assert_eq!(
            matching(StatusFilter::Downloading, false, (0, 0)),
            vec![
                ForcedDownloading,
                Downloading,
                ForcedDownloadingMetadata,
                DownloadingMetadata,
                StalledDownloading,
                QueuedDownloading,
                CheckingDownloading,
                StoppedDownloading,
            ]
        );
        assert_eq!(
            matching(StatusFilter::Seeding, false, (0, 0)),
            vec![
                ForcedUploading,
                Uploading,
                StalledUploading,
                QueuedUploading,
                CheckingUploading
            ]
        );
        assert_eq!(
            matching(StatusFilter::Completed, false, (0, 0)),
            vec![
                ForcedUploading,
                Uploading,
                StalledUploading,
                QueuedUploading,
                CheckingUploading,
                StoppedUploading,
            ]
        );
        assert_eq!(
            matching(StatusFilter::Stalled, false, (0, 0)),
            vec![StalledDownloading, StalledUploading]
        );
        assert_eq!(
            matching(StatusFilter::StalledUploading, false, (0, 0)),
            vec![StalledUploading]
        );
        assert_eq!(
            matching(StatusFilter::StalledDownloading, false, (0, 0)),
            vec![StalledDownloading]
        );
        assert_eq!(
            matching(StatusFilter::Checking, false, (0, 0)),
            vec![CheckingResumeData, CheckingUploading, CheckingDownloading]
        );
        assert_eq!(matching(StatusFilter::Moving, false, (0, 0)), vec![Moving]);
        assert_eq!(
            matching(StatusFilter::Errored, false, (0, 0)),
            vec![MissingFiles, Error]
        );
    }

    #[test]
    fn stopped_and_running_use_the_flag_not_the_state() {
        // 旗標為「已停止」時，不論狀態是什麼都算 Stopped（例如錯誤且已停止）。
        assert_eq!(matching(StatusFilter::Stopped, true, (0, 0)).len(), 19);
        assert_eq!(matching(StatusFilter::Running, true, (0, 0)).len(), 0);
        assert_eq!(matching(StatusFilter::Stopped, false, (0, 0)).len(), 0);
        assert_eq!(matching(StatusFilter::Running, false, (0, 0)).len(), 19);
    }

    #[test]
    fn active_and_inactive_use_rates() {
        assert_eq!(matching(StatusFilter::Active, false, (0, 0)).len(), 0);
        assert_eq!(matching(StatusFilter::Inactive, false, (0, 0)).len(), 19);
        assert_eq!(matching(StatusFilter::Active, false, (1, 0)).len(), 19);
        assert_eq!(matching(StatusFilter::Active, false, (0, 1)).len(), 19);
        assert_eq!(matching(StatusFilter::Inactive, false, (0, 1)).len(), 0);
    }

    #[test]
    fn category_filter_includes_subcategories() {
        let mut t = snapshot("a", Downloading);
        t.category = "影片/電影".into();

        let f = |c: &str| TorrentFilter {
            category: Some(c.into()),
            ..Default::default()
        };
        assert!(f("影片/電影").matches(&t));
        assert!(f("影片").matches(&t));
        assert!(!f("影").matches(&t), "只是字首相同不算子分類");
        assert!(!f("影片/電影/4K").matches(&t));
        assert!(!f("").matches(&t), "空字串只符合未分類");

        t.category.clear();
        assert!(f("").matches(&t));
        assert!(!f("影片").matches(&t));
        assert!(TorrentFilter::default().matches(&t));
    }

    #[test]
    fn tag_filter() {
        let mut t = snapshot("a", Downloading);
        let f = |tag: &str| TorrentFilter {
            tag: Some(tag.into()),
            ..Default::default()
        };

        assert!(f("").matches(&t), "空字串符合無標籤");
        assert!(!f("linux").matches(&t));

        t.tags.insert("linux".into());
        t.tags.insert("iso".into());
        assert!(f("linux").matches(&t));
        assert!(!f("").matches(&t));
        assert!(!f("lin").matches(&t));
    }

    #[test]
    fn id_and_private_filters() {
        let mut t = snapshot("abc", Downloading);
        let mut ids = HashSet::new();
        ids.insert(TorrentId::from("abc"));
        assert!(TorrentFilter {
            id_set: Some(ids.clone()),
            ..Default::default()
        }
        .matches(&t));
        t.id = TorrentId::from("zzz");
        assert!(!TorrentFilter {
            id_set: Some(ids),
            ..Default::default()
        }
        .matches(&t));

        t.is_private = true;
        assert!(TorrentFilter {
            private: Some(true),
            ..Default::default()
        }
        .matches(&t));
        assert!(!TorrentFilter {
            private: Some(false),
            ..Default::default()
        }
        .matches(&t));
    }

    fn tracker(url: &str, state: TrackerState) -> TrackerEntry {
        TrackerEntry {
            url: url.into(),
            state,
            ..Default::default()
        }
    }

    #[test]
    fn tracker_host_filter() {
        let mut t = snapshot("a", Downloading);
        let host = |h: &str| TorrentFilter {
            tracker_host: Some(h.into()),
            ..Default::default()
        };

        assert!(host("").matches(&t), "空字串符合沒有 tracker 的 torrent");
        assert!(!host("tracker.example.org").matches(&t));

        t.trackers.push(tracker(
            "udp://tracker.example.org:6969/announce",
            TrackerState::Working,
        ));
        assert!(host("tracker.example.org").matches(&t));
        assert!(!host("other.example.org").matches(&t));
        assert!(!host("").matches(&t));
    }

    #[test]
    fn announce_status_filter_without_host() {
        let mut t = snapshot("a", Downloading);
        let st = |s| TorrentFilter {
            announce_status: Some(s),
            ..Default::default()
        };

        assert!(st(AnnounceStatus::NO_PROBLEM).matches(&t));
        assert!(!st(AnnounceStatus::HAS_TRACKER_ERROR).matches(&t));

        t.trackers.push(tracker(
            "http://a.example/announce",
            TrackerState::TrackerError,
        ));
        assert!(!st(AnnounceStatus::NO_PROBLEM).matches(&t));
        assert!(st(AnnounceStatus::HAS_TRACKER_ERROR).matches(&t));
        assert!(st(AnnounceStatus::HAS_TRACKER_ERROR | AnnounceStatus::HAS_WARNING).matches(&t));
        assert!(!st(AnnounceStatus::HAS_OTHER_ERROR).matches(&t));
    }

    #[test]
    fn announce_status_filter_with_host() {
        let mut t = snapshot("a", Downloading);
        t.trackers.push(tracker(
            "http://good.example/announce",
            TrackerState::Working,
        ));
        t.trackers.push(tracker(
            "http://bad.example/announce",
            TrackerState::Unreachable,
        ));
        t.trackers.push(tracker(
            "http://new.example/announce",
            TrackerState::NotContacted,
        ));
        let mut warn = tracker("http://warn.example/announce", TrackerState::Working);
        warn.endpoints.push(TrackerEndpoint {
            name: "ep".into(),
            bt_version: 1,
            state: TrackerState::Working,
            message: "警告".into(),
        });
        t.trackers.push(warn);

        let f = |h: &str, s| TorrentFilter {
            tracker_host: Some(h.into()),
            announce_status: Some(s),
            ..Default::default()
        };
        assert!(f("good.example", AnnounceStatus::NO_PROBLEM).matches(&t));
        assert!(!f("good.example", AnnounceStatus::HAS_WARNING).matches(&t));
        assert!(f("warn.example", AnnounceStatus::HAS_WARNING).matches(&t));
        assert!(!f("warn.example", AnnounceStatus::NO_PROBLEM).matches(&t));
        assert!(f("bad.example", AnnounceStatus::HAS_OTHER_ERROR).matches(&t));
        assert!(!f("bad.example", AnnounceStatus::HAS_TRACKER_ERROR).matches(&t));
        assert!(
            !f("new.example", AnnounceStatus::NO_PROBLEM).matches(&t),
            "尚未聯絡的不符合任何宣告狀態"
        );
        // 「沒有 tracker」加上宣告狀態條件時一律不符合。
        let mut empty = snapshot("b", Downloading);
        empty.trackers.clear();
        assert!(!f("", AnnounceStatus::NO_PROBLEM).matches(&empty));
    }

    #[test]
    fn conditions_are_combined_with_and() {
        let mut t = snapshot("a", Uploading);
        t.category = "linux".into();
        t.tags.insert("iso".into());
        let f = TorrentFilter {
            status: StatusFilter::Seeding,
            category: Some("linux".into()),
            tag: Some("iso".into()),
            ..Default::default()
        };
        assert!(f.matches(&t));
        assert!(!TorrentFilter {
            status: StatusFilter::Downloading,
            ..f.clone()
        }
        .matches(&t));
        assert!(!TorrentFilter {
            tag: Some("other".into()),
            ..f
        }
        .matches(&t));
    }

    #[test]
    fn tracker_host_parsing() {
        assert_eq!(
            tracker_host_of("udp://tracker.example.org:6969/announce"),
            "tracker.example.org"
        );
        assert_eq!(
            tracker_host_of("https://Tracker.Example.org/announce?x=1"),
            "tracker.example.org"
        );
        assert_eq!(
            tracker_host_of("http://user:pw@host.example:80/a"),
            "host.example"
        );
        assert_eq!(
            tracker_host_of("udp://[2001:db8::1]:6969/announce"),
            "2001:db8::1"
        );
        assert_eq!(tracker_host_of("http://127.0.0.1/announce"), "127.0.0.1");
        // 解析不出主機時原樣回傳。
        assert_eq!(tracker_host_of("not a url"), "not a url");
        assert_eq!(tracker_host_of("** [DHT] **"), "** [DHT] **");
    }
}
