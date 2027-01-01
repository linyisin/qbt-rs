// qbt-rs — 狀態的顯示群組（顏色＋圖示＋文字）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 依據 CLAUDE.md「視覺風格規則 §1」的對照表：19 種 TorrentState 收斂成 8 個顯示群組，
// 每個群組固定對應一個語意色 token、一個圖示、一段文字（WCAG 1.4.1：不能只靠顏色）。
// 細分的狀態文字（[F]、詮釋資料等）對照 qBittorrent 的
// src/gui/transferlistmodel.cpp（m_statusStrings）與其繁體中文翻譯。

use super::torrent_state::TorrentState;

/// 顯示群組。語意色 token 名稱是 `status.<snake_case 群組名>`，色值定義在 `theme.rs`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusGroup {
    Downloading,
    Seeding,
    Stalled,
    Paused,
    Queued,
    Checking,
    Error,
    Completed,
}

/// 狀態圖示（Lucide 的 outline 圖示；實際 SVG 在 `ui/icons.rs` 對應）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StatusIcon {
    /// 下載箭頭 ↓
    ArrowDown,
    /// 上傳箭頭 ↑
    ArrowUp,
    /// 時鐘
    Clock,
    /// 暫停
    Pause,
    /// 沙漏
    Hourglass,
    /// 旋轉箭頭
    Refresh,
    /// 警告三角
    Warning,
    /// 勾號
    Check,
}

impl StatusGroup {
    pub const ALL: [StatusGroup; 8] = [
        StatusGroup::Downloading,
        StatusGroup::Seeding,
        StatusGroup::Stalled,
        StatusGroup::Paused,
        StatusGroup::Queued,
        StatusGroup::Checking,
        StatusGroup::Error,
        StatusGroup::Completed,
    ];

    /// 由 `TorrentState` 決定顯示群組。
    ///
    /// `StoppedUploading`（暫停中且已完成）歸在「已完成」而不是「暫停」：
    /// CLAUDE.md 對照表最後一列的特例，也與 qBittorrent 把它顯示成 "Completed" 一致。
    /// `Unknown` 沒有列在表裡，歸在中性的「暫停」群組，文字另外顯示「未知」。
    pub fn of(state: TorrentState) -> StatusGroup {
        use TorrentState::*;
        match state {
            Downloading | ForcedDownloading | DownloadingMetadata | ForcedDownloadingMetadata => {
                StatusGroup::Downloading
            }
            Uploading | ForcedUploading => StatusGroup::Seeding,
            StalledDownloading | StalledUploading => StatusGroup::Stalled,
            StoppedDownloading | Unknown => StatusGroup::Paused,
            StoppedUploading => StatusGroup::Completed,
            QueuedDownloading | QueuedUploading => StatusGroup::Queued,
            CheckingDownloading | CheckingUploading | CheckingResumeData | Moving => {
                StatusGroup::Checking
            }
            Error | MissingFiles => StatusGroup::Error,
        }
    }

    /// CSS 變數與樣式用的名稱。
    pub fn name(self) -> &'static str {
        self.token().trim_start_matches("status.")
    }

    /// 語意色 token 名稱。
    pub fn token(self) -> &'static str {
        match self {
            StatusGroup::Downloading => "status.downloading",
            StatusGroup::Seeding => "status.seeding",
            StatusGroup::Stalled => "status.stalled",
            StatusGroup::Paused => "status.paused",
            StatusGroup::Queued => "status.queued",
            StatusGroup::Checking => "status.checking",
            StatusGroup::Error => "status.error",
            StatusGroup::Completed => "status.completed",
        }
    }

    pub fn icon(self) -> StatusIcon {
        match self {
            StatusGroup::Downloading => StatusIcon::ArrowDown,
            StatusGroup::Seeding => StatusIcon::ArrowUp,
            StatusGroup::Stalled => StatusIcon::Clock,
            StatusGroup::Paused => StatusIcon::Pause,
            StatusGroup::Queued => StatusIcon::Hourglass,
            StatusGroup::Checking => StatusIcon::Refresh,
            StatusGroup::Error => StatusIcon::Warning,
            StatusGroup::Completed => StatusIcon::Check,
        }
    }

    /// 群組名稱。
    pub fn label(self) -> &'static str {
        match self {
            StatusGroup::Downloading => "下載中",
            StatusGroup::Seeding => "做種中",
            StatusGroup::Stalled => "停滯",
            StatusGroup::Paused => "暫停",
            StatusGroup::Queued => "佇列中",
            StatusGroup::Checking => "檢查中",
            StatusGroup::Error => "錯誤",
            StatusGroup::Completed => "已完成",
        }
    }
}

