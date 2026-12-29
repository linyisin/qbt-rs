// qbt-rs — 主程式：對話框：開啟、送出、關閉
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::category_paths::{CategoryDownloadPath, CategoryPaths, PathRules};

/// 單行輸入對話框的用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Rename,
    NewCategory,
    AddTag,
    /// 側欄標籤選單的「新增標籤…」：只建立標籤，不套用到 torrent（qBittorrent `TagFilterWidget::addTag`）。
    CreateTag,
    Move,
    DownloadLimit,
    UploadLimit,
    GlobalDownloadLimit,
    GlobalUploadLimit,
    /// RSS：新增訂閱（輸入網址）。
    RssNewFeed,
    /// RSS：新增資料夾。
    RssNewFolder,
    /// RSS：重新命名 feed 或資料夾。
    RssRename,
    /// RSS：搬到另一個資料夾（輸入資料夾路徑；空白是最上層）。
    RssMove,
    /// 匯出 .torrent 檔（輸入資料夾路徑）。
    ExportTorrent,
}

impl PromptKind {
    pub fn title(self) -> &'static str {
        match self {
            PromptKind::Rename => "重新命名",
            PromptKind::NewCategory => "設定新分類",
            PromptKind::AddTag | PromptKind::CreateTag => "新增標籤",
            PromptKind::Move => "搬移儲存位置",
            PromptKind::DownloadLimit => "下載速率限制",
            PromptKind::UploadLimit => "上傳速率限制",
            PromptKind::GlobalDownloadLimit => "全域下載速率限制",
            PromptKind::GlobalUploadLimit => "全域上傳速率限制",
            PromptKind::RssNewFeed => "新增 RSS 訂閱",
            PromptKind::RssNewFolder => "新增資料夾",
            PromptKind::RssRename => "重新命名",
            PromptKind::RssMove => "移到資料夾",
            PromptKind::ExportTorrent => "匯出 .torrent 檔",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            PromptKind::Rename => "新的名稱",
            PromptKind::NewCategory => "分類名稱，用 / 表示子分類，例如「影片/電影」",
            PromptKind::AddTag => "標籤名稱，多個標籤用逗號分隔",
            PromptKind::CreateTag => "標籤名稱（不能有逗號）",
            PromptKind::Move => "新的資料夾路徑；自動管理的 torrent 會改成手動管理",
            PromptKind::RssNewFeed => "RSS feed 的網址，例如 https://example.com/rss",
            PromptKind::RssNewFolder => "資料夾名稱",
            PromptKind::RssRename => "新的名稱",
            PromptKind::RssMove => "目的資料夾；子資料夾用反斜線（\\）分隔，留空表示最上層",
            PromptKind::ExportTorrent => {
                "存放 .torrent 檔的資料夾（完整路徑）；匯出的內容是目前的 tracker，不一定和原本的檔案相同"
            }
            _ => "單位是 KiB/s，輸入 0 表示不限制",
        }
    }

    pub(super) fn is_limit(self) -> bool {
        matches!(
            self,
            PromptKind::DownloadLimit
                | PromptKind::UploadLimit
                | PromptKind::GlobalDownloadLimit
                | PromptKind::GlobalUploadLimit
        )
    }
}

/// 新增 torrent 對話框的欄位。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddForm {
    /// 連結或檔案路徑。
    pub source: String,
    pub save_path: String,
    /// 自動管理：由分類決定路徑，不看 `save_path`。
    pub auto_managed: bool,
    pub category: String,
    pub start: bool,
    /// 內容配置與停止條件（預設是設定裡的值）。
    pub content_layout: ContentLayout,
    pub stop_condition: StopCondition,
    /// 檔案清單（讀取之後才能選要下載哪些檔案；沒讀取就下載全部）。
    pub preview: PreviewState,
    /// 每次讀取加一；結果回來時比對，來源改過之後的舊結果就丟掉。
    pub preview_request: u64,
    /// 從命令列（或檔案管理員）開啟的 .torrent 檔：設定成「取消加入的也刪除」時，取消就刪除它
    /// （qBittorrent `TorrentFileGuard`）。使用者自己輸入的路徑不會刪除。
    pub opened_file: Option<String>,
}

