// qbt-rs — 主程式：peer 的國家／地區
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

impl App {
    /// 依「解析 peer 的國家」設定載入或釋放資料庫（同 qBittorrent `GeoIPManager::configure`／
    /// `loadDatabase`／`manageDatabaseUpdate`）。`user`：使用者剛在設定裡開啟（下載失敗要顯示訊息）。
    pub(super) fn geoip_configure(&mut self, user: bool, download: bool) -> Task<Message> {
        if !self.resolve_countries {
            self.geoip = None;
            return Task::none();
        }
        let Some(dir) = self.geoip_dir.clone() else { return Task::none() };
        if self.geoip.is_none() {
            let path = crate::geoip::database_path(&dir);
            if path.exists() {
                match crate::geoip::load_file(&path) {
                    Ok(db) => self.geoip = Some(Arc::new(db)),
                    Err(e) => eprintln!("無法載入 IP 地理位置資料庫（{}）：{e}", path.display()),
                }
            }
        }
        let epoch = self.geoip.as_ref().map(|db| db.build_epoch);
        let stale = epoch.is_none_or(|e| crate::geoip::expired(e, chrono::Utc::now()));
        if !stale || !download || self.geoip_updating {
            return Task::none();
        }
        self.geoip_updating = true;
        Task::perform(crate::geoip::update(dir, epoch), move |r| Message::GeoIpUpdated(r, user))
    }

    pub(super) fn geoip_updated(
        &mut self,
        result: Result<Option<Arc<crate::geoip::GeoIpDatabase>>, crate::geoip::UpdateError>,
        user: bool,
    ) {
        self.geoip_updating = false;
        match result {
            Ok(Some(db)) if self.resolve_countries => {
                self.geoip = Some(db);
                self.refresh_details();
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("IP 地理位置資料庫：{}", error.detail);
                if user {
                    self.notice = Some(error.message);
                }
            }
        }
    }

    /// 設定對話框送出：「解析 peer 的國家」有改就存起來。
    pub(crate) fn apply_resolve_countries(&mut self, enabled: bool) -> Result<(), BackendError> {
        if enabled == self.resolve_countries {
            return Ok(());
        }
        self.resolve_countries = enabled;
        self.geoip_changed = true;
        let Some(dir) = &self.geoip_dir else { return Ok(()) };
        crate::geoip::save_setting(dir, enabled).map_err(|e| {
            BackendError::new("無法儲存「解析 peer 的國家」設定", "請確認資料夾可以寫入").with_detail(e.to_string())
        })
    }

    pub(super) fn geoip_after_settings(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.geoip_changed) {
            return Task::none();
        }
        let task = self.geoip_configure(true, true);
        self.refresh_details();
        task
    }

    /// 用資料庫填 peer 的國家；沒開啟時清空（欄位也會隱藏）。mock 模式沒有資料庫，保留範例國家。
    pub(super) fn resolve_peer_countries(&self, peers: &mut [PeerInfo]) {
        if !self.resolve_countries {
            peers.iter_mut().for_each(|p| p.country.clear());
            return;
        }
        let Some(db) = &self.geoip else { return };
        for peer in peers {
            peer.country = peer.ip.parse().ok().and_then(|ip| db.lookup(ip)).unwrap_or_default();
        }
    }
}
