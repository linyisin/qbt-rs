// qbt-rs — 主程式：設定對話框的表單
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::category_paths::AutoManagement;
use crate::web::settings::WebSettings;

/// 設定頁裡佇列區塊的輸入內容（數字先存成文字，送出時才檢查）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueForm {
    pub enabled: bool,
    pub max_downloads: String,
    pub max_uploads: String,
    pub max_active: String,
}

/// 佇列的三個上限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueLimit {
    Downloads,
    Uploads,
    Active,
}

/// 設定對話框的頁面（qBittorrent「選項」左邊的清單，只列出 qbt-rs 有的部分）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsPage {
    #[default]
    Behavior,
    Downloads,
    Connection,
    Speed,
    BitTorrent,
    Rss,
    Search,
    Web,
    Advanced,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 9] = [
        SettingsPage::Behavior,
        SettingsPage::Downloads,
        SettingsPage::Connection,
        SettingsPage::Speed,
        SettingsPage::BitTorrent,
        SettingsPage::Rss,
        SettingsPage::Search,
        SettingsPage::Web,
        SettingsPage::Advanced,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::Behavior => "行為",
            SettingsPage::Downloads => "下載",
            SettingsPage::Connection => "連線",
            SettingsPage::Speed => "速度",
            SettingsPage::BitTorrent => "BitTorrent",
            SettingsPage::Rss => "RSS",
            SettingsPage::Search => "搜尋",
            SettingsPage::Web => "網頁介面",
            SettingsPage::Advanced => "進階",
        }
    }

    /// 下一頁／上一頁（循環；Ctrl+Tab／Ctrl+Shift+Tab）。
    pub fn step(self, forward: bool) -> SettingsPage {
        let all = SettingsPage::ALL;
        let i = all.iter().position(|p| *p == self).unwrap_or(0);
        let n = all.len();
        all[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }
}

/// 設定頁裡連線設定的輸入內容（數字先存成文字，送出時才檢查）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionForm {
    pub port: String,
    pub port_forwarding: bool,
    pub dht: bool,
    pub pex: bool,
    pub lsd: bool,
    pub max_checking: String,
    pub anonymous: bool,
    pub proxy: ProxyForm,
}

/// 設定頁「速度」的輸入內容：速率以 KiB/s 為單位存成文字（0 表示不限制），時間是「HH:MM」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeedForm {
    pub download: String,
    pub upload: String,
    pub alt_download: String,
    pub alt_upload: String,
    pub scheduler: bool,
    pub start: String,
    pub end: String,
    pub days: ScheduleDays,
    pub limit_utp: bool,
    pub limit_lan: bool,
}

impl SpeedForm {
    pub(super) fn from_settings(s: &SpeedSettings) -> Self {
        let kib = |bps: u64| (bps / 1024).to_string();
        use crate::model::speed_schedule::format_time;
        SpeedForm {
            download: kib(s.download),
            upload: kib(s.upload),
            alt_download: kib(s.alt_download),
            alt_upload: kib(s.alt_upload),
            scheduler: s.scheduler,
            start: format_time(s.schedule.start),
            end: format_time(s.schedule.end),
            days: s.schedule.days,
            limit_utp: s.limit_utp,
            limit_lan: s.limit_lan,
        }
    }

    /// 檢查輸入並換成設定；有錯時回傳要顯示的錯誤。
    pub fn to_settings(&self) -> Result<SpeedSettings, BackendError> {
        use crate::model::speed_schedule::{parse_time, SpeedSchedule};
        let rate = |text: &str| -> Result<u64, BackendError> {
            match text.trim() {
                "" | "∞" => Ok(0),
                t => t.parse::<u64>().ok().and_then(|v| v.checked_mul(1024)).ok_or_else(|| {
                    BackendError::new("速率限制必須是整數", "請輸入 0 以上的數字（單位 KiB/s），0 表示不限制")
                }),
            }
        };
        let time = |text: &str| {
            parse_time(text).ok_or_else(|| {
                BackendError::new("排程的時間格式不正確", "請用 24 小時制的「時:分」，例如 08:00 或 22:30")
            })
        };
        Ok(SpeedSettings {
            download: rate(&self.download)?,
            upload: rate(&self.upload)?,
            alt_download: rate(&self.alt_download)?,
            alt_upload: rate(&self.alt_upload)?,
            scheduler: self.scheduler,
            schedule: SpeedSchedule { start: time(&self.start)?, end: time(&self.end)?, days: self.days },
            limit_utp: self.limit_utp,
            limit_lan: self.limit_lan,
        })
    }
}

/// .torrent 檔大小上限的最大值（MiB；qBittorrent 是 `INT_MAX / 1024 / 1024`）。
pub const MAX_TORRENT_FILE_SIZE_LIMIT_MIB: u64 = 2047;

/// 設定頁「下載」的輸入內容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadsForm {
    pub save_path: String,
    pub use_download_path: bool,
    pub download_path: String,
    pub add_stopped: bool,
    pub content_layout: ContentLayout,
    pub stop_condition: StopCondition,
    pub show_add_dialog: bool,
    pub delete_torrent_file: TorrentFileDelete,
    pub excluded_enabled: bool,
    /// 排除的檔名，一行一個。
    pub excluded_names: creator::EditorText,
    pub exclude_no_extension: bool,
    pub run_on_added_enabled: bool,
    pub run_on_added: String,
    pub run_on_finished_enabled: bool,
    pub run_on_finished: String,
    /// 監視的資料夾（qBittorrent「自動從這些資料夾加入 torrent」）。
    pub watched_folders: Vec<crate::watch::WatchedFolder>,
    pub mail: crate::mail::MailSettings,
    /// 測試郵件寄送中。
    pub mail_testing: bool,
    /// 密碼欄顯示明文。
    pub mail_show_password: bool,
    pub preallocate: bool,
    pub append_extension: bool,
    pub unwanted_folder: bool,
    pub merge_trackers: bool,
    pub confirm_merge_trackers: bool,
    /// 「進階 → 完成時重新檢查 torrent」。
    pub recheck_on_completion: bool,
    /// 「進階 → 向同一層的所有 tracker 宣告」與「向所有層級宣告」。
    pub announce_all_trackers: bool,
    pub announce_all_tiers: bool,
    /// 「進階 → .torrent 檔大小上限」（MiB，文字）。
    pub size_limit: String,
    /// 自動 torrent 管理。
    pub auto: AutoManagement,
}