/// 分類對話框的路徑欄位。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategoryPathsForm {
    pub save_path: String,
    pub download: DownloadPathMode,
    /// 選別的模式時留著，選回「使用」時還在（同 qBittorrent）。
    pub download_path: String,
}

/// 「未完成的 torrent 放在另一個路徑」：預設（跟著上層分類或設定）、使用、不使用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DownloadPathMode {
    #[default]
    Default,
    Yes,
    No,
}

#[derive(Clone, Debug)]
pub enum CategoryPathsChange {
    SavePath(String),
    Download(DownloadPathMode),
    DownloadPath(String),
}

impl CategoryPathsForm {
    pub fn from_paths(paths: &CategoryPaths) -> Self {
        let (download, download_path) = match &paths.download_path {
            CategoryDownloadPath::Default => (DownloadPathMode::Default, String::new()),
            CategoryDownloadPath::No => (DownloadPathMode::No, String::new()),
            CategoryDownloadPath::Yes(path) => (DownloadPathMode::Yes, path.clone()),
        };
        CategoryPathsForm { save_path: paths.save_path.clone(), download, download_path }
    }

    pub fn paths(&self) -> CategoryPaths {
        CategoryPaths {
            save_path: self.save_path.trim().to_string(),
            download_path: match self.download {
                DownloadPathMode::Default => CategoryDownloadPath::Default,
                DownloadPathMode::Yes => CategoryDownloadPath::Yes(self.download_path.trim().to_string()),
                DownloadPathMode::No => CategoryDownloadPath::No,
            },
        }
    }
}

/// 新增對話框裡的檔案清單。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PreviewState {
    /// 還沒讀取：新增時下載全部檔案。
    #[default]
    NotLoaded,
    Loading,
    /// 讀到了；`selected` 是勾選的檔案編號。
    Ready {
        preview: TorrentPreview,
        selected: BTreeSet<usize>,
    },
    /// 讀取失敗的說明（「發生什麼事＋怎麼處理」）。
    Failed(String),
}

/// 命令列帶進來的是連結（磁力連結或網址）還是檔案。
pub(super) fn is_link_source(source: &str) -> bool {
    let lower = source.trim().to_lowercase();
    lower.starts_with("magnet:") || lower.starts_with("http://") || lower.starts_with("https://")
}

/// 副檔名是 .torrent（只刪這種檔案）。
pub(super) fn is_torrent_path(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
}

