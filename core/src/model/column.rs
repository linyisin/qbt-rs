/*
 * qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * 本檔翻譯／改寫自 qBittorrent：
 *   src/gui/transferlistmodel.h / .cpp   （enum Column、headerData、displayValue、對齊）
 *   src/gui/transferlistsortmodel.cpp    （compare、lessThan 的主排序＋次排序）
 *   src/gui/transferlistwidget.cpp       （預設隱藏的欄位）
 * 欄位名稱採用 qBittorrent 官方繁體中文翻譯（src/lang/qbittorrent_zh_TW.ts）。
 *
 * 原始檔版權聲明：
 *   Bittorrent Client using Qt and libtorrent.
 *   Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
 *   Copyright (C) 2013  Nick Tiskov <daymansmail@gmail.com>
 *   Copyright (C) 2010  Christophe Dumez <chris@qbittorrent.org>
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

use std::cmp::Ordering;

use crate::format::{
    format_connected_total, format_duration, format_eta, format_progress, format_ratio,
    format_size, format_speed, format_speed_limit, format_timestamp, UnitSystem, INFINITE, NO_DATA,
};

use super::status_group::status_text;
use super::torrent::TorrentSnapshot;
use super::torrent_state::TorrentState;

/// torrent 列表的 38 個欄位，順序與 `TransferListModel::Column` 完全一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Column {
    QueuePosition,
    Name,
    Size,
    TotalSize,
    Progress,
    Status,
    Seeds,
    Peers,
    DlSpeed,
    UpSpeed,
    Eta,
    Ratio,
    Popularity,
    Category,
    Tags,
    AddDate,
    SeedDate,
    Tracker,
    DlLimit,
    UpLimit,
    AmountDownloaded,
    AmountUploaded,
    AmountDownloadedSession,
    AmountUploadedSession,
    AmountLeft,
    TimeElapsed,
    SavePath,
    Completed,
    RatioLimit,
    SeenCompleteDate,
    LastActivity,
    Availability,
    DownloadPath,
    InfoHashV1,
    InfoHashV2,
    Reannounce,
    Private,
    CreateDate,
}

/// 欄位內容的水平對齊。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Right,
}

impl Column {
    /// 欄位總數（`NB_COLUMNS`）。
    pub const COUNT: usize = 38;

    pub const ALL: [Column; Column::COUNT] = [
        Column::QueuePosition,
        Column::Name,
        Column::Size,
        Column::TotalSize,
        Column::Progress,
        Column::Status,
        Column::Seeds,
        Column::Peers,
        Column::DlSpeed,
        Column::UpSpeed,
        Column::Eta,
        Column::Ratio,
        Column::Popularity,
        Column::Category,
        Column::Tags,
        Column::AddDate,
        Column::SeedDate,
        Column::Tracker,
        Column::DlLimit,
        Column::UpLimit,
        Column::AmountDownloaded,
        Column::AmountUploaded,
        Column::AmountDownloadedSession,
        Column::AmountUploadedSession,
        Column::AmountLeft,
        Column::TimeElapsed,
        Column::SavePath,
        Column::Completed,
        Column::RatioLimit,
        Column::SeenCompleteDate,
        Column::LastActivity,
        Column::Availability,
        Column::DownloadPath,
        Column::InfoHashV1,
        Column::InfoHashV2,
        Column::Reannounce,
        Column::Private,
        Column::CreateDate,
    ];

    /// 在 `enum Column` 裡的索引。
    pub fn index(self) -> usize {
        self as usize
    }

    /// 表頭文字（qBittorrent 官方繁中翻譯；Tracker 依本專案慣例保留原文）。
    pub fn title(self) -> &'static str {
        match self {
            Column::QueuePosition => "#",
            Column::Name => "名稱",
            Column::Size => "大小",
            Column::TotalSize => "總大小",
            Column::Progress => "進度",
            Column::Status => "狀態",
            Column::Seeds => "種子",
            Column::Peers => "下載者",
            Column::DlSpeed => "下載速率",
            Column::UpSpeed => "上傳速率",
            Column::Eta => "預估剩餘時間",
            Column::Ratio => "分享率",
            Column::Popularity => "人氣",
            Column::Category => "分類",
            Column::Tags => "標籤",
            Column::AddDate => "增加於",
            Column::SeedDate => "完成於",
            Column::Tracker => "Tracker",
            Column::DlLimit => "下載限制",
            Column::UpLimit => "上傳限制",
            Column::AmountDownloaded => "已下載",
            Column::AmountUploaded => "已上傳",
            Column::AmountDownloadedSession => "工作階段已下載",
            Column::AmountUploadedSession => "工作階段已上傳",
            Column::AmountLeft => "剩餘",
            Column::TimeElapsed => "經過時間",
            Column::SavePath => "儲存路徑",
            Column::Completed => "已完成",
            Column::RatioLimit => "分享率限制",
            Column::SeenCompleteDate => "最後完整可見",
            Column::LastActivity => "最後活動",
            Column::Availability => "可得性",
            Column::DownloadPath => "不完整的儲存路徑",
            Column::InfoHashV1 => "資訊雜湊值 v1",
            Column::InfoHashV2 => "資訊雜湊值 v2",
            Column::Reannounce => "重新宣告於",
            Column::Private => "私人",
            Column::CreateDate => "建立於",
        }
    }

    /// 表頭的補充說明（tooltip）。
    pub fn header_tooltip(self) -> Option<&'static str> {
        match self {
            Column::Popularity => {
                Some("分享率 ÷ 活躍時間（以月為單位），表示這個 torrent 受歡迎的程度")
            }
            Column::QueuePosition => Some("佇列位置"),
            _ => None,
        }
    }

    /// 對齊方式。數字欄靠右（同 `Qt::AlignRight` 的那份清單）。
    /// 進度在 qBittorrent 是進度條；本專案把百分比當數字顯示，所以也靠右（CLAUDE.md §6）。
    pub fn align(self) -> Align {
        match self {
            Column::AmountDownloaded
            | Column::AmountUploaded
            | Column::AmountDownloadedSession
            | Column::AmountUploadedSession
            | Column::AmountLeft
            | Column::Completed
            | Column::Size
            | Column::TotalSize
            | Column::Eta
            | Column::Seeds
            | Column::Peers
            | Column::UpSpeed
            | Column::DlSpeed
            | Column::UpLimit
            | Column::DlLimit
            | Column::RatioLimit
            | Column::Ratio
            | Column::Popularity
            | Column::QueuePosition
            | Column::LastActivity
            | Column::Availability
            | Column::Reannounce
            | Column::Progress => Align::Right,
            _ => Align::Left,
        }
    }

    /// 是否為數字欄（要用等寬數字）。
    pub fn is_numeric(self) -> bool {
        self.align() == Align::Right
    }

    /// 首次啟動時是否顯示（`TransferListWidget` 建構時隱藏了 24 欄）。
    pub fn default_visible(self) -> bool {
        !matches!(
            self,
            Column::CreateDate
                | Column::AddDate
                | Column::SeedDate
                | Column::UpLimit
                | Column::DlLimit
                | Column::Tracker
                | Column::AmountDownloaded
                | Column::AmountUploaded
                | Column::AmountDownloadedSession
                | Column::AmountUploadedSession
                | Column::AmountLeft
                | Column::TimeElapsed
                | Column::SavePath
                | Column::DownloadPath
                | Column::InfoHashV1
                | Column::InfoHashV2
                | Column::Completed
                | Column::RatioLimit
                | Column::Popularity
                | Column::SeenCompleteDate
                | Column::LastActivity
                | Column::TotalSize
                | Column::Reannounce
                | Column::Private
        )
    }

    /// 名稱欄不能隱藏（`setColumnHidden(TR_NAME, false)`）。
    pub fn can_hide(self) -> bool {
        self != Column::Name
    }

    /// 儲存格內容太長時，滑鼠停留是否顯示完整內容（同 `Qt::ToolTipRole` 的清單）。
    pub fn cell_has_tooltip(self) -> bool {
        matches!(
            self,
            Column::Name
                | Column::Status
                | Column::Category
                | Column::Tags
                | Column::Tracker
                | Column::SavePath
                | Column::DownloadPath
                | Column::InfoHashV1
                | Column::InfoHashV2
        )
    }

    /// 儲存格顯示文字，對應 `TransferListModel::displayValue()`。
    /// 依 CLAUDE.md §6：沒有資料顯示 `—`，無限顯示 `∞`。
    pub fn display(self, t: &TorrentSnapshot, units: UnitSystem) -> String {
        match self {
            Column::Name => t.name.clone(),
            Column::QueuePosition => match t.queue_position {
                Some(p) => (p + 1).to_string(),
                None => "*".to_string(),
            },
            Column::Size => format_size(Some(t.wanted_size), units),
            Column::TotalSize => format_size(Some(t.total_size), units),
            Column::Progress => format_progress(t.progress),
            Column::Status => {
                if t.state == TorrentState::Error && !t.error_message.is_empty() {
                    format!("{}：{}", status_text(t.state), t.error_message)
                } else {
                    status_text(t.state).to_string()
                }
            }
            Column::Seeds => {
                format_connected_total(u64::from(t.seeds_connected), t.seeds_total.map(u64::from))
            }
            Column::Peers => format_connected_total(
                u64::from(t.leechers_connected),
                t.leechers_total.map(u64::from),
            ),
            Column::DlSpeed => format_speed(Some(t.download_rate), units),
            Column::UpSpeed => format_speed(Some(t.upload_rate), units),
            Column::Eta => format_eta(Some(t.eta_secs)),
            Column::Ratio => format_ratio(Some(t.ratio)),
            Column::RatioLimit => match t.ratio_limit {
                Some(limit) => format_ratio(Some(limit)),
                None => INFINITE.to_string(),
            },
            Column::Popularity => format_ratio(Some(t.popularity)),
            Column::Category => t.category.clone(),
            Column::Tags => t
                .tags
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            Column::CreateDate => format_timestamp(t.created_on),
            Column::AddDate => format_timestamp(t.added_on),
            Column::SeedDate => format_timestamp(t.completed_on),
            Column::SeenCompleteDate => format_timestamp(t.last_seen_complete),
            Column::Tracker => t.current_tracker.clone(),
            Column::DlLimit => format_speed_limit(t.download_limit, units),
            Column::UpLimit => format_speed_limit(t.upload_limit, units),
            Column::AmountDownloaded => format_size(Some(t.total_downloaded), units),
            Column::AmountUploaded => format_size(Some(t.total_uploaded), units),
            Column::AmountDownloadedSession => format_size(Some(t.session_downloaded), units),
            Column::AmountUploadedSession => format_size(Some(t.session_uploaded), units),
            Column::AmountLeft => format_size(Some(t.remaining_size), units),
            Column::TimeElapsed => {
                if t.seeding_time_secs == 0 {
                    format_duration(t.active_time_secs)
                } else {
                    format!(
                        "{}（已做種 {}）",
                        format_duration(t.active_time_secs),
                        format_duration(t.seeding_time_secs)
                    )
                }
            }
            Column::SavePath => t.save_path.clone(),
            Column::DownloadPath => t.download_path.clone(),
            Column::Completed => format_size(Some(t.completed_size), units),
            Column::LastActivity => match t.time_since_activity_secs {
                // 經過 0 秒時顯示成 1 秒前，同原始碼。
                Some(secs) => format!("{} 前", format_duration(secs.max(1))),
                None => INFINITE.to_string(),
            },
            Column::Availability => match t.availability {
                Some(v) if v >= 0.0 => format!("{v:.3}"),
                _ => NO_DATA.to_string(),
            },
            Column::InfoHashV1 => t
                .info_hash_v1
                .clone()
                .unwrap_or_else(|| NO_DATA.to_string()),
            Column::InfoHashV2 => t
                .info_hash_v2
                .clone()
                .unwrap_or_else(|| NO_DATA.to_string()),
            Column::Reannounce => format_duration(t.next_announce_secs),
            Column::Private => {
                if !t.has_metadata {
                    NO_DATA.to_string()
                } else if t.is_private {
                    "是".to_string()
                } else {
                    "否".to_string()
                }
            }
        }
    }

    /// 兩列在這一欄的大小關係，對應 `TransferListSortModel::compare()`。
    pub fn compare(self, a: &TorrentSnapshot, b: &TorrentSnapshot) -> Ordering {
        match self {
            Column::Category => natural_cmp(&a.category, &b.category),
            Column::DownloadPath => natural_cmp(&a.download_path, &b.download_path),
            Column::Name => natural_cmp(&a.name, &b.name),
            Column::SavePath => natural_cmp(&a.save_path, &b.save_path),
            Column::Tracker => natural_cmp(&a.current_tracker, &b.current_tracker),

            Column::InfoHashV1 => a.info_hash_v1.cmp(&b.info_hash_v1),
            Column::InfoHashV2 => a.info_hash_v2.cmp(&b.info_hash_v2),

            Column::Tags => {
                for (l, r) in a.tags.iter().zip(b.tags.iter()) {
                    let ord = natural_cmp(l, r);
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                a.tags.len().cmp(&b.tags.len())
            }

            Column::AmountDownloaded => a.total_downloaded.cmp(&b.total_downloaded),
            Column::AmountDownloadedSession => a.session_downloaded.cmp(&b.session_downloaded),
            Column::AmountLeft => a.remaining_size.cmp(&b.remaining_size),
            Column::AmountUploaded => a.total_uploaded.cmp(&b.total_uploaded),
            Column::AmountUploadedSession => a.session_uploaded.cmp(&b.session_uploaded),
            Column::Completed => a.completed_size.cmp(&b.completed_size),
            Column::Eta => a.eta_secs.cmp(&b.eta_secs),
            Column::LastActivity => valid_first(
                a.time_since_activity_secs,
                b.time_since_activity_secs,
                Ord::cmp,
            ),
            Column::Reannounce => a.next_announce_secs.cmp(&b.next_announce_secs),
            Column::Size => a.wanted_size.cmp(&b.wanted_size),
            Column::TimeElapsed => a.active_time_secs.cmp(&b.active_time_secs),
            Column::TotalSize => a.total_size.cmp(&b.total_size),

            Column::Availability => valid_first(a.availability, b.availability, f64::total_cmp),
            Column::Progress => a.progress.total_cmp(&b.progress),
            Column::Ratio => a.ratio.total_cmp(&b.ratio),
            Column::RatioLimit => valid_first(a.ratio_limit, b.ratio_limit, f64::total_cmp),
            Column::Popularity => a.popularity.total_cmp(&b.popularity),

            Column::Status => a.state.sort_key().cmp(&b.state.sort_key()),

            Column::CreateDate => valid_first(a.created_on, b.created_on, Ord::cmp),
            Column::AddDate => valid_first(a.added_on, b.added_on, Ord::cmp),
            Column::SeedDate => valid_first(a.completed_on, b.completed_on, Ord::cmp),
            Column::SeenCompleteDate => {
                valid_first(a.last_seen_complete, b.last_seen_complete, Ord::cmp)
            }

            Column::DlLimit => a.download_limit.cmp(&b.download_limit),
            Column::DlSpeed => a.download_rate.cmp(&b.download_rate),
            Column::QueuePosition => valid_first(a.queue_position, b.queue_position, Ord::cmp),
            Column::UpLimit => a.upload_limit.cmp(&b.upload_limit),
            Column::UpSpeed => a.upload_rate.cmp(&b.upload_rate),

            Column::Private => {
                let l = a.has_metadata.then_some(a.is_private);
                let r = b.has_metadata.then_some(b.is_private);
                valid_first(l, r, Ord::cmp)
            }

            // 已連線的數量優先，其次才比總數。
            Column::Peers => a
                .leechers_connected
                .cmp(&b.leechers_connected)
                .then_with(|| {
                    a.leechers_total
                        .unwrap_or(0)
                        .cmp(&b.leechers_total.unwrap_or(0))
                }),
            Column::Seeds => a
                .seeds_connected
                .cmp(&b.seeds_connected)
                .then_with(|| a.seeds_total.unwrap_or(0).cmp(&b.seeds_total.unwrap_or(0))),
        }
    }
}

/// 對應原始碼的 `customCompare`：有值的排在沒有值的前面；都沒有值視為相等。
fn valid_first<T: Copy>(a: Option<T>, b: Option<T>, cmp: impl Fn(&T, &T) -> Ordering) -> Ordering {
    match (a, b) {
        (Some(l), Some(r)) => cmp(&l, &r),
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
    }
}

/// 自然排序、不分大小寫（`Utils::Compare::NaturalCompare<Qt::CaseInsensitive>`）：
/// 連續的數字當成整數比較，所以 `第2集` 排在 `第10集` 前面。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    /// 開頭連續的數字（去掉前面的 0）與剩下的文字。
    fn number(text: &str) -> (&str, &str) {
        let end = text
            .bytes()
            .position(|c| !c.is_ascii_digit())
            .unwrap_or(text.len());
        (text[..end].trim_start_matches('0'), &text[end..])
    }
    // 每秒會比較幾萬次，所以不配置記憶體，ASCII 字元直接比。
    let (mut left, mut right) = (a, b);
    loop {
        let (Some(l), Some(r)) = (left.chars().next(), right.chars().next()) else {
            return left.len().cmp(&right.len());
        };
        if l.is_ascii_digit() && r.is_ascii_digit() {
            let ((ln, left_rest), (rn, right_rest)) = (number(left), number(right));
            let ord = ln.len().cmp(&rn.len()).then_with(|| ln.cmp(rn));
            if ord != Ordering::Equal {
                return ord;
            }
            (left, right) = (left_rest, right_rest);
        } else {
            let ord = if l.is_ascii() && r.is_ascii() {
                l.to_ascii_lowercase().cmp(&r.to_ascii_lowercase())
            } else {
                l.to_lowercase().cmp(r.to_lowercase())
            };
            if ord != Ordering::Equal {
                return ord;
            }
            (left, right) = (&left[l.len_utf8()..], &right[r.len_utf8()..]);
        }
    }
}

/// 排序設定：主欄位＋次欄位，對應 `TransferListSortModel` 的 `m_lastSortColumn`／`m_subSortColumn`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub column: Column,
    pub descending: bool,
    pub sub_column: Column,
    pub sub_descending: bool,
}

impl Default for SortSpec {
    /// qBittorrent 的預設次排序欄是名稱、遞增。
    fn default() -> Self {
        SortSpec {
            column: Column::Name,
            descending: false,
            sub_column: Column::Name,
            sub_descending: false,
        }
    }
}

impl SortSpec {
    /// 點擊表頭：同一欄就反轉方向；換欄時把原本的主排序降為次排序
    /// （對應 `TransferListSortModel::sort()`）。
    pub fn toggled(self, column: Column) -> SortSpec {
        if column == self.column {
            SortSpec {
                descending: !self.descending,
                ..self
            }
        } else {
            SortSpec {
                column,
                descending: false,
                sub_column: self.column,
                sub_descending: self.descending,
            }
        }
    }

    /// 最終順序（已套用遞增／遞減），對應 `lessThan()`：主欄位相等時用次欄位決定。
    pub fn ordering(&self, a: &TorrentSnapshot, b: &TorrentSnapshot) -> Ordering {
        let primary = self.column.compare(a, b);
        if primary != Ordering::Equal {
            return if self.descending {
                primary.reverse()
            } else {
                primary
            };
        }
        let sub = self.sub_column.compare(a, b);
        if self.sub_descending {
            sub.reverse()
        } else {
            sub
        }
    }

    /// 依設定排序；主、次欄位都相同時依 id 排，所以不論輸入順序（例如 HashMap 的走訪順序），結果都固定。
    pub fn sort(&self, rows: &mut [&TorrentSnapshot]) {
        rows.sort_unstable_by(|a, b| self.ordering(a, b).then_with(|| a.id.cmp(&b.id)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::test_support::snapshot;
    use crate::model::torrent_state::TorrentState::*;
    use std::collections::HashSet;

    #[test]
    fn there_are_38_columns_in_source_order() {
        assert_eq!(Column::ALL.len(), 38);
        for (i, c) in Column::ALL.iter().enumerate() {
            assert_eq!(c.index(), i, "{c:?} 的索引要等於在 enum 裡的位置");
        }
        assert_eq!(Column::QueuePosition.index(), 0);
        assert_eq!(Column::Name.index(), 1);
        assert_eq!(Column::Popularity.index(), 12);
        assert_eq!(Column::CreateDate.index(), 37);
    }

    #[test]
    fn titles_are_present() {
        for c in Column::ALL {
            assert!(!c.title().is_empty(), "{c:?}");
        }
        // 允許重名的只有「已完成」不在其中：每個表頭都要能分辨。
        let titles: HashSet<_> = Column::ALL.iter().map(|c| c.title()).collect();
        assert_eq!(titles.len(), 38);
    }

    #[test]
    fn default_visibility_matches_source() {
        let visible: Vec<_> = Column::ALL
            .iter()
            .copied()
            .filter(|c| c.default_visible())
            .collect();
        assert_eq!(
            visible,
            vec![
                Column::QueuePosition,
                Column::Name,
                Column::Size,
                Column::Progress,
                Column::Status,
                Column::Seeds,
                Column::Peers,
                Column::DlSpeed,
                Column::UpSpeed,
                Column::Eta,
                Column::Ratio,
                Column::Category,
                Column::Tags,
                Column::Availability,
            ]
        );
        assert!(!Column::Name.can_hide());
        assert!(Column::Size.can_hide());
    }

    #[test]
    fn numeric_columns_are_right_aligned() {
        let right = Column::ALL
            .iter()
            .filter(|c| c.align() == Align::Right)
            .count();
        // 原始碼 22 欄，加上本專案的進度欄。
        assert_eq!(right, 23);
        assert_eq!(Column::Name.align(), Align::Left);
        assert_eq!(Column::DlSpeed.align(), Align::Right);
        assert!(Column::Size.is_numeric());
        assert!(!Column::Status.is_numeric());
    }

    #[test]
    fn display_basic_values() {
        let mut t = snapshot("a", Downloading);
        t.name = "ubuntu-26.10-desktop-amd64.iso".into();
        t.queue_position = Some(0);
        t.wanted_size = 3 * 1024 * 1024 * 1024;
        t.progress = 0.4537;
        t.download_rate = 13_002_342;
        t.eta_secs = 192;
        t.seeds_connected = 12;
        t.seeds_total = Some(340);
        t.ratio = 0.5;
        t.tags.insert("linux".into());
        t.tags.insert("iso".into());

        let u = UnitSystem::Binary;
        assert_eq!(
            Column::Name.display(&t, u),
            "ubuntu-26.10-desktop-amd64.iso"
        );
        assert_eq!(Column::QueuePosition.display(&t, u), "1");
        assert_eq!(Column::Size.display(&t, u), "3.00 GiB");
        assert_eq!(Column::Progress.display(&t, u), "45.3%");
        assert_eq!(Column::Status.display(&t, u), "下載中");
        assert_eq!(Column::Seeds.display(&t, u), "12 (340)");
        assert_eq!(Column::Peers.display(&t, u), "0");
        assert_eq!(Column::DlSpeed.display(&t, u), "12.4 MiB/s");
        assert_eq!(Column::UpSpeed.display(&t, u), "0 B/s");
        assert_eq!(Column::Eta.display(&t, u), "3m 12s");
        assert_eq!(Column::Ratio.display(&t, u), "0.50");
        assert_eq!(Column::Tags.display(&t, u), "iso, linux");
        assert_eq!(
            Column::DlSpeed.display(&t, UnitSystem::Decimal),
            "13.0 MB/s"
        );
    }

    #[test]
    fn display_missing_and_infinite_values() {
        let mut t = snapshot("a", StoppedDownloading);
        t.has_metadata = false;
        let u = UnitSystem::Binary;
        assert_eq!(Column::QueuePosition.display(&t, u), "*");
        assert_eq!(Column::Eta.display(&t, u), "∞");
        assert_eq!(Column::RatioLimit.display(&t, u), "∞");
        assert_eq!(Column::DlLimit.display(&t, u), "∞");
        assert_eq!(Column::Availability.display(&t, u), "—");
        assert_eq!(Column::AddDate.display(&t, u), "—");
        assert_eq!(Column::InfoHashV2.display(&t, u), "—");
        assert_eq!(Column::Private.display(&t, u), "—");
        assert_eq!(Column::LastActivity.display(&t, u), "∞");

        t.has_metadata = true;
        assert_eq!(Column::Private.display(&t, u), "否");
        t.is_private = true;
        assert_eq!(Column::Private.display(&t, u), "是");
        t.ratio = 9999.0;
        assert_eq!(Column::Ratio.display(&t, u), "∞");
        t.time_since_activity_secs = Some(0);
        assert_eq!(Column::LastActivity.display(&t, u), "1s 前");
        t.availability = Some(1.5);
        assert_eq!(Column::Availability.display(&t, u), "1.500");
    }

    #[test]
    fn display_error_and_elapsed() {
        let mut t = snapshot("a", Error);
        t.error_message = "磁碟空間不足".into();
        let u = UnitSystem::Binary;
        assert_eq!(Column::Status.display(&t, u), "錯誤：磁碟空間不足");

        t.active_time_secs = 279;
        assert_eq!(Column::TimeElapsed.display(&t, u), "4m 39s");
        t.seeding_time_secs = 190;
        assert_eq!(
            Column::TimeElapsed.display(&t, u),
            "4m 39s（已做種 3m 10s）"
        );
    }

    #[test]
    fn every_column_displays_and_compares() {
        let a = snapshot("a", Downloading);
        let b = snapshot("b", Uploading);
        for c in Column::ALL {
            let _ = c.display(&a, UnitSystem::Binary);
            assert_eq!(
                c.compare(&a, &a),
                Ordering::Equal,
                "{c:?} 自己跟自己比要相等"
            );
            assert_eq!(
                c.compare(&a, &b),
                c.compare(&b, &a).reverse(),
                "{c:?} 要反對稱"
            );
        }
    }

    #[test]
    fn natural_compare() {
        assert_eq!(natural_cmp("第2集", "第10集"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file9"), Ordering::Greater);
        assert_eq!(natural_cmp("File", "file"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "B"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "abcd"), Ordering::Less);
        assert_eq!(natural_cmp("x007", "x7"), Ordering::Equal);
        assert_eq!(natural_cmp("", ""), Ordering::Equal);
        assert_eq!(natural_cmp("", "a"), Ordering::Less);
    }

    #[test]
    fn compare_puts_missing_values_last() {
        let mut a = snapshot("a", Downloading);
        let mut b = snapshot("b", Downloading);
        a.queue_position = Some(5);
        b.queue_position = None;
        assert_eq!(Column::QueuePosition.compare(&a, &b), Ordering::Less);

        a.added_on = None;
        b.added_on = Some(100);
        assert_eq!(Column::AddDate.compare(&a, &b), Ordering::Greater);

        a.availability = None;
        b.availability = None;
        assert_eq!(Column::Availability.compare(&a, &b), Ordering::Equal);
    }

    #[test]
    fn compare_seeds_prefers_connected_count() {
        let mut a = snapshot("a", Downloading);
        let mut b = snapshot("b", Downloading);
        a.seeds_connected = 1;
        a.seeds_total = Some(999);
        b.seeds_connected = 2;
        b.seeds_total = Some(3);
        assert_eq!(Column::Seeds.compare(&a, &b), Ordering::Less);
        b.seeds_connected = 1;
        assert_eq!(Column::Seeds.compare(&a, &b), Ordering::Greater);
    }

    #[test]
    fn status_sorts_by_enum_order() {
        let a = snapshot("a", ForcedDownloading);
        let b = snapshot("b", Error);
        assert_eq!(Column::Status.compare(&a, &b), Ordering::Less);
    }

    #[test]
    fn sort_spec_uses_sub_column_on_ties() {
        let mut a = snapshot("a", Downloading);
        let mut b = snapshot("b", Downloading);
        let mut c = snapshot("c", Uploading);
        a.name = "乙".into();
        b.name = "甲".into();
        c.name = "丙".into();

        // 主排序：狀態遞增；次排序：名稱遞減。
        let spec = SortSpec {
            column: Column::Status,
            descending: false,
            sub_column: Column::Name,
            sub_descending: true,
        };
        let mut rows = vec![&a, &b, &c];
        spec.sort(&mut rows);
        let names: Vec<_> = rows.iter().map(|t| t.name.as_str()).collect();
        // Downloading(1) 在 Uploading(6) 前面；同狀態內名稱遞減（甲 U+7532 > 乙 U+4E59）。
        assert_eq!(names, vec!["甲", "乙", "丙"]);

        let desc = SortSpec {
            descending: true,
            ..spec
        };
        let mut rows = vec![&a, &b, &c];
        desc.sort(&mut rows);
        assert_eq!(rows[0].name, "丙");
    }

    #[test]
    fn sort_breaks_full_ties_by_id() {
        let a = snapshot("a", Downloading);
        let b = snapshot("b", Downloading);
        let c = snapshot("c", Downloading);
        let spec = SortSpec {
            column: Column::Status,
            descending: true,
            ..SortSpec::default()
        };
        for mut rows in [vec![&c, &a, &b], vec![&b, &c, &a], vec![&a, &b, &c]] {
            spec.sort(&mut rows);
            let ids: Vec<_> = rows.iter().map(|t| t.id.as_str()).collect();
            assert_eq!(ids, vec!["a", "b", "c"]);
        }
    }

    #[test]
    fn toggling_sort_column() {
        let s = SortSpec::default();
        assert_eq!(s.column, Column::Name);

        let same = s.toggled(Column::Name);
        assert!(same.descending);
        assert_eq!(same.sub_column, Column::Name);

        let other = same.toggled(Column::Size);
        assert_eq!(other.column, Column::Size);
        assert!(!other.descending);
        assert_eq!(other.sub_column, Column::Name);
        assert!(other.sub_descending, "原本的主排序方向要保留成次排序方向");
    }
}