impl DownloadsForm {
    pub(super) fn from_settings(d: &DownloadSettings) -> Self {
        DownloadsForm {
            save_path: d.save_path.clone(),
            use_download_path: d.use_download_path,
            download_path: d.download_path.clone(),
            add_stopped: d.add_stopped,
            content_layout: d.content_layout,
            stop_condition: d.stop_condition,
            show_add_dialog: d.show_add_dialog,
            delete_torrent_file: d.delete_torrent_file,
            excluded_enabled: d.excluded_enabled,
            excluded_names: creator::EditorText(iced::widget::text_editor::Content::with_text(
                &d.excluded_names.join("\n"),
            )),
            exclude_no_extension: d.exclude_no_extension,
            run_on_added_enabled: d.run_on_added_enabled,
            run_on_added: d.run_on_added.clone(),
            run_on_finished_enabled: d.run_on_finished_enabled,
            run_on_finished: d.run_on_finished.clone(),
            watched_folders: d.watched_folders.clone(),
            mail: d.mail.clone(),
            mail_testing: false,
            mail_show_password: false,
            preallocate: d.preallocate,
            append_extension: d.append_extension,
            unwanted_folder: d.unwanted_folder,
            merge_trackers: d.merge_trackers,
            confirm_merge_trackers: d.confirm_merge_trackers,
            recheck_on_completion: d.recheck_on_completion,
            announce_all_trackers: d.announce_all_trackers,
            announce_all_tiers: d.announce_all_tiers,
            size_limit: d.torrent_file_size_limit_mib.to_string(),
            auto: d.auto,
        }
    }

    /// .torrent 檔大小上限（MiB）；不是 1 以上的整數時是 `None`。
    pub fn size_limit_mib(&self) -> Option<u64> {
        self.size_limit.trim().parse::<u64>().ok().filter(|&v| (1..=MAX_TORRENT_FILE_SIZE_LIMIT_MIB).contains(&v))
    }

    pub fn to_settings(&self) -> DownloadSettings {
        DownloadSettings {
            save_path: self.save_path.trim().to_string(),
            use_download_path: self.use_download_path,
            download_path: self.download_path.trim().to_string(),
            add_stopped: self.add_stopped,
            content_layout: self.content_layout,
            stop_condition: self.stop_condition,
            show_add_dialog: self.show_add_dialog,
            delete_torrent_file: self.delete_torrent_file,
            excluded_enabled: self.excluded_enabled,
            excluded_names: self
                .excluded_names
                .text()
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            exclude_no_extension: self.exclude_no_extension,
            run_on_added_enabled: self.run_on_added_enabled,
            run_on_added: self.run_on_added.trim().to_string(),
            run_on_finished_enabled: self.run_on_finished_enabled,
            run_on_finished: self.run_on_finished.trim().to_string(),
            watched_folders: self
                .watched_folders
                .iter()
                .map(|f| crate::watch::WatchedFolder {
                    path: f.path.trim().to_string(),
                    recursive: f.recursive,
                    save_path: f.save_path.trim().to_string(),
                    category: f.category.trim().to_string(),
                })
                .collect(),
            mail: self.mail_settings(),
            preallocate: self.preallocate,
            append_extension: self.append_extension,
            unwanted_folder: self.unwanted_folder,
            merge_trackers: self.merge_trackers,
            confirm_merge_trackers: self.confirm_merge_trackers,
            recheck_on_completion: self.recheck_on_completion,
            announce_all_trackers: self.announce_all_trackers,
            announce_all_tiers: self.announce_all_tiers,
            auto: self.auto,
            torrent_file_size_limit_mib: self
                .size_limit_mib()
                .unwrap_or(crate::backend::DEFAULT_TORRENT_FILE_SIZE_LIMIT_MIB),
        }
    }

    /// 表單上的郵件設定（去掉前後空白；密碼照原樣）。
    pub fn mail_settings(&self) -> crate::mail::MailSettings {
        let m = &self.mail;
        crate::mail::MailSettings {
            sender: m.sender.trim().to_string(),
            recipients: m.recipients.trim().to_string(),
            server: m.server.trim().to_string(),
            username: m.username.trim().to_string(),
            ..m.clone()
        }
    }
}

/// 設定頁「下載」的變更。
#[derive(Clone, Debug)]
pub enum DownloadsChange {
    SavePath(String),
    UseDownloadPath(bool),
    DownloadPath(String),
    AddStopped(bool),
    ContentLayout(ContentLayout),
    StopCondition(StopCondition),
    ShowAddDialog(bool),
    /// 「加入後刪除 .torrent 檔」。
    DeleteTorrentFile(bool),
    /// 「取消加入的也刪除」。
    DeleteCancelled(bool),
    ExcludedEnabled(bool),
    ExcludedNames(iced::widget::text_editor::Action),
    ExcludeNoExtension(bool),
    RunOnAddedEnabled(bool),
    RunOnAdded(String),
    RunOnFinishedEnabled(bool),
    RunOnFinished(String),
    WatchAdd,
    WatchRemove(usize),
    WatchPath(usize, String),
    WatchRecursive(usize, bool),
    WatchSavePath(usize, String),
    WatchCategory(usize, String),
    MailEnabled(bool),
    MailSender(String),
    MailRecipients(String),
    MailServer(String),
    MailEncryption(crate::mail::SmtpEncryption),
    MailAuth(bool),
    MailUsername(String),
    MailPassword(String),
    MailShowPassword(bool),
    /// 用表單上的設定寄測試郵件（qBittorrent「傳送測試郵件」）。
    MailTest,
    /// 「為所有檔案預先配置磁碟空間」。
    Preallocate(bool),
    /// 「未完成的檔案加上 .!qB 副檔名」。
    AppendExtension(bool),
    /// 「不下載的檔案放在 .unwanted 資料夾」。
    UnwantedFolder(bool),
    /// 「合併 tracker 到已存在的 torrent」。
    MergeTrackers(bool),
    /// 「手動加入的 torrent 詢問是否合併 tracker」。
    ConfirmMergeTrackers(bool),
    /// 「進階 → 完成時重新檢查 torrent」。
    RecheckOnCompletion(bool),
    /// 「進階 → 向同一層的所有 tracker 宣告」。
    AnnounceAllTrackers(bool),
    /// 「進階 → 向所有層級宣告」。
    AnnounceAllTiers(bool),
    /// 「儲存管理」的整組設定。
    Auto(AutoManagement),
    /// 「進階 → .torrent 檔大小上限」。
    SizeLimit(String),
}