/// 目前開啟的對話框。
#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    AddLink(AddForm),
    AddFile(AddForm),
    ConfirmRemove {
        ids: Vec<TorrentId>,
        delete_files: bool,
    },
    Prompt {
        kind: PromptKind,
        ids: Vec<TorrentId>,
        value: String,
    },
    /// 刪除 RSS 的 feed 或資料夾前確認。
    ConfirmRssRemove {
        path: String,
    },
    /// 「Torrent 選項」（qBittorrent `TorrentOptionsDialog`）。
    TorrentOptions(Box<TorrentOptionsForm>),
    /// 新增 tracker（qBittorrent `TrackersAdditionDialog`）：一行一個網址，也可以從網址下載清單。
    AddTrackers {
        id: TorrentId,
        text: creator::EditorText,
        list_url: String,
        downloading: bool,
    },
    /// 編輯 tracker 網址（qBittorrent `editSelectedTracker`）。
    EditTracker {
        id: TorrentId,
        old: String,
        value: String,
    },
    /// 永久封鎖使用者前確認（qBittorrent `banSelectedPeers`）。
    ConfirmBanPeers {
        ips: Vec<String>,
    },
    /// 新增使用者（qBittorrent `PeersAdditionDialog`）：一行一個「IP:連接埠」。
    AddPeers {
        id: TorrentId,
        text: creator::EditorText,
    },
    /// RSS 下載器（自動下載規則編輯器）。
    RssDownloader(Box<RuleEditor>),
    /// 搜尋來源（加入、啟用、移除）。
    SearchSources(SourceDialog),
    /// 製作 torrent。
    Creator(Box<CreatorForm>),
    /// RSS「Feed 選項」：網址與更新間隔（秒，0＝預設）。
    RssFeedOptions {
        path: String,
        url: String,
        interval: String,
    },
    Settings(SettingsForm),
    /// 個別 torrent 的分享限制（qBittorrent「Torrent 選項」裡的分享限制）。
    ShareLimits {
        ids: Vec<TorrentId>,
        form: ShareLimitsForm,
    },
    /// 新增或編輯分類（qBittorrent `TorrentCategoryDialog`）；編輯時名稱不能改。
    Category {
        name: String,
        editing: bool,
        paths: CategoryPathsForm,
        form: ShareLimitsForm,
    },
    /// 開啟自動 torrent 管理前確認：檔案可能會搬走。
    ConfirmAutoManaged {
        ids: Vec<TorrentId>,
    },
    About,
    /// 統計（qBittorrent `StatsDialog`）。
    Statistics,
    /// 全部下載完成後的動作，倒數確認（qBittorrent `ShutdownConfirmDialog`）。
    AutoActionConfirm {
        action: crate::power::AutoAction,
        remaining: u32,
        dont_show_again: bool,
        preview: bool,
    },
    /// 設定介面鎖定密碼（qBittorrent `defineUILockPassword`）；`then_lock`：設好就鎖定（從「鎖定」
    /// 打開、還沒有密碼時）。
    LockPassword {
        password: String,
        then_lock: bool,
        show: bool,
    },
    /// 確定要清除鎖定密碼嗎（qBittorrent `clearUILockPassword`，預設按鈕是「取消」）。
    ClearLockPassword,
    /// 手動加入的 torrent 已經在清單裡：要不要合併新來源的 tracker（qBittorrent
    /// `GUIAddTorrentManager`「Torrent 已經存在」）。私人 torrent 只告知不能合併。
    MergeTrackers(crate::backend::DuplicateTorrent),
    /// 重新檢查前確認（qBittorrent `TransferListWidget::recheckSelectedTorrents`「Recheck confirmation」）。
    ConfirmRecheck {
        ids: Vec<TorrentId>,
    },
    /// 移除所有標籤前確認（qBittorrent `confirmRemoveAllTagsForSelection`）。
    ConfirmRemoveAllTags {
        ids: Vec<TorrentId>,
        tags: Vec<String>,
    },
}

/// 命令列選項放進「要加入的 torrent」清單時的寫法；存在的檔案都是完整路徑，不會和它們混淆。
pub const SKIP_DIALOG: &str = "@skip-dialog";
pub const ADD_STOPPED: &str = "@add-stopped";

impl App {
    /// 新增 torrent 的對話框（連結或檔案）開著時的內容。
    pub(super) fn add_form(&mut self) -> Option<&mut AddForm> {
        match &mut self.dialog {
            Some(Dialog::AddLink(form) | Dialog::AddFile(form)) => Some(form),
            _ => None,
        }
    }

    /// 讀取要新增的 torrent 的檔案清單。
    pub(super) fn load_preview(&mut self) -> Task<Message> {
        if let Some(dialog @ (Dialog::AddLink(_) | Dialog::AddFile(_))) = &mut self.dialog {
            let link = matches!(dialog, Dialog::AddLink(_));
            let (Dialog::AddLink(form) | Dialog::AddFile(form)) = dialog else { unreachable!() };
            let source = form.source.trim().to_string();
            if source.is_empty() || form.preview == PreviewState::Loading {
                return Task::none();
            }
            form.preview = PreviewState::Loading;
            form.preview_request += 1;
            let request = form.preview_request;
            let source = if link { AddSource::Url(source) } else { AddSource::File(source) };
            return Task::perform(self.backend.preview(source), move |result| {
                Message::AddPreviewLoaded(request, result)
            });
        }
        Task::none()
    }

