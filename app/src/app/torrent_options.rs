// qbt-rs — 「Torrent 選項」對話框
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent（commit d9aae7f）src/gui/torrentoptionsdialog.cpp：
//   - 可以一次改多個 torrent；選取的 torrent 值都一樣的欄位才預先填，不一樣的留空（核取方塊是
//     「不一致」）。
//   - 按「確定」時只套用改過的欄位（m_initialValues 與目前的值比較）。
//   - 私人 torrent 不能改 DHT／PeX／LSD。
//
// 和 qBittorrent 不同：沒有「自動 torrent 管理」（qbt-rs 的分類沒有儲存路徑）；速率限制用輸入框，
// 沒有滑桿。

use iced::Task;

use super::{App, Dialog, Message};
use crate::backend::{BackendError, Command};
use crate::model::TorrentId;

use super::ShareLimitsForm;

/// 可以改的值。`None`（或空字串）表示選取的 torrent 不一致。
#[derive(Clone, Debug, PartialEq)]
pub struct TorrentOptionsValues {
    /// 自動 torrent 管理：路徑由分類決定。
    pub auto_managed: Option<bool>,
    pub save_path: String,
    pub use_download_path: Option<bool>,
    pub download_path: String,
    pub category: String,
    /// KiB/s，0 表示不限制；空字串表示不一致。
    pub upload_limit: String,
    pub download_limit: String,
    pub share: ShareLimitsForm,
    pub dht_disabled: Option<bool>,
    pub pex_disabled: Option<bool>,
    pub lsd_disabled: Option<bool>,
    pub sequential: Option<bool>,
    pub first_last_piece: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TorrentOptionsForm {
    pub ids: Vec<TorrentId>,
    /// 開啟時的值（只套用改過的）。
    pub initial: TorrentOptionsValues,
    pub current: TorrentOptionsValues,
    /// 選取的有私人 torrent（DHT／PeX／LSD 不能改）。
    pub has_private: bool,
    /// 選取的分類不一致（分類欄留空時不改）。
    pub category_mixed: bool,
}

#[derive(Clone, Debug)]
pub enum TorrentOptionsChange {
    AutoManaged(bool),
    SavePath(String),
    UseDownloadPath(bool),
    DownloadPath(String),
    Category(String),
    UploadLimit(String),
    DownloadLimit(String),
    DhtDisabled(bool),
    PexDisabled(bool),
    LsdDisabled(bool),
    Sequential(bool),
    FirstLastPiece(bool),
}

/// 全部一樣就回傳那個值。
fn same<T: PartialEq + Clone>(mut values: impl Iterator<Item = T>) -> Option<T> {
    let first = values.next()?;
    values.all(|v| v == first).then_some(first)
}

fn kib(bytes: u64) -> String {
    (bytes / 1024).to_string()
}

/// 「12」→ 12 KiB/s；空白表示不改。
fn parse_kib(text: &str) -> Result<Option<u64>, BackendError> {
    match text.trim() {
        "" => Ok(None),
        "∞" => Ok(Some(0)),
        t => {
            t.parse::<u64>().ok().and_then(|v| v.checked_mul(1024)).map(Some).ok_or_else(|| {
                BackendError::new("速率限制必須是整數", "請輸入 0 以上的數字（單位 KiB/s），0 表示不限制")
            })
        }
    }
}

impl App {
    /// 開啟「Torrent 選項」（選取的 torrent）。
    pub(super) fn open_torrent_options(&mut self, ids: Vec<TorrentId>) -> Task<Message> {
        let torrents: Vec<_> = ids.iter().filter_map(|id| self.torrent(id)).cloned().collect();
        if torrents.is_empty() {
            return Task::none();
        }
        let save_path = same(torrents.iter().map(|t| t.save_path.clone())).unwrap_or_default();
        let download_path = same(torrents.iter().map(|t| t.download_path.clone()));
        let category = same(torrents.iter().map(|t| t.category.clone()));
        let share = same(torrents.iter().map(|t| t.share_limits)).unwrap_or_default();
        let values = TorrentOptionsValues {
            auto_managed: same(torrents.iter().map(|t| t.auto_managed)),
            save_path,
            use_download_path: same(torrents.iter().map(|t| !t.download_path.is_empty())),
            download_path: download_path.unwrap_or_default(),
            category: category.clone().unwrap_or_default(),
            upload_limit: same(torrents.iter().map(|t| t.upload_limit)).map(kib).unwrap_or_default(),
            download_limit: same(torrents.iter().map(|t| t.download_limit)).map(kib).unwrap_or_default(),
            share: ShareLimitsForm::from_limits(&share),
            dht_disabled: same(torrents.iter().map(|t| t.dht_disabled)),
            pex_disabled: same(torrents.iter().map(|t| t.pex_disabled)),
            lsd_disabled: same(torrents.iter().map(|t| t.lsd_disabled)),
            sequential: same(torrents.iter().map(|t| t.sequential)),
            first_last_piece: same(torrents.iter().map(|t| t.first_last_piece)),
        };
        let form = TorrentOptionsForm {
            ids,
            initial: values.clone(),
            current: values,
            has_private: torrents.iter().any(|t| t.is_private),
            category_mixed: category.is_none(),
        };
        self.open_dialog(Dialog::TorrentOptions(Box::new(form)))
    }