/// 設定頁「行為 → 記錄檔」（qBittorrent「選項 → 行為 → 記錄檔」）。數字是文字，按「完成」時才檢查。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileLogForm {
    pub enabled: bool,
    pub path: String,
    pub backup: bool,
    /// KiB。
    pub max_size: String,
    pub delete_old: bool,
    pub age: String,
    pub age_type: crate::file_logger::AgeType,
}

impl FileLogForm {
    pub fn from_settings(s: &crate::file_logger::FileLogSettings) -> FileLogForm {
        FileLogForm {
            enabled: s.enabled,
            path: s.path.clone(),
            backup: s.backup,
            max_size: (s.max_size / 1024).to_string(),
            delete_old: s.delete_old,
            age: s.age.to_string(),
            age_type: s.age_type,
        }
    }

    /// 檢查並轉成設定。只檢查用得到的欄位（同 qBittorrent，停用的輸入框不影響）；用不到又填錯的
    /// 數字保留 `saved` 的值。
    pub fn parse(
        &self,
        saved: &crate::file_logger::FileLogSettings,
    ) -> Result<crate::file_logger::FileLogSettings, BackendError> {
        use crate::file_logger::{MAX_AGE, MAX_MAX_SIZE, MIN_AGE, MIN_MAX_SIZE};
        let path = self.path.trim().to_string();
        let size = self
            .max_size
            .trim()
            .parse::<u64>()
            .ok()
            .map(|k| k.saturating_mul(1024))
            .filter(|s| (MIN_MAX_SIZE..=MAX_MAX_SIZE).contains(s));
        let age = self.age.trim().parse::<u32>().ok().filter(|a| (MIN_AGE..=MAX_AGE).contains(a));
        if self.enabled {
            if path.is_empty() {
                return Err(BackendError::new(
                    "沒有填記錄檔的資料夾",
                    "請輸入資料夾，或取消勾選「把執行紀錄寫進檔案」",
                ));
            }
            if self.backup && size.is_none() {
                return Err(BackendError::new(
                    "記錄檔的備份大小不正確",
                    format!("請輸入 {} 到 {} 之間的整數（KiB）", MIN_MAX_SIZE / 1024, MAX_MAX_SIZE / 1024),
                ));
            }
            if self.delete_old && age.is_none() {
                return Err(BackendError::new(
                    "備份的保留時間不正確",
                    format!("請輸入 {MIN_AGE} 到 {MAX_AGE} 之間的整數"),
                ));
            }
        }
        Ok(crate::file_logger::FileLogSettings {
            enabled: self.enabled,
            path: if path.is_empty() { saved.path.clone() } else { path },
            backup: self.backup,
            max_size: size.unwrap_or(saved.max_size),
            delete_old: self.delete_old,
            age: age.unwrap_or(saved.age),
            age_type: self.age_type,
        })
    }
}

impl Default for FileLogForm {
    fn default() -> Self {
        FileLogForm::from_settings(&crate::file_logger::FileLogSettings::default())
    }
}

/// 設定頁「行為 → 記錄檔」的變更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLogChange {
    Enabled(bool),
    Path(String),
    Backup(bool),
    MaxSize(String),
    DeleteOld(bool),
    Age(String),
    AgeType(crate::file_logger::AgeType),
}

/// 設定頁「速度」的變更。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeedChange {
    Download(String),
    Upload(String),
    AltDownload(String),
    AltUpload(String),
    Scheduler(bool),
    Start(String),
    End(String),
    Days(ScheduleDays),
    LimitUtp(bool),
    LimitLan(bool),
}

/// 設定頁「Proxy 伺服器」的輸入內容（連接埠先存成文字）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyForm {
    pub kind: ProxyKind,
    pub host: String,
    pub port: String,
    pub auth: bool,
    pub username: String,
    pub password: String,
    pub hostname_lookup: bool,
    pub bittorrent: bool,
    pub peers: bool,
    pub rss: bool,
    pub general: bool,
}

impl ProxyForm {
    pub(super) fn from_settings(p: &ProxySettings) -> Self {
        ProxyForm {
            kind: p.kind,
            host: p.host.clone(),
            port: p.port.to_string(),
            auth: p.auth,
            username: p.username.clone(),
            password: p.password.clone(),
            hostname_lookup: p.hostname_lookup,
            bittorrent: p.bittorrent,
            peers: p.peers,
            rss: p.rss,
            general: p.general,
        }
    }

    /// 轉成設定；不使用 proxy 時不檢查主機與連接埠。
    pub(super) fn parse(&self, saved: &ProxySettings) -> Result<ProxySettings, BackendError> {
        let port = self.port.trim().parse::<u16>().ok().filter(|&p| p > 0);
        let port = match (self.kind, port) {
            (ProxyKind::None, p) => p.unwrap_or(saved.port),
            (_, Some(p)) => p,
            (_, None) => return Err(BackendError::new("Proxy 的連接埠不正確", "請輸入 1 到 65535 之間的數字")),
        };
        if self.kind != ProxyKind::None && self.host.trim().is_empty() {
            return Err(BackendError::new(
                "沒有填 proxy 伺服器的主機",
                "請輸入主機名稱或 IP 位址，或把類型改成「不使用」",
            ));
        }
        Ok(ProxySettings {
            kind: self.kind,
            host: self.host.trim().to_string(),
            port,
            auth: self.auth,
            username: self.username.clone(),
            password: self.password.clone(),
            hostname_lookup: self.hostname_lookup,
            bittorrent: self.bittorrent,
            peers: self.peers,
            rss: self.rss,
            general: self.general,
        })
    }
}

/// 「Proxy 伺服器」的修改。
#[derive(Clone, Debug)]
pub enum ProxyChange {
    Kind(ProxyKind),
    Host(String),
    Port(String),
    Auth(bool),
    Username(String),
    Password(String),
    HostnameLookup(bool),
    BitTorrent(bool),
    Peers(bool),
    Rss(bool),
    General(bool),
}

/// 設定頁「自動新增 tracker」的輸入內容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoTrackersForm {
    pub enabled: bool,
    pub list: creator::EditorText,
    pub from_url_enabled: bool,
    pub url: String,
}