    /// 取消或關閉對話框。
    pub(super) fn close_dialog(&mut self) -> Task<Message> {
        // 製作 torrent 中關閉對話框＝取消製作（不留下做到一半的結果）。
        if let Some(Dialog::Creator(form)) = &self.dialog {
            if let Some(job) = &form.job {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        // RSS 下載器關閉時要先存檔（同 qBittorrent：只有「關閉」按鈕，改過的規則已經存好）。
        if matches!(self.dialog, Some(Dialog::RssDownloader(_))) {
            return self.update_rule_editor(RuleMessage::Close);
        }
        // 取消加入開啟的 .torrent 檔：設定成「取消加入的也刪除」時刪除（qBittorrent `TorrentFileGuard`）。
        if let Some(Dialog::AddFile(form)) = &self.dialog {
            let delete =
                self.backend.download_settings().is_some_and(|d| d.delete_torrent_file == TorrentFileDelete::Always);
            if let Some(file) = form.opened_file.as_ref().filter(|f| delete && **f == form.source && is_torrent_path(f))
            {
                if let Err(e) = std::fs::remove_file(file) {
                    eprintln!("無法刪除取消加入的 .torrent 檔 {file}：{e}");
                }
            }
        }
        let was_add = matches!(self.dialog, Some(Dialog::AddLink(_) | Dialog::AddFile(_)));
        // 取消「下載完成後」的動作：放回原本開著的對話框。
        if matches!(self.dialog, Some(Dialog::AutoActionConfirm { .. })) {
            crate::log::log_msg("已取消下載完成後的動作", crate::log::MsgType::Info);
            self.dialog = self.stashed_dialog.take().map(|d| *d);
            return Task::none();
        }
        self.dialog = None;
        if was_add {
            return self.next_queued_add();
        }
        Task::none()
    }

    /// 送出對話框之後的事：設定頁可能要下載 GeoIP；設好鎖定密碼可能要接著鎖。
    pub(super) fn after_submit(&mut self) -> Task<Message> {
        let lock = if std::mem::take(&mut self.lock_after_submit) { self.lock() } else { Task::none() };
        Task::batch([self.geoip_after_settings(), lock])
    }

    /// 「Torrent 已經存在」的回答：「是」就用 `MergeTrackers::Yes` 再加入一次（引擎在找 metadata 之前就
    /// 認出重複，馬上合併）；「否」不做任何事（同 qBittorrent）。
    pub(super) fn answer_merge_trackers(&mut self, duplicate: crate::backend::DuplicateTorrent, merge: bool) {
        if !merge || duplicate.private {
            return;
        }
        let request = AddRequest { merge_trackers: crate::backend::MergeTrackers::Yes, ..duplicate.request };
        if let Err(error) = self.backend.execute(Command::Add(request)) {
            self.report(&error);
        }
    }

    /// 目前開著的分享限制表單（設定頁的做種限制或「分享限制」對話框）。
    pub(super) fn share_limits_form(&mut self) -> Option<&mut ShareLimitsForm> {
        match &mut self.dialog {
            Some(Dialog::Settings(SettingsForm { share_limits: Some(form), .. })) => Some(&mut **form),
            Some(Dialog::ShareLimits { form, .. }) => Some(form),
            Some(Dialog::TorrentOptions(f)) => Some(&mut f.current.share),
            Some(Dialog::Category { form, .. }) => Some(form),
            _ => None,
        }
    }

    /// 手動管理的 torrent 預設的儲存路徑：設定成也用分類的路徑時是分類的，不然是預設的（qBittorrent
    /// `SessionImpl::suggestedSavePath`）。
    pub(super) fn suggested_save_path(&self, category: &str) -> String {
        let by_category = self.backend.download_settings().is_some_and(|d| d.auto.category_paths_in_manual);
        match self.backend.path_rules().filter(|_| by_category) {
            Some(rules) => rules.save_path(category.trim()).display().to_string(),
            None => self.backend.default_save_path(),
        }
    }

    /// 路徑的規則換成 `after` 會影響幾個自動管理的 torrent、會怎麼處理；沒有影響是 `None`。
    pub fn path_change_warning(&self, after: &PathRules, manual_instead: bool) -> Option<String> {
        let before = self.backend.path_rules()?;
        // 每次重畫都會算：同一個分類只算一次。
        let mut moves: HashMap<&str, bool> = HashMap::new();
        let count = self
            .torrents
            .values()
            .filter(|t| t.auto_managed)
            .filter(|t| *moves.entry(&t.category).or_insert_with(|| before.moves(after, &t.category)))
            .count();
        (count > 0).then(|| {
            if manual_instead {
                format!("{count} 個自動管理的 torrent 會改成手動管理，檔案留在原處")
            } else {
                format!("{count} 個自動管理的 torrent 會搬到新的位置")
            }
        })
    }

    pub fn new_add_dialog(&self, link: bool) -> Dialog {
        let downloads = self.backend.download_settings();
        let category = self.filter.category.clone().unwrap_or_default();
        let mut form = AddForm {
            source: String::new(),
            save_path: self.suggested_save_path(&category),
            auto_managed: downloads.as_ref().is_some_and(|d| d.auto.by_default),
            category,
            // 「加入後不要開始下載」（qBittorrent `AddTorrentStopped`）是對話框的預設值。
            start: !downloads.as_ref().is_some_and(|d| d.add_stopped),
            content_layout: downloads.as_ref().map(|d| d.content_layout).unwrap_or_default(),
            stop_condition: downloads.as_ref().map(|d| d.stop_condition).unwrap_or_default(),
            ..AddForm::default()
        };
        // 同 qBittorrent `AddNewTorrentDialog`：已經有 metadata（.torrent 檔）時沒有「收到 metadata 時」，
        // 預設是它的話改成加入後不要開始。
        if !link && form.stop_condition == StopCondition::MetadataReceived {
            form.start = false;
            form.stop_condition = StopCondition::None;
        }
        if link {
            Dialog::AddLink(form)
        } else {
            Dialog::AddFile(form)
        }
    }

    /// 命令列（或檔案管理員、另一份 qbt-rs）開啟的 torrent：設定成顯示新增對話框時排進
    /// `queued_adds` 逐一顯示，否則直接加入（qBittorrent `AddNewTorrentDialog/Enabled`、
    /// `AddTorrentStopped`、`Application::processParams`）。
    pub(super) fn add_from_command_line(&mut self, sources: &[String]) {
        let downloads = self.backend.download_settings();
        let mut show_dialog = downloads.as_ref().is_some_and(|d| d.show_add_dialog);
        let mut stopped = downloads.as_ref().is_some_and(|d| d.add_stopped);
        for source in sources {
            let source = source.trim();
            match source {
                "" => continue,
                // 命令列的 --skip-dialog、--add-stopped：排在這次要加入的 torrent 前面。
                SKIP_DIALOG => {
                    show_dialog = false;
                    continue;
                }
                ADD_STOPPED => {
                    stopped = true;
                    continue;
                }
                _ => {}
            }
            if show_dialog {
                self.queued_adds.push_back(source.to_string());
                continue;
            }
            let request = AddRequest {
                source: if is_link_source(source) {
                    AddSource::Url(source.to_string())
                } else {
                    AddSource::File(source.to_string())
                },
                save_path: String::new(),
                auto_managed: None,
                category: String::new(),
                tags: Vec::new(),
                stopped,
                only_files: None,
                share_limits: Default::default(),
                content_layout: None,
                stop_condition: None,
                merge_trackers: crate::backend::MergeTrackers::Auto,
            };
            if let Err(error) = self.backend.execute(Command::Add(request)) {
                self.report(&error);
            }
        }
    }

    /// 顯示下一個從命令列開啟的 torrent 的新增對話框，並開始讀取檔案清單。
    pub fn next_queued_add(&mut self) -> Task<Message> {
        // 鎖住時先排著，解鎖後再顯示（不然對話框會藏在鎖定畫面後面）。
        if self.dialog.is_some() || self.locked {
            return Task::none();
        }
        let Some(source) = self.queued_adds.pop_front() else {
            return Task::none();
        };
        let link = is_link_source(&source);
        let mut dialog = self.new_add_dialog(link);
        if let Dialog::AddLink(form) | Dialog::AddFile(form) = &mut dialog {
            form.opened_file = (!link).then(|| source.clone());
            form.source = source;
        }
        Task::batch([self.open_dialog(dialog), self.update(Message::AddLoadFiles)])
    }

    pub(super) fn open_dialog(&mut self, dialog: Dialog) -> Task<Message> {
        let has_input = matches!(
            dialog,
            Dialog::AddLink(_)
                | Dialog::AddFile(_)
                | Dialog::Prompt { .. }
                | Dialog::AddPeers { .. }
                | Dialog::AddTrackers { .. }
                | Dialog::EditTracker { .. }
                | Dialog::TorrentOptions(_)
                | Dialog::LockPassword { .. }
        );
        if matches!(dialog, Dialog::SearchSources(_)) {
            self.show_search_notice();
        }
        self.dialog = Some(dialog);
        self.pick_error = None;
        if has_input {
            operation::focus(Id::new(DIALOG_INPUT_ID))
        } else {
            Task::none()
        }
    }

    pub(super) fn submit_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        let rss_auto_download = self.rss.settings.auto_download;
        let result = match &dialog {
            Dialog::AddLink(form) | Dialog::AddFile(form) => {
                self.submit_add(form, matches!(dialog, Dialog::AddLink(_)))
            }
            Dialog::ConfirmRemove { ids, delete_files } => {
                self.backend.execute(Command::Remove { ids: ids.clone(), delete_files: *delete_files })
            }
            Dialog::Prompt { kind, ids, value } => self.submit_prompt(*kind, ids.clone(), value.trim()),
            Dialog::ConfirmRssRemove { path } => self.rss_remove_item(path),
            Dialog::AddTrackers { id, text, .. } => self.submit_add_trackers(id, &text.text()),
            Dialog::EditTracker { id, old, value } => self.backend.execute(Command::EditTracker {
                id: id.clone(),
                old: old.clone(),
                new: value.trim().to_string(),
            }),
            Dialog::ConfirmRecheck { ids } => self.backend.execute(Command::Recheck(ids.clone())),
            Dialog::ConfirmRemoveAllTags { ids, tags } => {
                self.backend.execute(Command::RemoveTags { ids: ids.clone(), tags: tags.clone() })
            }
            Dialog::ConfirmBanPeers { ips } => {
                let result = self.backend.execute(Command::BanPeers(ips.clone()));
                if result.is_ok() {
                    self.peer_list.selected.clear();
                    self.peer_list.anchor = None;
                    self.refresh_details();
                }
                result
            }
            Dialog::AddPeers { id, text } => self.submit_add_peers(id, &text.text()),
            Dialog::RssFeedOptions { path, url, interval } => self.submit_feed_options(path, url, interval),
            // 這幾個沒有「確定」（Enter 不做事），保持開啟。
            Dialog::Creator(_) | Dialog::SearchSources(_) | Dialog::RssDownloader(_) => {
                self.dialog = Some(dialog.clone());
                Ok(())
            }
            Dialog::Settings(form) => self.submit_settings(form),
            Dialog::Category { name, editing, paths, form } => self.submit_category(name, *editing, paths, form),
            Dialog::ConfirmAutoManaged { ids } => {
                self.backend.execute(Command::SetAutoManaged { ids: ids.clone(), enabled: true })
            }
            Dialog::TorrentOptions(form) => self.submit_torrent_options(form),
            Dialog::ShareLimits { ids, form } => match form.parse() {
                Ok(limits) => self.backend.execute(Command::SetShareLimits { ids: ids.clone(), limits }),
                Err(hint) => Err(BackendError::new("分享限制的數值不正確", hint)),
            },
            Dialog::About | Dialog::Statistics => Ok(()),
            Dialog::LockPassword { password, then_lock, .. } => self.submit_lock_password(password, *then_lock),
            // 同 qBittorrent：預設按鈕是「取消」，Enter 不會清掉密碼。
            Dialog::ClearLockPassword => Ok(()),
            // Enter 是預設按鈕：「合併 tracker」設定開著時是「是」。
            Dialog::MergeTrackers(duplicate) => {
                let merge = duplicate.merge_default && !duplicate.private;
                self.answer_merge_trackers(duplicate.clone(), merge);
                Ok(())
            }
            // 同 qBittorrent：預設按鈕是「取消」，Enter 不會讓電腦關機。
            Dialog::AutoActionConfirm { .. } => {
                crate::log::log_msg("已取消下載完成後的動作", crate::log::MsgType::Info);
                self.dialog = self.stashed_dialog.take().map(|d| *d);
                Ok(())
            }
        };
        match result {
            Ok(()) => self.refresh(),
            Err(error) => {
                // 失敗時保留對話框與使用者輸入的內容，讓使用者修正後再試。
                self.dialog = Some(dialog);
                self.report(&error);
            }
        }
        if !rss_auto_download && self.rss.settings.auto_download {
            // 同 qBittorrent `AutoDownloader::setProcessingEnabled`：開啟時處理所有未讀文章。
            self.rss_process_unread();
        }
    }

    fn submit_add(&mut self, form: &AddForm, link: bool) -> Result<(), BackendError> {
        let source = form.source.clone();
        // 讀了檔案清單就只下載勾選的。同 qBittorrent：清單裡選好的檔案是明確的選擇，「排除的檔名」
        // 只套用在沒有讀取清單的時候。
        let only_files = match &form.preview {
            PreviewState::Ready { selected, .. } => Some(selected.iter().copied().collect()),
            _ => None,
        };
        self.backend.execute(Command::Add(AddRequest {
            source: if link { AddSource::Url(source) } else { AddSource::File(source) },
            save_path: if form.auto_managed { String::new() } else { form.save_path.clone() },
            auto_managed: Some(form.auto_managed),
            category: form.category.trim().to_string(),
            tags: Vec::new(),
            stopped: !form.start,
            only_files,
            share_limits: Default::default(),
            content_layout: Some(form.content_layout),
            stop_condition: Some(if form.start { form.stop_condition } else { StopCondition::None }),
            // 手動加入：已經在清單裡時，設定要詢問就先問（qBittorrent `GUIAddTorrentManager`）。
            merge_trackers: crate::backend::MergeTrackers::Ask,
        }))
    }

    fn submit_add_trackers(&mut self, id: &TorrentId, text: &str) -> Result<(), BackendError> {
        // 一行一個；空行在 qBittorrent 是分層級，引擎不分層級，這裡略過。
        let urls: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        if urls.is_empty() {
            Err(BackendError::new("沒有輸入 tracker", "請一行輸入一個 tracker 網址"))
        } else {
            match urls.iter().map(|u| crate::backend::parse_tracker_url(u)).collect::<Result<Vec<_>, _>>() {
                Err(e) => Err(e),
                Ok(urls) => self.backend.execute(Command::AddTrackers { id: id.clone(), urls }),
            }
        }
    }

    fn submit_add_peers(&mut self, id: &TorrentId, text: &str) -> Result<(), BackendError> {
        let lines: Vec<String> = text.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
        let parsed: Result<Vec<std::net::SocketAddr>, String> =
            lines.iter().map(|l| crate::backend::parse_peer_address(l).ok_or_else(|| l.clone())).collect();
        match parsed {
            _ if lines.is_empty() => Err(BackendError::new("沒有輸入使用者", "請至少輸入一個「IP:連接埠」")),
            Err(bad) => Err(BackendError::new(
                format!("「{bad}」不是正確的使用者位址"),
                "格式是「IPv4:連接埠」或「[IPv6]:連接埠」，例如 192.0.2.1:6881",
            )),
            Ok(peers) => {
                let count = peers.len();
                let result = self.backend.execute(Command::AddPeers { id: id.clone(), peers });
                if result.is_ok() {
                    self.notice = Some(format!("已經把 {count} 個使用者加到這個 torrent，正在連線"));
                }
                result
            }
        }
    }

    fn submit_feed_options(&mut self, path: &str, url: &str, interval: &str) -> Result<(), BackendError> {
        let secs = interval.trim();
        match if secs.is_empty() { Some(0) } else { secs.parse::<u64>().ok() } {
            None => Err(BackendError::new("更新間隔必須是 0 以上的整數", "請輸入秒數；0 表示使用設定裡的預設間隔")),
            Some(secs) => {
                let now = unix_ms();
                self.rss.set_feed_options(path, url, secs, now).map(|()| {
                    if let Some(new) = self.rss.session.feed_by_url(url.trim()).map(|f| f.uid.clone()) {
                        if let Some(p) = self.rss.session.path_of(&new) {
                            self.rss_page.selection = RssSelection::Item(p.to_string());
                        }
                    }
                })
            }
        }
    }

    fn submit_category(
        &mut self,
        name: &str,
        editing: bool,
        paths: &CategoryPathsForm,
        form: &ShareLimitsForm,
    ) -> Result<(), BackendError> {
        let name = name.trim().to_string();
        // 同 qBittorrent `Session::isValidCategoryName`。
        let valid = !name.is_empty()
            && !name.contains('\\')
            && !name.starts_with('/')
            && !name.ends_with('/')
            && !name.contains("//");
        if !valid {
            Err(BackendError::new(
                "分類名稱不正確",
                "名稱不能是空白、不能有「\\」、不能用「/」開頭或結尾，也不能有連續的「//」",
            ))
        } else if !editing && self.categories.contains(&name) {
            Err(BackendError::new("已經有這個分類了", "請換一個名稱再試一次"))
        } else {
            match form.parse() {
                Ok(limits) => {
                    // 路徑先檢查，有錯就什麼都不改。
                    let paths = crate::backend::category_paths::checked(paths.paths())?;
                    self.backend.execute(Command::SetCategoryShareLimits { category: name.clone(), limits })?;
                    self.backend.execute(Command::SetCategoryPaths { category: name, paths })
                }
                Err(hint) => Err(BackendError::new("分享限制的數值不正確", hint)),
            }
        }
    }

    fn submit_lock_password(&mut self, password: &str, then_lock: bool) -> Result<(), BackendError> {
        if password.chars().count() < crate::password::MIN_LOCK_PASSWORD_CHARS {
            Err(BackendError::new(
                "鎖定密碼太短",
                format!("密碼至少要 {} 個字元", crate::password::MIN_LOCK_PASSWORD_CHARS),
            ))
        } else {
            match crate::password::generate(password) {
                Some(secret) => {
                    self.lock_password = Some(secret);
                    self.lock_after_submit = then_lock;
                    self.save_ui_state();
                    crate::log::log_msg("已設定介面鎖定密碼", crate::log::MsgType::Info);
                    Ok(())
                }
                None => Err(BackendError::new("無法設定鎖定密碼", "系統沒有提供亂數，請稍後再試")),
            }
        }
    }

    pub(super) fn submit_prompt(
        &mut self,
        kind: PromptKind,
        ids: Vec<TorrentId>,
        value: &str,
    ) -> Result<(), BackendError> {
        if matches!(
            kind,
            PromptKind::RssNewFeed | PromptKind::RssNewFolder | PromptKind::RssRename | PromptKind::RssMove
        ) {
            return self.submit_rss_prompt(kind, value);
        }
        if kind.is_limit() {
            let kib: u64 = value.parse().map_err(|_| {
                BackendError::new("速率限制必須是 0 以上的整數", "請輸入數字（單位 KiB/s），0 表示不限制")
            })?;
            let limit = kib.saturating_mul(1024);
            return self.backend.execute(match kind {
                PromptKind::DownloadLimit => Command::SetDownloadLimit { ids, limit },
                PromptKind::UploadLimit => Command::SetUploadLimit { ids, limit },
                PromptKind::GlobalDownloadLimit => Command::SetGlobalDownloadLimit(limit),
                _ => Command::SetGlobalUploadLimit(limit),
            });
        }
        match kind {
            PromptKind::Rename => match ids.into_iter().next() {
                Some(id) => self.backend.execute(Command::Rename { id, name: value.to_string() }),
                None => Ok(()),
            },
            PromptKind::NewCategory => {
                if value.is_empty() {
                    return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
                }
                self.backend.execute(Command::SetCategory { ids, category: value.to_string() })
            }
            PromptKind::AddTag => {
                let tags: Vec<String> =
                    value.split([',', '，']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
                if tags.is_empty() {
                    return Err(BackendError::new("沒有輸入標籤", "請輸入至少一個標籤名稱"));
                }
                self.backend.execute(Command::AddTags { ids, tags })
            }
            PromptKind::CreateTag => {
                // 同 qBittorrent `Tag::isValid`：去掉前後空白、不能是空白、不能有逗號。
                if value.is_empty() {
                    return Err(BackendError::new("標籤名稱不能是空白", "請輸入標籤名稱"));
                }
                if value.contains([',', '，']) {
                    return Err(BackendError::new("標籤名稱不能有逗號", "逗號用來分隔多個標籤，請拿掉逗號再試一次"));
                }
                if self.tags.iter().any(|t| t == value) {
                    return Err(BackendError::new("已經有這個標籤", "請換一個名稱"));
                }
                self.backend.execute(Command::CreateTag(value.to_string()))
            }
            PromptKind::Move => self.backend.execute(Command::Move { ids, save_path: value.to_string() }),
            PromptKind::ExportTorrent => {
                let count = ids.len();
                let result = self.backend.execute(Command::ExportTorrents { ids, folder: value.to_string() });
                if result.is_ok() {
                    self.notice = Some(format!("已匯出 {count} 個 .torrent 檔到「{value}」"));
                }
                result
            }
            _ => Ok(()),
        }
    }
}