    pub(super) fn change_torrent_options(&mut self, change: TorrentOptionsChange) {
        let Some(Dialog::TorrentOptions(form)) = &mut self.dialog else { return };
        let v = &mut form.current;
        match change {
            TorrentOptionsChange::AutoManaged(b) => v.auto_managed = Some(b),
            TorrentOptionsChange::SavePath(s) => v.save_path = s,
            TorrentOptionsChange::UseDownloadPath(b) => v.use_download_path = Some(b),
            TorrentOptionsChange::DownloadPath(s) => v.download_path = s,
            TorrentOptionsChange::Category(s) => v.category = s,
            TorrentOptionsChange::UploadLimit(s) => v.upload_limit = s,
            TorrentOptionsChange::DownloadLimit(s) => v.download_limit = s,
            TorrentOptionsChange::DhtDisabled(b) => v.dht_disabled = Some(b),
            TorrentOptionsChange::PexDisabled(b) => v.pex_disabled = Some(b),
            TorrentOptionsChange::LsdDisabled(b) => v.lsd_disabled = Some(b),
            TorrentOptionsChange::Sequential(b) => v.sequential = Some(b),
            TorrentOptionsChange::FirstLastPiece(b) => v.first_last_piece = Some(b),
        }
    }

    /// 按「確定」：先檢查全部欄位，再只送出改過的（qBittorrent `TorrentOptionsDialog::accept`）。
    pub(super) fn submit_torrent_options(&mut self, form: &TorrentOptionsForm) -> Result<(), BackendError> {
        let (init, cur) = (&form.initial, &form.current);
        let ids = form.ids.clone();
        let upload = if cur.upload_limit != init.upload_limit { parse_kib(&cur.upload_limit)? } else { None };
        let download = if cur.download_limit != init.download_limit { parse_kib(&cur.download_limit)? } else { None };
        let share = if cur.share != init.share {
            Some(cur.share.parse().map_err(|hint| BackendError::new("分享限制的數值不正確", hint))?)
        } else {
            None
        };
        // 全部都是手動管理才能改路徑（同 qBittorrent）。
        let location_changed = cur.auto_managed == Some(false)
            && (cur.save_path.trim() != init.save_path.trim()
                || cur.use_download_path != init.use_download_path
                || (cur.use_download_path == Some(true) && cur.download_path.trim() != init.download_path.trim()));
        if location_changed && cur.save_path.trim().is_empty() {
            return Err(BackendError::new(
                "沒有填儲存位置",
                "選取的 torrent 儲存在不同的地方，請填入要儲存到哪個資料夾",
            ));
        }
        if location_changed && cur.use_download_path == Some(true) && cur.download_path.trim().is_empty() {
            return Err(BackendError::new(
                "沒有填未完成的 torrent 的路徑",
                "請輸入資料夾，或取消勾選「未完成的 torrent 放在另一個路徑」",
            ));
        }

        // 分類要先改：「換分類時改成手動」的設定才不會蓋掉這裡選的管理方式。
        if cur.category.trim() != init.category.trim() && !(form.category_mixed && cur.category.trim().is_empty()) {
            self.backend
                .execute(Command::SetCategory { ids: ids.clone(), category: cur.category.trim().to_string() })?;
        }
        if let Some(enabled) = cur.auto_managed.filter(|_| cur.auto_managed != init.auto_managed) {
            self.backend.execute(Command::SetAutoManaged { ids: ids.clone(), enabled })?;
        }
        if location_changed {
            match cur.use_download_path {
                Some(use_it) => {
                    let download_path = use_it.then(|| cur.download_path.trim().to_string());
                    self.backend.execute(Command::SetLocation {
                        ids: ids.clone(),
                        save_path: cur.save_path.clone(),
                        download_path,
                    })?;
                }
                // 「另一個路徑」不一致又沒動：每個 torrent 保留自己的設定。
                None => {
                    for id in &ids {
                        let download_path = self.torrent(id).map(|t| t.download_path.clone()).filter(|p| !p.is_empty());
                        self.backend.execute(Command::SetLocation {
                            ids: vec![id.clone()],
                            save_path: cur.save_path.clone(),
                            download_path,
                        })?;
                    }
                }
            }
        }
        if let Some(limit) = upload {
            self.backend.execute(Command::SetUploadLimit { ids: ids.clone(), limit })?;
        }
        if let Some(limit) = download {
            self.backend.execute(Command::SetDownloadLimit { ids: ids.clone(), limit })?;
        }
        if let Some(limits) = share {
            self.backend.execute(Command::SetShareLimits { ids: ids.clone(), limits })?;
        }
        let changed = |c: Option<bool>, i: Option<bool>| (c != i).then_some(c).flatten();
        let (dht, pex, lsd) = (
            changed(cur.dht_disabled, init.dht_disabled),
            changed(cur.pex_disabled, init.pex_disabled),
            changed(cur.lsd_disabled, init.lsd_disabled),
        );
        if dht.is_some() || pex.is_some() || lsd.is_some() {
            // 同 qBittorrent：私人 torrent 不改。
            let public: Vec<TorrentId> =
                ids.iter().filter(|id| self.torrent(id).is_some_and(|t| !t.is_private)).cloned().collect();
            if !public.is_empty() {
                self.backend.execute(Command::SetPeerDiscovery {
                    ids: public,
                    dht_disabled: dht,
                    pex_disabled: pex,
                    lsd_disabled: lsd,
                })?;
            }
        }
        if let Some(enabled) = changed(cur.sequential, init.sequential) {
            self.backend.execute(Command::SetSequential { ids: ids.clone(), enabled })?;
        }
        if let Some(enabled) = changed(cur.first_last_piece, init.first_last_piece) {
            self.backend.execute(Command::SetFirstLastPiece { ids, enabled })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(same([1, 1, 1].into_iter()), Some(1));
        assert_eq!(same([1, 2].into_iter()), None);
        assert_eq!(parse_kib("").unwrap(), None);
        assert_eq!(parse_kib(" 12 ").unwrap(), Some(12 * 1024));
        assert_eq!(parse_kib("∞").unwrap(), Some(0));
        assert!(parse_kib("快").is_err());
    }
}