/// 設定頁「IP 過濾」的輸入內容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpFilterForm {
    pub enabled: bool,
    pub path: String,
    /// 手動封鎖的 IP，一行一個。
    pub banned: creator::EditorText,
}

/// 「IP 過濾」的修改。
#[derive(Clone, Debug)]
pub enum IpFilterChange {
    Enabled(bool),
    Path(String),
    Banned(iced::widget::text_editor::Action),
}

/// 「自動新增 tracker」的修改。
#[derive(Clone, Debug)]
pub enum AutoTrackersChange {
    Enabled(bool),
    List(iced::widget::text_editor::Action),
    FromUrl(bool),
    Url(String),
}

/// 連線設定的修改。
#[derive(Clone, Debug)]
pub enum ConnectionChange {
    Port(String),
    /// qBittorrent 的「隨機」按鈕。
    RandomPort,
    PortForwarding(bool),
    Dht(bool),
    Pex(bool),
    Lsd(bool),
    MaxChecking(String),
    Anonymous(bool),
    Proxy(ProxyChange),
}

/// qBittorrent `OptionsDialog` 的「隨機」：1024～65535 之間的連接埠。
pub(super) fn random_listen_port() -> u16 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    1024 + (h.finish() % (65535 - 1024 + 1)) as u16
}

/// 設定頁「網頁介面」的輸入內容。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebForm {
    pub enabled: bool,
    pub port: String,
    pub other_computers: bool,
    pub username: String,
    /// 新的密碼；空的是不變。
    pub password: String,
    pub show_password: bool,
    /// 用空白或逗號分開。
    pub domains: String,
    pub https: bool,
    pub certificate: String,
    pub private_key: String,
    pub key: KeyChange,
}

/// 金鑰要怎麼改。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum KeyChange {
    #[default]
    Keep,
    /// 新的金鑰：只在這裡看得到，保存的是雜湊。
    New(String),
    Remove,
}

/// 「網頁介面」的修改。
#[derive(Clone, Debug)]
pub enum WebChange {
    Enabled(bool),
    Port(String),
    OtherComputers(bool),
    Username(String),
    Password(String),
    ShowPassword(bool),
    Domains(String),
    Https(bool),
    Certificate(String),
    PrivateKey(String),
    NewKey,
    RemoveKey,
}

impl WebForm {
    fn from_settings(s: &WebSettings) -> Self {
        WebForm {
            enabled: s.enabled,
            port: s.port.to_string(),
            other_computers: s.other_computers,
            username: s.username.clone(),
            password: String::new(),
            show_password: false,
            domains: s.domains.join(" "),
            https: s.https,
            certificate: s.certificate.clone(),
            private_key: s.private_key.clone(),
            key: KeyChange::Keep,
        }
    }

    fn change(&mut self, change: WebChange) {
        match change {
            WebChange::Enabled(v) => self.enabled = v,
            WebChange::Port(v) => self.port = v,
            WebChange::OtherComputers(v) => self.other_computers = v,
            WebChange::Username(v) => self.username = v,
            WebChange::Password(v) => self.password = v,
            WebChange::ShowPassword(v) => self.show_password = v,
            WebChange::Domains(v) => self.domains = v,
            WebChange::Https(v) => self.https = v,
            WebChange::Certificate(v) => self.certificate = v,
            WebChange::PrivateKey(v) => self.private_key = v,
            WebChange::NewKey => {
                if let Some(key) = crate::web::random_text(32) {
                    self.key = KeyChange::New(key);
                }
            }
            WebChange::RemoveKey => self.key = KeyChange::Remove,
        }
    }

    /// 檢查並轉成設定；沒有啟用時不檢查，留著下次用。
    fn parse(&self, saved: &WebSettings) -> Result<WebSettings, BackendError> {
        let port = self.port.trim().parse::<u16>().ok().filter(|p| *p > 0);
        let username = self.username.trim();
        if self.enabled && port.is_none() {
            return Err(BackendError::new("網頁介面的連接埠不正確", "請輸入 1 到 65535 之間的數字"));
        }
        if self.enabled && username.is_empty() {
            return Err(BackendError::new("網頁介面沒有填帳號", "請輸入登入網頁用的帳號"));
        }
        let min = crate::web::settings::MIN_PASSWORD_CHARS;
        let password = match self.password.chars().count() {
            0 => saved.password.clone(),
            n if n < min => {
                return Err(BackendError::new("網頁介面的密碼太短", format!("密碼至少要 {min} 個字元")));
            }
            _ => crate::password::generate(&self.password)
                .ok_or_else(|| BackendError::new("無法產生密碼的雜湊", "請再試一次"))?,
        };
        if self.enabled && password.is_empty() {
            return Err(BackendError::new("網頁介面還沒有密碼", "請設定密碼，沒有密碼不能啟用"));
        }
        let next = WebSettings {
            enabled: self.enabled,
            port: port.unwrap_or(saved.port),
            other_computers: self.other_computers,
            username: if username.is_empty() { saved.username.clone() } else { username.to_string() },
            password,
            api_key: match &self.key {
                KeyChange::Keep => saved.api_key.clone(),
                KeyChange::New(key) => Some(crate::web::settings::hash_key(key)),
                KeyChange::Remove => None,
            },
            domains: self
                .domains
                .split([' ', ',', ';', '，', '、', '\n'])
                .map(|d| d.trim().to_ascii_lowercase())
                .filter(|d| !d.is_empty())
                .collect(),
            https: self.https,
            certificate: self.certificate.trim().to_string(),
            private_key: self.private_key.trim().to_string(),
        };
        // 憑證讀不了就不要保存，不然下次啟動才發現。
        next.server()?;
        Ok(next)
    }
}

