// qbt-rs — 檔案清單（「內容」分頁與新增對話框）的排序
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 規則改寫自 qBittorrent src/gui/torrentcontentfiltermodel.cpp（TorrentContentFilterModel::lessThan）：
//   Copyright (C) 2022-2026  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006-2012  Christophe Dumez <chris@qbittorrent.org>
//   GPL-2.0-or-later，含 OpenSSL 連結例外。
//
// qBittorrent 顯示成樹，同一層的資料夾在檔案前面，名稱用自然排序。這裡是平的清單，名稱欄照樹展開
// 後的順序排，所以同一個資料夾的檔案會在一起。

use std::cmp::Ordering;

use super::{natural_cmp, FileEntry};

/// 新增前預覽的一個檔案。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewFile {
    /// 檔案編號（新增時 `AddRequest::only_files` 用）。
    pub index: usize,
    /// torrent 內的相對路徑，以 `/` 分隔。
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileColumn {
    Name,
    Size,
    Progress,
    Priority,
    Remaining,
    Availability,
}

impl FileColumn {
    pub const ALL: [FileColumn; 6] = [
        FileColumn::Name,
        FileColumn::Size,
        FileColumn::Progress,
        FileColumn::Priority,
        FileColumn::Remaining,
        FileColumn::Availability,
    ];

    pub fn title(self) -> &'static str {
        match self {
            FileColumn::Name => "名稱",
            FileColumn::Size => "大小",
            FileColumn::Progress => "進度",
            FileColumn::Priority => "下載優先度",
            FileColumn::Remaining => "剩餘",
            FileColumn::Availability => "可得性",
        }
    }
}

/// 檔案清單裡可以比較的一列。
pub trait FileRow {
    fn index(&self) -> usize;
    fn path(&self) -> &str;
    fn size(&self) -> u64;
    /// 名稱與大小以外的欄位；沒有這些資料的清單視為相同。
    fn compare_other(&self, _other: &Self, _column: FileColumn) -> Ordering {
        Ordering::Equal
    }
}

impl FileRow for PreviewFile {
    fn index(&self) -> usize {
        self.index
    }
    fn path(&self) -> &str {
        &self.path
    }
    fn size(&self) -> u64 {
        self.size
    }
}

impl FileRow for FileEntry {
    fn index(&self) -> usize {
        self.index
    }
    fn path(&self) -> &str {
        &self.path
    }
    fn size(&self) -> u64 {
        self.size
    }
    fn compare_other(&self, other: &Self, column: FileColumn) -> Ordering {
        match column {
            FileColumn::Name | FileColumn::Size => Ordering::Equal,
            FileColumn::Progress => self.progress.total_cmp(&other.progress),
            FileColumn::Priority => (self.priority as i32).cmp(&(other.priority as i32)),
            FileColumn::Remaining => self.remaining.cmp(&other.remaining),
            // 沒有資料的當成最小。
            FileColumn::Availability => self
                .availability
                .unwrap_or(-1.0)
                .total_cmp(&other.availability.unwrap_or(-1.0)),
        }
    }
}

/// 檔案清單目前的排序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileSort {
    pub column: FileColumn,
    pub descending: bool,
}

impl Default for FileSort {
    /// 同 qBittorrent：依名稱遞增。
    fn default() -> Self {
        FileSort {
            column: FileColumn::Name,
            descending: false,
        }
    }
}

impl FileSort {
    /// 點擊表頭：同一欄就反轉方向，換欄從遞增開始。
    pub fn toggled(self, column: FileColumn) -> FileSort {
        FileSort {
            column,
            descending: column == self.column && !self.descending,
        }
    }

    /// 排序；相同的再依名稱、最後依檔案編號，所以每次更新的順序都固定。
    pub fn sort<T: FileRow>(self, files: &mut [T]) {
        files.sort_by(|a, b| {
            let by_column = match self.column {
                FileColumn::Name => compare_paths(a.path(), b.path()),
                FileColumn::Size => a.size().cmp(&b.size()),
                other => a.compare_other(b, other),
            };
            let by_column = if self.descending {
                by_column.reverse()
            } else {
                by_column
            };
            by_column
                .then_with(|| compare_paths(a.path(), b.path()))
                .then_with(|| a.index().cmp(&b.index()))
        });
    }
}