/// 狀態欄顯示的文字。同一群組內需要區分時用更精確的字眼
/// （強制開始加 `[F]`，同 qBittorrent 的慣例）。
pub fn status_text(state: TorrentState) -> &'static str {
    use TorrentState::*;
    match state {
        Unknown => "未知",
        Downloading => "下載中",
        ForcedDownloading => "[F] 下載中",
        DownloadingMetadata => "下載詮釋資料中",
        ForcedDownloadingMetadata => "[F] 下載詮釋資料中",
        StalledDownloading | StalledUploading => "停滯",
        Uploading => "做種中",
        ForcedUploading => "[F] 做種中",
        QueuedDownloading | QueuedUploading => "佇列中",
        CheckingDownloading | CheckingUploading => "檢查中",
        CheckingResumeData => "檢查續傳資料中",
        StoppedDownloading => "暫停",
        StoppedUploading => "已完成",
        Moving => "搬移中",
        MissingFiles => "檔案遺失",
        Error => "錯誤",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use TorrentState::*;

    #[test]
    fn every_state_has_a_group_and_text() {
        for state in TorrentState::ALL {
            let group = StatusGroup::of(state);
            assert!(!status_text(state).is_empty(), "{state:?}");
            assert!(group.token().starts_with("status."));
        }
    }

    #[test]
    fn mapping_follows_design_table() {
        for s in [
            Downloading,
            ForcedDownloading,
            DownloadingMetadata,
            ForcedDownloadingMetadata,
        ] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Downloading);
        }
        for s in [Uploading, ForcedUploading] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Seeding);
        }
        for s in [StalledDownloading, StalledUploading] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Stalled);
        }
        assert_eq!(StatusGroup::of(StoppedDownloading), StatusGroup::Paused);
        assert_eq!(StatusGroup::of(StoppedUploading), StatusGroup::Completed);
        for s in [QueuedDownloading, QueuedUploading] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Queued);
        }
        for s in [
            CheckingDownloading,
            CheckingUploading,
            CheckingResumeData,
            Moving,
        ] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Checking);
        }
        for s in [Error, MissingFiles] {
            assert_eq!(StatusGroup::of(s), StatusGroup::Error);
        }
    }

    #[test]
    fn every_group_is_reachable_and_distinct() {
        let reachable: HashSet<_> = TorrentState::ALL
            .iter()
            .map(|s| StatusGroup::of(*s))
            .collect();
        assert_eq!(reachable.len(), StatusGroup::ALL.len());

        // 圖示與 token 一對一：狀態不能只靠顏色區分，所以每個群組的圖示也必須不同。
        let icons: HashSet<_> = StatusGroup::ALL.iter().map(|g| g.icon()).collect();
        let tokens: HashSet<_> = StatusGroup::ALL.iter().map(|g| g.token()).collect();
        let labels: HashSet<_> = StatusGroup::ALL.iter().map(|g| g.label()).collect();
        assert_eq!(icons.len(), 8);
        assert_eq!(tokens.len(), 8);
        assert_eq!(labels.len(), 8);
    }

    #[test]
    fn forced_states_are_marked() {
        for s in TorrentState::ALL {
            assert_eq!(s.is_forced(), status_text(s).starts_with("[F]"), "{s:?}");
        }
    }
}