/// 設定對話框的內容。主題、單位、動態效果按了就套用；佇列要按「完成」才送出。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettingsForm {
    /// 目前顯示的頁面。
    pub page: SettingsPage,
    /// 連線設定（下次啟動生效）；後端不支援時是 `None`。（下面三個比較大，放在 Box 裡。）
    pub connection: Option<Box<ConnectionForm>>,
    /// 後端沒有佇列時是 `None`（不顯示佇列區塊）。
    pub queue: Option<QueueForm>,
    /// 和 peer 連線用的協定；後端不能選時是 `None`。
    pub peer_protocol: Option<PeerProtocol>,
    /// 加密模式；後端不能選時是 `None`。
    pub encryption: Option<EncryptionMode>,
    pub rss: RssForm,
    pub search: SearchForm,
    /// 解析 peer 的國家／地區（qBittorrent「選項 → 進階 → 解析 peer 的國家」）。
    pub resolve_countries: bool,
    /// 做種限制（全域分享限制）；後端不支援時是 `None`。
    pub share_limits: Option<Box<ShareLimitsForm>>,
    /// 上傳名額（全部、每個 torrent），文字同佇列上限（-1 不限制）；後端不支援時是 `None`。
    pub upload_slots: Option<(String, String)>,
    /// 連線數上限（全部、每個 torrent），同上。
    pub connection_limits: Option<(String, String)>,
    /// 自動新增 tracker；後端不支援時是 `None`。
    pub auto_trackers: Option<Box<AutoTrackersForm>>,
    /// IP 過濾；後端不支援時是 `None`。
    pub ip_filter: Option<Box<IpFilterForm>>,
    /// 速度；後端不支援時是 `None`。
    pub speed: Option<Box<SpeedForm>>,
    /// 下載；後端不支援時是 `None`。
    pub downloads: Option<Box<DownloadsForm>>,
    /// 記錄檔（App 自己的設定，一定有）。
    pub file_log: Box<FileLogForm>,
    pub web: Box<WebForm>,
    /// 「進階」頁的 App 設定。
    pub advanced: AdvancedPrefs,
}

