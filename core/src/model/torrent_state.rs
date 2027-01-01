/*
 * qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
 * SPDX-License-Identifier: GPL-3.0-or-later
 *
 * 本檔翻譯／改寫自 qBittorrent：
 *   src/base/bittorrent/torrent.h      （enum class TorrentState）
 *   src/base/bittorrent/torrentimpl.cpp（isDownloading 等判斷、updateState）
 *
 * 原始檔版權聲明：
 *   Bittorrent Client using Qt and libtorrent.
 *   Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
 *   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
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

/// qBittorrent 的 19 種 torrent 狀態，順序與原始碼一致
/// （狀態欄的排序就是依這個順序，`Unknown` 是 -1，排最前面）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i8)]
pub enum TorrentState {
    /// qBittorrent 的狀態之一（還不知道），照原始碼保留；App 推算狀態時不會產生。
    #[allow(dead_code)]
    Unknown = -1,

    ForcedDownloading = 0,
    Downloading,
    ForcedDownloadingMetadata,
    DownloadingMetadata,
    StalledDownloading,

    ForcedUploading,
    Uploading,
    StalledUploading,

    CheckingResumeData,
    QueuedDownloading,
    QueuedUploading,

    CheckingUploading,
    CheckingDownloading,

    StoppedDownloading,
    StoppedUploading,

    Moving,

    MissingFiles,
    Error,
}

impl TorrentState {
    /// 全部 19 種狀態，依原始碼順序。
    pub const ALL: [TorrentState; 19] = [
        TorrentState::Unknown,
        TorrentState::ForcedDownloading,
        TorrentState::Downloading,
        TorrentState::ForcedDownloadingMetadata,
        TorrentState::DownloadingMetadata,
        TorrentState::StalledDownloading,
        TorrentState::ForcedUploading,
        TorrentState::Uploading,
        TorrentState::StalledUploading,
        TorrentState::CheckingResumeData,
        TorrentState::QueuedDownloading,
        TorrentState::QueuedUploading,
        TorrentState::CheckingUploading,
        TorrentState::CheckingDownloading,
        TorrentState::StoppedDownloading,
        TorrentState::StoppedUploading,
        TorrentState::Moving,
        TorrentState::MissingFiles,
        TorrentState::Error,
    ];

    /// 排序用的整數值（同 qBittorrent 的 enum 底層值）。
    pub fn sort_key(self) -> i8 {
        self as i8
    }

    /// 對應 `TorrentImpl::isDownloading()`：尚未下載完成（含暫停、佇列、檢查中）。
    pub fn is_downloading(self) -> bool {
        use TorrentState::*;
        matches!(
            self,
            Downloading
                | DownloadingMetadata
                | ForcedDownloadingMetadata
                | StalledDownloading
                | CheckingDownloading
                | StoppedDownloading
                | QueuedDownloading
                | ForcedDownloading
        )
    }

    /// 對應 `TorrentImpl::isUploading()`：做種中（不含已暫停的已完成 torrent）。
    pub fn is_uploading(self) -> bool {
        use TorrentState::*;
        matches!(
            self,
            Uploading | StalledUploading | CheckingUploading | QueuedUploading | ForcedUploading
        )
    }

    /// 對應 `TorrentImpl::isCompleted()`：已下載完成（含暫停）。
    pub fn is_completed(self) -> bool {
        use TorrentState::*;
        matches!(
            self,
            Uploading
                | StalledUploading
                | CheckingUploading
                | StoppedUploading
                | QueuedUploading
                | ForcedUploading
        )
    }

    /// 對應 `TorrentImpl::isErrored()`。
    pub fn is_errored(self) -> bool {
        matches!(self, TorrentState::MissingFiles | TorrentState::Error)
    }

    /// 對應 `TorrentImpl::isMoving()`。
    pub fn is_moving(self) -> bool {
        self == TorrentState::Moving
    }

    /// 對應 `TorrentFilter::Checking` 的判斷（三種檢查狀態）。
    pub fn is_checking(self) -> bool {
        use TorrentState::*;
        matches!(
            self,
            CheckingUploading | CheckingDownloading | CheckingResumeData
        )
    }

    /// 對應 `TorrentFilter::Stalled` 的判斷。
    pub fn is_stalled(self) -> bool {
        matches!(
            self,
            TorrentState::StalledUploading | TorrentState::StalledDownloading
        )
    }

    pub fn is_queued(self) -> bool {
        matches!(
            self,
            TorrentState::QueuedDownloading | TorrentState::QueuedUploading
        )
    }

    /// 強制開始（狀態文字前面會加 `[F]`）。
    pub fn is_forced(self) -> bool {
        use TorrentState::*;
        matches!(
            self,
            ForcedDownloading | ForcedDownloadingMetadata | ForcedUploading
        )
    }
}

/// 推算狀態所需的輸入，對應 `TorrentImpl::updateState()` 用到的各個條件。
/// LibrqbitBackend 與 MockBackend 都用這個函式，避免各寫一套規則。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StateInputs {
    /// 正在檢查續傳資料（libtorrent 的 `checking_resume_data`）。
    pub checking_resume_data: bool,
    /// 正在搬移儲存位置。
    pub moving: bool,
    /// 檔案遺失。
    pub missing_files: bool,
    /// 有錯誤。
    pub has_error: bool,
    /// 已取得 metadata。
    pub has_metadata: bool,
    /// 使用者已停止。
    pub stopped: bool,
    /// 被佇列系統暫停（未停止但排隊中）。
    pub queued: bool,
    /// 強制開始。
    pub forced: bool,
    /// 正在檢查檔案（libtorrent 的 `checking_files`）。
    pub checking_files: bool,
    /// 已下載完成（libtorrent 的 `finished` 或 `seeding`）。
    pub finished: bool,
    /// 檢查前就已經是完成狀態（`m_hasFinishedStatus`）。
    pub was_finished: bool,
    /// 下載 payload 速率（bytes/s）。
    pub download_rate: u64,
    /// 上傳 payload 速率（bytes/s）。
    pub upload_rate: u64,
}

/// `TorrentImpl::updateState()` 的翻譯：判斷順序與原始碼完全一致。
pub fn derive_state(i: &StateInputs) -> TorrentState {
    use TorrentState::*;

    if i.checking_resume_data {
        CheckingResumeData
    } else if i.moving {
        Moving
    } else if i.missing_files {
        MissingFiles
    } else if i.has_error {
        Error
    } else if !i.has_metadata {
        if i.stopped {
            StoppedDownloading
        } else if i.queued {
            QueuedDownloading
        } else if i.forced {
            ForcedDownloadingMetadata
        } else {
            DownloadingMetadata
        }
    } else if i.checking_files && !i.stopped {
        if i.was_finished {
            CheckingUploading
        } else {
            CheckingDownloading
        }
    } else if i.finished {
        if i.stopped {
            StoppedUploading
        } else if i.queued {
            QueuedUploading
        } else if i.forced {
            ForcedUploading
        } else if i.upload_rate > 0 {
            Uploading
        } else {
            StalledUploading
        }
    } else if i.stopped {
        StoppedDownloading
    } else if i.queued {
        QueuedDownloading
    } else if i.forced {
        ForcedDownloading
    } else if i.download_rate > 0 {
        Downloading
    } else {
        StalledDownloading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TorrentState::*;

    #[test]
    fn there_are_19_states_in_source_order() {
        assert_eq!(TorrentState::ALL.len(), 19);
        assert_eq!(Unknown.sort_key(), -1);
        assert_eq!(ForcedDownloading.sort_key(), 0);
        assert_eq!(Error.sort_key(), 17);
        // ALL 必須嚴格遞增，且沒有重複。
        for pair in TorrentState::ALL.windows(2) {
            assert!(pair[0] < pair[1], "{:?} 應排在 {:?} 前面", pair[0], pair[1]);
        }
    }

    fn states_where(pred: fn(TorrentState) -> bool) -> Vec<TorrentState> {
        TorrentState::ALL
            .iter()
            .copied()
            .filter(|s| pred(*s))
            .collect()
    }

    #[test]
    fn is_downloading_matches_source() {
        assert_eq!(
            states_where(TorrentState::is_downloading),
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
    }

    #[test]
    fn is_uploading_matches_source() {
        assert_eq!(
            states_where(TorrentState::is_uploading),
            vec![
                ForcedUploading,
                Uploading,
                StalledUploading,
                QueuedUploading,
                CheckingUploading
            ]
        );
    }

    #[test]
    fn is_completed_matches_source() {
        assert_eq!(
            states_where(TorrentState::is_completed),
            vec![
                ForcedUploading,
                Uploading,
                StalledUploading,
                QueuedUploading,
                CheckingUploading,
                StoppedUploading,
            ]
        );
    }

    #[test]
    fn other_predicates() {
        assert_eq!(
            states_where(TorrentState::is_errored),
            vec![MissingFiles, Error]
        );
        assert_eq!(states_where(TorrentState::is_moving), vec![Moving]);
        assert_eq!(
            states_where(TorrentState::is_checking),
            vec![CheckingResumeData, CheckingUploading, CheckingDownloading]
        );
        assert_eq!(
            states_where(TorrentState::is_stalled),
            vec![StalledDownloading, StalledUploading]
        );
        assert_eq!(
            states_where(TorrentState::is_forced),
            vec![
                ForcedDownloading,
                ForcedDownloadingMetadata,
                ForcedUploading
            ]
        );
    }

    #[test]
    fn downloading_and_completed_never_overlap() {
        for s in TorrentState::ALL {
            assert!(!(s.is_downloading() && s.is_completed()), "{s:?}");
        }
    }

    fn base() -> StateInputs {
        StateInputs {
            has_metadata: true,
            ..Default::default()
        }
    }

    #[test]
    fn derive_priority_order() {
        // 檢查續傳資料優先於一切。
        let all = StateInputs {
            checking_resume_data: true,
            moving: true,
            missing_files: true,
            has_error: true,
            ..base()
        };
        assert_eq!(derive_state(&all), CheckingResumeData);
        assert_eq!(
            derive_state(&StateInputs {
                checking_resume_data: false,
                ..all
            }),
            Moving
        );
        assert_eq!(
            derive_state(&StateInputs {
                checking_resume_data: false,
                moving: false,
                ..all
            }),
            MissingFiles
        );
        assert_eq!(
            derive_state(&StateInputs {
                checking_resume_data: false,
                moving: false,
                missing_files: false,
                ..all
            }),
            Error
        );
    }

    #[test]
    fn derive_without_metadata() {
        let m = StateInputs {
            has_metadata: false,
            ..Default::default()
        };
        assert_eq!(derive_state(&m), DownloadingMetadata);
        assert_eq!(
            derive_state(&StateInputs { forced: true, ..m }),
            ForcedDownloadingMetadata
        );
        assert_eq!(
            derive_state(&StateInputs { queued: true, ..m }),
            QueuedDownloading
        );
        assert_eq!(
            derive_state(&StateInputs {
                stopped: true,
                queued: true,
                ..m
            }),
            StoppedDownloading
        );
    }

    #[test]
    fn derive_checking() {
        let c = StateInputs {
            checking_files: true,
            ..base()
        };
        assert_eq!(derive_state(&c), CheckingDownloading);
        assert_eq!(
            derive_state(&StateInputs {
                was_finished: true,
                ..c
            }),
            CheckingUploading
        );
        // 已停止時不算「正在檢查」。
        assert_eq!(
            derive_state(&StateInputs { stopped: true, ..c }),
            StoppedDownloading
        );
    }

    #[test]
    fn derive_finished() {
        let f = StateInputs {
            finished: true,
            ..base()
        };
        assert_eq!(derive_state(&f), StalledUploading);
        assert_eq!(
            derive_state(&StateInputs {
                upload_rate: 1,
                ..f
            }),
            Uploading
        );
        assert_eq!(
            derive_state(&StateInputs { forced: true, ..f }),
            ForcedUploading
        );
        assert_eq!(
            derive_state(&StateInputs {
                queued: true,
                forced: true,
                ..f
            }),
            QueuedUploading
        );
        assert_eq!(
            derive_state(&StateInputs {
                stopped: true,
                upload_rate: 9,
                ..f
            }),
            StoppedUploading
        );
    }

    #[test]
    fn derive_downloading() {
        let d = base();
        assert_eq!(derive_state(&d), StalledDownloading);
        assert_eq!(
            derive_state(&StateInputs {
                download_rate: 1,
                ..d
            }),
            Downloading
        );
        assert_eq!(
            derive_state(&StateInputs { forced: true, ..d }),
            ForcedDownloading
        );
        assert_eq!(
            derive_state(&StateInputs { queued: true, ..d }),
            QueuedDownloading
        );
        assert_eq!(
            derive_state(&StateInputs { stopped: true, ..d }),
            StoppedDownloading
        );
    }
}