/// 樹展開後的先後：逐層比較名稱，同一層的資料夾在檔案前面。
fn compare_paths(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        match (a.split_once('/'), b.split_once('/')) {
            (Some((folder_a, rest_a)), Some((folder_b, rest_b))) => {
                // 自然排序視為相同（例如只差大小寫）的還是不同的資料夾，不能混在一起。
                let order = natural_cmp(folder_a, folder_b).then_with(|| folder_a.cmp(folder_b));
                if order != Ordering::Equal {
                    return order;
                }
                (a, b) = (rest_a, rest_b);
            }
            (Some(_), None) => return Ordering::Less,
            (None, Some(_)) => return Ordering::Greater,
            (None, None) => return natural_cmp(a, b).then_with(|| a.cmp(b)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DownloadPriority;

    fn preview(files: &[(&str, u64)]) -> Vec<PreviewFile> {
        files
            .iter()
            .enumerate()
            .map(|(index, (path, size))| PreviewFile {
                index,
                path: path.to_string(),
                size: *size,
            })
            .collect()
    }

    fn paths<T: FileRow>(files: &[T]) -> Vec<&str> {
        files.iter().map(|f| f.path()).collect()
    }

    #[test]
    fn names_are_sorted_naturally_and_folders_come_first() {
        let mut files = preview(&[
            ("Show EP10.mkv", 1),
            ("CDs/b.flac", 1),
            ("Show EP2.mkv", 1),
            ("cds/x.flac", 1),
            ("Bonus/Disc 10/a.mkv", 1),
            ("CDs/a.flac", 1),
            ("Bonus/z.mkv", 1),
            ("Bonus/Disc 9/a.mkv", 1),
            ("Another EP1.mkv", 1),
        ]);
        let ascending = [
            "Bonus/Disc 9/a.mkv",
            "Bonus/Disc 10/a.mkv",
            "Bonus/z.mkv",
            "CDs/a.flac",
            "CDs/b.flac",
            "cds/x.flac",
            "Another EP1.mkv",
            "Show EP2.mkv",
            "Show EP10.mkv",
        ];
        FileSort::default().sort(&mut files);
        assert_eq!(paths(&files), ascending);
        FileSort::default()
            .toggled(FileColumn::Name)
            .sort(&mut files);
        assert!(paths(&files).into_iter().rev().eq(ascending));
    }

    #[test]
    fn equal_sizes_keep_the_order_of_names() {
        let mut files = preview(&[("c", 5), ("b", 7), ("a", 5), ("d", 1)]);
        let by_size = FileSort::default().toggled(FileColumn::Size);
        by_size.sort(&mut files);
        assert_eq!(paths(&files), ["d", "a", "c", "b"]);
        by_size.toggled(FileColumn::Size).sort(&mut files);
        assert_eq!(
            paths(&files),
            ["b", "a", "c", "d"],
            "由大到小時，一樣大的還是依名稱"
        );
    }

    #[test]
    fn clicking_headers() {
        let sort = FileSort::default().toggled(FileColumn::Size);
        assert_eq!(
            sort,
            FileSort {
                column: FileColumn::Size,
                descending: false
            }
        );
        assert!(sort.toggled(FileColumn::Size).descending);
        assert_eq!(
            sort.toggled(FileColumn::Size).toggled(FileColumn::Name),
            FileSort::default()
        );
    }

    #[test]
    fn every_column_of_the_content_tab() {
        let file = |path: &str, progress, priority, remaining, availability| FileEntry {
            index: 0,
            path: path.to_string(),
            size: 10,
            progress,
            priority,
            remaining,
            availability,
        };
        let mut files = vec![
            file("a", 0.5, DownloadPriority::High, 3, Some(0.2)),
            file("b", 0.1, DownloadPriority::Normal, 9, None),
            file("c", 1.0, DownloadPriority::Ignored, 0, Some(1.0)),
        ];
        for (column, expected) in [
            (FileColumn::Progress, ["b", "a", "c"]),
            (FileColumn::Priority, ["c", "b", "a"]),
            (FileColumn::Remaining, ["c", "a", "b"]),
            (FileColumn::Availability, ["b", "a", "c"]),
        ] {
            FileSort {
                column,
                descending: false,
            }
            .sort(&mut files);
            assert_eq!(paths(&files), expected, "{column:?}");
        }
    }
}