impl SettingsForm {
    /// 改一個欄位；只改表單，按「確定」才送出。後端沒有的設定（`None`）不理會。
    pub(super) fn change(&mut self, message: SettingsMessage) {
        match message {
            SettingsMessage::QueueEnabled(enabled) => {
                let Some(form) = &mut self.queue else { return };
                form.enabled = enabled;
            }
            SettingsMessage::QueueLimit(which, text) => {
                let Some(form) = &mut self.queue else { return };
                let slot = match which {
                    QueueLimit::Downloads => &mut form.max_downloads,
                    QueueLimit::Uploads => &mut form.max_uploads,
                    QueueLimit::Active => &mut form.max_active,
                };
                *slot = text;
            }
            SettingsMessage::PeerProtocol(protocol) => {
                self.peer_protocol = Some(protocol);
            }
            SettingsMessage::Encryption(mode) => {
                self.encryption = Some(mode);
            }
            SettingsMessage::ResolveCountries(enabled) => {
                self.resolve_countries = enabled;
            }
            SettingsMessage::Advanced(change) => {
                let a = &mut self.advanced;
                match change {
                    AdvancedChange::InstanceName(name) => {
                        a.instance_name = name.chars().take(MAX_INSTANCE_NAME).collect()
                    }
                    AdvancedChange::ConfirmRecheck(v) => a.confirm_recheck = v,
                    AdvancedChange::ConfirmRemoveAllTags(v) => a.confirm_remove_all_tags = v,
                }
            }
            SettingsMessage::UploadSlots(per_torrent, text) => {
                let Some(slots) = &mut self.upload_slots else { return };
                if per_torrent {
                    slots.1 = text;
                } else {
                    slots.0 = text;
                }
            }
            SettingsMessage::ConnectionLimits(per_torrent, text) => {
                let Some(limits) = &mut self.connection_limits else { return };
                if per_torrent {
                    limits.1 = text;
                } else {
                    limits.0 = text;
                }
            }
            SettingsMessage::IpFilter(change) => {
                let Some(form) = &mut self.ip_filter else { return };
                match change {
                    IpFilterChange::Enabled(v) => form.enabled = v,
                    IpFilterChange::Path(v) => form.path = v,
                    IpFilterChange::Banned(action) => form.banned.0.perform(action),
                }
            }
            SettingsMessage::AutoTrackers(change) => {
                let Some(form) = &mut self.auto_trackers else { return };
                match change {
                    AutoTrackersChange::Enabled(v) => form.enabled = v,
                    AutoTrackersChange::List(action) => form.list.0.perform(action),
                    AutoTrackersChange::FromUrl(v) => form.from_url_enabled = v,
                    AutoTrackersChange::Url(text) => form.url = text,
                }
            }
            SettingsMessage::Page(page) => {
                self.page = page;
            }
            SettingsMessage::Web(change) => self.web.change(change),
            SettingsMessage::FileLog(change) => match change {
                FileLogChange::Enabled(v) => self.file_log.enabled = v,
                FileLogChange::Path(v) => self.file_log.path = v,
                FileLogChange::Backup(v) => self.file_log.backup = v,
                FileLogChange::MaxSize(v) => self.file_log.max_size = v,
                FileLogChange::DeleteOld(v) => self.file_log.delete_old = v,
                FileLogChange::Age(v) => self.file_log.age = v,
                FileLogChange::AgeType(v) => self.file_log.age_type = v,
            },
            SettingsMessage::Downloads(change) => {
                let Some(form) = &mut self.downloads else { return };
                match change {
                    DownloadsChange::SavePath(v) => form.save_path = v,
                    DownloadsChange::UseDownloadPath(v) => form.use_download_path = v,
                    DownloadsChange::DownloadPath(v) => form.download_path = v,
                    DownloadsChange::AddStopped(v) => form.add_stopped = v,
                    DownloadsChange::Preallocate(v) => form.preallocate = v,
                    DownloadsChange::AppendExtension(v) => form.append_extension = v,
                    DownloadsChange::UnwantedFolder(v) => form.unwanted_folder = v,
                    DownloadsChange::MergeTrackers(v) => form.merge_trackers = v,
                    DownloadsChange::ConfirmMergeTrackers(v) => form.confirm_merge_trackers = v,
                    DownloadsChange::RecheckOnCompletion(v) => form.recheck_on_completion = v,
                    DownloadsChange::AnnounceAllTrackers(v) => form.announce_all_trackers = v,
                    DownloadsChange::AnnounceAllTiers(v) => form.announce_all_tiers = v,
                    DownloadsChange::SizeLimit(v) => form.size_limit = v,
                    DownloadsChange::Auto(v) => form.auto = v,
                    DownloadsChange::ContentLayout(v) => form.content_layout = v,
                    DownloadsChange::StopCondition(v) => form.stop_condition = v,
                    DownloadsChange::ShowAddDialog(v) => form.show_add_dialog = v,
                    DownloadsChange::DeleteTorrentFile(v) => {
                        form.delete_torrent_file = if v { TorrentFileDelete::IfAdded } else { TorrentFileDelete::Never }
                    }
                    DownloadsChange::DeleteCancelled(v) => {
                        if form.delete_torrent_file != TorrentFileDelete::Never {
                            form.delete_torrent_file =
                                if v { TorrentFileDelete::Always } else { TorrentFileDelete::IfAdded };
                        }
                    }
                    DownloadsChange::ExcludedEnabled(v) => form.excluded_enabled = v,
                    DownloadsChange::ExcludedNames(action) => form.excluded_names.0.perform(action),
                    DownloadsChange::ExcludeNoExtension(v) => form.exclude_no_extension = v,
                    DownloadsChange::RunOnAddedEnabled(v) => form.run_on_added_enabled = v,
                    DownloadsChange::RunOnAdded(v) => form.run_on_added = v,
                    DownloadsChange::RunOnFinishedEnabled(v) => form.run_on_finished_enabled = v,
                    DownloadsChange::RunOnFinished(v) => form.run_on_finished = v,
                    DownloadsChange::MailEnabled(v) => form.mail.enabled = v,
                    DownloadsChange::MailSender(v) => form.mail.sender = v,
                    DownloadsChange::MailRecipients(v) => form.mail.recipients = v,
                    DownloadsChange::MailServer(v) => form.mail.server = v,
                    DownloadsChange::MailEncryption(v) => form.mail.encryption = v,
                    DownloadsChange::MailAuth(v) => form.mail.auth = v,
                    DownloadsChange::MailUsername(v) => form.mail.username = v,
                    DownloadsChange::MailPassword(v) => form.mail.password = v,
                    DownloadsChange::MailShowPassword(v) => form.mail_show_password = v,
                    // 由 `App::update_settings` 處理（要寄信）。
                    DownloadsChange::MailTest => {}
                    DownloadsChange::WatchAdd => form.watched_folders.push(crate::watch::WatchedFolder::new("")),
                    DownloadsChange::WatchRemove(i) => {
                        if i < form.watched_folders.len() {
                            form.watched_folders.remove(i);
                        }
                    }
                    DownloadsChange::WatchPath(i, v) => {
                        if let Some(f) = form.watched_folders.get_mut(i) {
                            f.path = v;
                        }
                    }
                    DownloadsChange::WatchRecursive(i, v) => {
                        if let Some(f) = form.watched_folders.get_mut(i) {
                            f.recursive = v;
                        }
                    }
                    DownloadsChange::WatchSavePath(i, v) => {
                        if let Some(f) = form.watched_folders.get_mut(i) {
                            f.save_path = v;
                        }
                    }
                    DownloadsChange::WatchCategory(i, v) => {
                        if let Some(f) = form.watched_folders.get_mut(i) {
                            f.category = v;
                        }
                    }
                }
            }
            SettingsMessage::Speed(change) => {
                let Some(form) = &mut self.speed else { return };
                match change {
                    SpeedChange::Download(v) => form.download = v,
                    SpeedChange::Upload(v) => form.upload = v,
                    SpeedChange::AltDownload(v) => form.alt_download = v,
                    SpeedChange::AltUpload(v) => form.alt_upload = v,
                    SpeedChange::Scheduler(v) => form.scheduler = v,
                    SpeedChange::Start(v) => form.start = v,
                    SpeedChange::End(v) => form.end = v,
                    SpeedChange::Days(v) => form.days = v,
                    SpeedChange::LimitUtp(v) => form.limit_utp = v,
                    SpeedChange::LimitLan(v) => form.limit_lan = v,
                }
            }
            SettingsMessage::Connection(change) => {
                let Some(form) = &mut self.connection else { return };
                match change {
                    ConnectionChange::Port(text) => form.port = text,
                    ConnectionChange::RandomPort => form.port = random_listen_port().to_string(),
                    ConnectionChange::PortForwarding(v) => form.port_forwarding = v,
                    ConnectionChange::Dht(v) => form.dht = v,
                    ConnectionChange::Pex(v) => form.pex = v,
                    ConnectionChange::Lsd(v) => form.lsd = v,
                    ConnectionChange::MaxChecking(text) => form.max_checking = text,
                    ConnectionChange::Anonymous(v) => form.anonymous = v,
                    ConnectionChange::Proxy(change) => {
                        let p = &mut form.proxy;
                        match change {
                            ProxyChange::Kind(v) => p.kind = v,
                            ProxyChange::Host(v) => p.host = v,
                            ProxyChange::Port(v) => p.port = v,
                            ProxyChange::Auth(v) => p.auth = v,
                            ProxyChange::Username(v) => p.username = v,
                            ProxyChange::Password(v) => p.password = v,
                            ProxyChange::HostnameLookup(v) => p.hostname_lookup = v,
                            ProxyChange::BitTorrent(v) => p.bittorrent = v,
                            ProxyChange::Peers(v) => p.peers = v,
                            ProxyChange::Rss(v) => p.rss = v,
                            ProxyChange::General(v) => p.general = v,
                        }
                    }
                }
            }
        }
    }
}

/// 上限的文字：不限制寫成 -1（同 qBittorrent）。
pub(super) fn limit_text(limit: Option<u32>) -> String {
    limit.map(|v| v.to_string()).unwrap_or_else(|| "-1".to_string())
}

/// 解析上限：空白、-1、∞ 表示不限制。
pub fn parse_limit(text: &str) -> Option<Option<u32>> {
    match text.trim() {
        "" | "-1" | "∞" => Some(None),
        other => other.parse::<u32>().ok().map(Some),
    }
}

impl App {
    pub(super) fn update_settings(&mut self, message: SettingsMessage) -> Task<Message> {
        let Some(Dialog::Settings(form)) = &mut self.dialog else { return Task::none() };
        if let (SettingsMessage::Downloads(DownloadsChange::MailTest), Some(downloads)) =
            (&message, &mut form.downloads)
        {
            let settings = downloads.mail_settings();
            if let Err(e) = settings.check() {
                self.notice = Some(e);
                return Task::none();
            }
            downloads.mail_testing = true;
            self.notice = Some("正在寄出測試郵件…".into());
            return Task::perform(
                async move {
                    let (subject, body) = crate::mail::test_mail();
                    crate::mail::send(&settings, &subject, &body).await
                },
                Message::TestMailSent,
            );
        }
        form.change(message);
        Task::none()
    }

    /// 設定對話框：佇列的欄位用後端目前的設定預先填好。
    pub fn new_settings_dialog(&self) -> Dialog {
        Dialog::Settings(SettingsForm {
            queue: self.backend.queue_settings().map(|q| QueueForm {
                enabled: q.enabled,
                max_downloads: limit_text(q.max_downloads),
                max_uploads: limit_text(q.max_uploads),
                max_active: limit_text(q.max_active),
            }),
            peer_protocol: self.backend.peer_protocol(),
            encryption: self.backend.encryption(),
            rss: RssForm::from_settings(&self.rss.settings),
            search: SearchForm::from_settings(&self.search_settings),
            resolve_countries: self.resolve_countries,
            web: Box::new(WebForm::from_settings(&self.web_settings)),
            advanced: self.advanced.clone(),
            share_limits: self.backend.global_share_limits().map(|l| Box::new(ShareLimitsForm::from_limits(&l))),
            upload_slots: self.backend.upload_slots().map(|s| (limit_text(s.global), limit_text(s.per_torrent))),
            connection_limits: self
                .backend
                .connection_limits()
                .map(|l| (limit_text(l.global), limit_text(l.per_torrent))),
            ip_filter: self.backend.ip_filter().map(|f| {
                Box::new(IpFilterForm {
                    enabled: f.enabled,
                    path: f.path,
                    banned: creator::EditorText(iced::widget::text_editor::Content::with_text(&f.banned.join("\n"))),
                })
            }),
            auto_trackers: self.backend.auto_trackers().map(|a| {
                Box::new(AutoTrackersForm {
                    enabled: a.enabled,
                    list: creator::EditorText(iced::widget::text_editor::Content::with_text(&a.list)),
                    from_url_enabled: a.from_url_enabled,
                    url: a.url,
                })
            }),
            page: SettingsPage::default(),
            speed: self.backend.speed_settings().map(|s| Box::new(SpeedForm::from_settings(&s))),
            downloads: self.backend.download_settings().map(|d| Box::new(DownloadsForm::from_settings(&d))),
            file_log: Box::new(FileLogForm::from_settings(&self.file_log)),
            connection: self.backend.connection_settings().map(|c| {
                Box::new(ConnectionForm {
                    port: c.port.map(|p| p.to_string()).unwrap_or_default(),
                    port_forwarding: c.port_forwarding,
                    dht: c.dht,
                    pex: c.pex,
                    lsd: c.lsd,
                    max_checking: c.max_checking.to_string(),
                    anonymous: c.anonymous,
                    proxy: ProxyForm::from_settings(&c.proxy),
                })
            }),
        })
    }

    /// 按「確定」：每一組設定分開套用，一組的內容不正確時其他組仍然生效；回報第一個錯誤。
    pub(super) fn submit_settings(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        self.advanced =
            AdvancedPrefs { instance_name: form.advanced.instance_name.trim().to_string(), ..form.advanced.clone() };
        let results = [
            self.submit_file_log(form),
            self.submit_rss_and_search(form),
            self.submit_peer_protocol(form),
            self.submit_encryption(form),
            self.submit_global_share_limits(form),
            self.submit_upload_slots(form),
            self.submit_connection(form),
            self.submit_connection_limits(form),
            self.submit_downloads(form),
            self.submit_speed(form),
            self.submit_auto_trackers(form),
            self.submit_ip_filter(form),
            self.submit_web(form),
        ];
        results.into_iter().collect::<Result<(), _>>()?;
        self.submit_queue(form)
    }

    fn submit_file_log(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        form.file_log.parse(&self.file_log).map(|next| {
            // 同 qBittorrent：開著「刪除舊備份」時每次套用都檢查一次。
            if next != self.file_log || next.delete_old {
                self.file_log = next;
                self.apply_file_log();
            }
        })
    }

    fn submit_web(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        let next = form.web.parse(&self.web_settings)?;
        // 上次沒有開成功的（例如連接埠被占用）再試一次。
        let failed = matches!(self.web_status, crate::web::Status::Failed(_));
        if next == self.web_settings && !failed {
            return Ok(());
        }
        if let Some(dir) = self.data_dir() {
            next.save(dir).map_err(|e| {
                BackendError::new("無法保存網頁介面的設定", "請確認資料資料夾可以寫入").with_detail(e.to_string())
            })?;
        }
        self.web_settings = next;
        self.apply_web_settings();
        Ok(())
    }

    fn submit_rss_and_search(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        let rss = form.rss.apply(&self.rss.settings)?;
        self.rss.apply_settings(rss)?;
        let search = form.search.apply()?;
        self.apply_search_settings(search)?;
        self.apply_resolve_countries(form.resolve_countries)
    }

    fn submit_peer_protocol(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match form.peer_protocol {
            Some(protocol) if Some(protocol) != self.backend.peer_protocol() => {
                self.backend.execute(Command::SetPeerProtocol(protocol))
            }
            _ => Ok(()),
        }
    }

    fn submit_encryption(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match form.encryption {
            Some(mode) if Some(mode) != self.backend.encryption() => self.backend.execute(Command::SetEncryption(mode)),
            _ => Ok(()),
        }
    }

    fn submit_global_share_limits(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match &form.share_limits {
            Some(limits) => match limits.parse() {
                Ok(parsed) if Some(parsed) != self.backend.global_share_limits() => {
                    self.backend.execute(Command::SetGlobalShareLimits(parsed))
                }
                Ok(_) => Ok(()),
                Err(hint) => Err(BackendError::new("做種限制的數值不正確", hint)),
            },
            None => Ok(()),
        }
    }

    fn submit_upload_slots(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match &form.upload_slots {
            Some((global, per_torrent)) => match (parse_limit(global), parse_limit(per_torrent)) {
                (Some(global), Some(per_torrent)) => {
                    let slots = UploadSlots { global, per_torrent };
                    if Some(slots) == self.backend.upload_slots() {
                        Ok(())
                    } else {
                        self.backend.execute(Command::SetUploadSlots(slots))
                    }
                }
                _ => Err(BackendError::new("上傳名額必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
            },
            None => Ok(()),
        }
    }

    fn submit_connection(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match (&form.connection, self.backend.connection_settings()) {
            (Some(c), Some(saved)) => {
                let port = match c.port.trim() {
                    "" => Ok(saved.port),
                    text => text.parse::<u16>().ok().filter(|&p| p > 0).map(Some).ok_or(()),
                };
                let checking = c.max_checking.trim().parse::<u32>().ok().filter(|&n| n > 0);
                match (port, checking, c.proxy.parse(&saved.proxy)) {
                    (_, _, Err(e)) => Err(e),
                    (Ok(port), Some(max_checking), Ok(proxy)) => {
                        let next = ConnectionSettings {
                            port,
                            port_forwarding: c.port_forwarding,
                            dht: c.dht,
                            pex: c.pex,
                            lsd: c.lsd,
                            max_checking,
                            anonymous: c.anonymous,
                            proxy,
                        };
                        if next == saved {
                            Ok(())
                        } else {
                            self.backend.execute(Command::SetConnectionSettings(next))
                        }
                    }
                    (Err(()), _, _) => {
                        Err(BackendError::new("監聽埠不正確", "請輸入 1 到 65535 之間的數字，或按「隨機」"))
                    }
                    (_, None, _) => Err(BackendError::new("同時檢查的 torrent 數不正確", "請輸入 1 以上的整數")),
                }
            }
            _ => Ok(()),
        }
    }

    fn submit_connection_limits(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match &form.connection_limits {
            Some((global, per_torrent)) => match (parse_limit(global), parse_limit(per_torrent)) {
                (Some(global), Some(per_torrent)) => {
                    let limits = ConnectionLimits { global, per_torrent };
                    if Some(limits) == self.backend.connection_limits() {
                        Ok(())
                    } else {
                        self.backend.execute(Command::SetConnectionLimits(limits))
                    }
                }
                _ => Err(BackendError::new("連線數上限必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
            },
            None => Ok(()),
        }
    }

    fn submit_auto_trackers(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match (&form.auto_trackers, self.backend.auto_trackers()) {
            (Some(f), Some(saved)) => {
                let url = f.url.trim().to_string();
                let next = AutoTrackers {
                    enabled: f.enabled,
                    list: f.list.text(),
                    from_url_enabled: f.from_url_enabled,
                    url: url.clone(),
                };
                if f.from_url_enabled && !(url.starts_with("http://") || url.starts_with("https://")) {
                    Err(BackendError::new("tracker 清單的網址不正確", "請輸入 http:// 或 https:// 開頭的網址"))
                } else if next == saved {
                    Ok(())
                } else {
                    self.backend.execute(Command::SetAutoTrackers(next))
                }
            }
            _ => Ok(()),
        }
    }

    fn submit_ip_filter(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match (&form.ip_filter, self.backend.ip_filter()) {
            (Some(f), Some(saved)) => {
                let banned: Vec<String> =
                    f.banned.text().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
                let next = IpFilterSettings { enabled: f.enabled, path: f.path.trim().to_string(), banned };
                if next.enabled && next.path.is_empty() {
                    Err(BackendError::new(
                        "沒有填 IP 過濾檔的路徑",
                        "請輸入 .dat、.p2p 或 .p2b 檔的路徑，或取消勾選「啟用 IP 過濾」",
                    ))
                } else if next == saved && !next.enabled {
                    Ok(())
                } else {
                    // 開著時每次都重新讀取過濾檔（qBittorrent 的「重新載入過濾器」）。
                    self.backend.execute(Command::SetIpFilter(next))
                }
            }
            _ => Ok(()),
        }
    }

    fn submit_downloads(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match (&form.downloads, self.backend.download_settings()) {
            (Some(f), Some(_)) if f.size_limit_mib().is_none() => Err(BackendError::new(
                "「.torrent 檔大小上限」的數值不正確",
                format!("請輸入 1 到 {MAX_TORRENT_FILE_SIZE_LIMIT_MIB} 之間的整數（單位 MiB）"),
            )),
            (Some(f), Some(saved)) => {
                let next = f.to_settings();
                let bad = next.excluded_enabled.then_some(()).and_then(|()| {
                    next.excluded_names
                        .iter()
                        .find(|w| regex::RegexBuilder::new(&crate::rss::rule::wildcard_to_regex(w)).build().is_err())
                });
                match bad {
                    Some(bad) => Err(BackendError::new(
                        format!("排除的檔名「{bad}」不是正確的萬用字元樣式"),
                        "請檢查方括號 [ ] 有沒有成對，或刪掉這一行",
                    )),
                    None if next == saved => Ok(()),
                    None => {
                        let watched = if next.watched_folders != saved.watched_folders {
                            crate::watch::validate(&next.watched_folders)
                        } else {
                            Ok(())
                        };
                        // 開啟郵件通知時先檢查設定（關閉時不擋，可以先存著）。
                        let mail = if next.mail.enabled && next.mail != saved.mail {
                            next.mail.check().map_err(|e| BackendError::new("郵件通知的設定不完整", e))
                        } else {
                            Ok(())
                        };
                        watched
                            .and(mail)
                            .and_then(|()| self.backend.execute(Command::SetDownloadSettings(next.clone())))
                    }
                }
            }
            _ => Ok(()),
        }
    }

    fn submit_speed(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match (&form.speed, self.backend.speed_settings()) {
            (Some(f), Some(saved)) => f.to_settings().and_then(|next| {
                if next == saved {
                    Ok(())
                } else {
                    self.backend.execute(Command::SetSpeedSettings(next))
                }
            }),
            _ => Ok(()),
        }
    }

    fn submit_queue(&mut self, form: &SettingsForm) -> Result<(), BackendError> {
        match &form.queue {
            None => Ok(()),
            Some(queue) => {
                let parsed = (
                    parse_limit(&queue.max_downloads),
                    parse_limit(&queue.max_uploads),
                    parse_limit(&queue.max_active),
                );
                match parsed {
                    (Some(max_downloads), Some(max_uploads), Some(max_active)) => {
                        self.backend.execute(Command::SetQueueSettings(QueueSettings {
                            enabled: queue.enabled,
                            max_downloads,
                            max_uploads,
                            max_active,
                        }))
                    }
                    _ => Err(BackendError::new("佇列上限必須是整數", "請輸入 0 以上的數字，-1 表示不限制")),
                }
            }
        }
    }
}
