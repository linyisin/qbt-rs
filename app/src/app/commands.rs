// qbt-rs — 主程式：選取的 torrent 與詳細面板的操作
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

/// 「HTTP 來源」分頁的輸入框。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WebSeedForm {
    pub input: String,
    /// 正在編輯的網址（送出時先移除它再新增輸入的網址）。
    pub editing: Option<String>,
}

impl App {
    /// 「Tracker」分頁的列（網址，照畫面順序）。
    pub fn tracker_keys(&self) -> Vec<String> {
        self.current().map(|t| t.trackers.iter().map(|e| e.url.clone()).collect()).unwrap_or_default()
    }

    /// 詳細面板有焦點、顯示的是 Tracker 分頁。
    pub(super) fn trackers_focused(&self) -> bool {
        self.focus == FocusArea::Details && self.active_tab == DetailTab::Trackers && self.current().is_some()
    }

    /// 「Tracker」分頁的右鍵選單與快捷鍵（qBittorrent `TrackerListWidget`）。
    pub(super) fn tracker_command(&mut self, command: TrackerCommand) -> Task<Message> {
        let Some(id) = self.current().map(|t| t.id.clone()) else { return Task::none() };
        let selected = self.tracker_list.in_order(&self.tracker_keys());
        match command {
            TrackerCommand::Add => {
                return self.open_dialog(Dialog::AddTrackers {
                    id,
                    text: creator::EditorText::default(),
                    list_url: String::new(),
                    downloading: false,
                });
            }
            TrackerCommand::Edit => {
                // 同 qBittorrent：多選時編輯最後一個（鍵盤所在的那一個）。
                let old = self
                    .tracker_list
                    .anchor
                    .clone()
                    .filter(|a| selected.contains(a))
                    .or_else(|| selected.last().cloned());
                if let Some(old) = old {
                    return self.open_dialog(Dialog::EditTracker { id, value: old.clone(), old });
                }
            }
            TrackerCommand::Remove => {
                if !selected.is_empty() {
                    self.run(Command::RemoveTrackers { id, urls: selected });
                    self.tracker_list.clear();
                }
            }
            TrackerCommand::Copy => {
                if !selected.is_empty() {
                    return iced::clipboard::write(selected.join("\n"));
                }
            }
            TrackerCommand::MoveTier { up } => {
                if !selected.is_empty() {
                    self.run(Command::MoveTrackers { id, urls: selected, up });
                }
            }
            TrackerCommand::ReannounceSelected => {
                if !selected.is_empty() {
                    self.run(Command::ReannounceTrackers { id, urls: selected });
                }
            }
            TrackerCommand::ReannounceAll => self.run(Command::Reannounce(vec![id])),
        }
        Task::none()
    }

    /// 詳細面板有焦點、顯示的是使用者分頁。
    pub(super) fn peers_focused(&self) -> bool {
        self.focus == FocusArea::Details && self.active_tab == DetailTab::Peers && self.current().is_some()
    }

    /// 可以新增使用者嗎？不行時回傳原因（同 qBittorrent 停用選單項目的條件，另外加上已停止）。
    pub fn add_peers_blocked(&self) -> Option<&'static str> {
        let t = self.current()?;
        if t.is_private {
            Some("私人 torrent 不能自己新增使用者")
        } else if t.state.is_checking() {
            Some("檢查中的 torrent 不能新增使用者")
        } else if t.state.is_queued() {
            Some("佇列中的 torrent 不能新增使用者")
        } else if t.stopped {
            Some("已停止的 torrent 不能新增使用者，請先開始")
        } else {
            None
        }
    }

    pub(super) fn peer_command(&mut self, command: PeerCommand) -> Task<Message> {
        match command {
            PeerCommand::Add => {
                let Some(id) = self.current().map(|t| t.id.clone()) else { return Task::none() };
                if let Some(why) = self.add_peers_blocked() {
                    self.notice = Some(why.to_string());
                    return Task::none();
                }
                self.open_dialog(Dialog::AddPeers { id, text: creator::EditorText::default() })
            }
            PeerCommand::Copy => {
                if self.peer_list.selected.is_empty() {
                    return Task::none();
                }
                // 同 qBittorrent：一行一個，IPv6 加中括號；照列表順序。
                let text = self
                    .detail
                    .peers
                    .iter()
                    .map(PeerInfo::address)
                    .filter(|k| self.peer_list.selected.contains(k))
                    .collect::<Vec<_>>()
                    .join("\n");
                iced::clipboard::write(text)
            }
            PeerCommand::Ban => {
                let mut ips: Vec<String> = self
                    .detail
                    .peers
                    .iter()
                    .filter(|p| self.peer_list.selected.contains(&p.address()))
                    .map(|p| p.ip.clone())
                    .collect();
                ips.dedup();
                if !ips.is_empty() {
                    self.dialog = Some(Dialog::ConfirmBanPeers { ips });
                }
                Task::none()
            }
        }
    }

    /// 執行後端指令；失敗時把「發生什麼事＋怎麼處理」顯示在訊息列。
    pub(super) fn run(&mut self, command: Command) {
        self.run_ok(command);
    }

    /// 同 [`run`](Self::run)，回傳是否成功（失敗時已經回報）。
    pub(super) fn run_ok(&mut self, command: Command) -> bool {
        match self.backend.execute(command) {
            Ok(()) => {
                self.refresh();
                true
            }
            Err(error) => {
                self.report(&error);
                false
            }
        }
    }

    pub(super) fn report(&mut self, error: &BackendError) {
        if let Some(detail) = &error.detail {
            eprintln!("後端錯誤：{detail}");
        }
        self.notice = Some(error.message());
    }

    pub(super) fn perform(&mut self, action: Action) -> Task<Message> {
        if action == Action::SelectAll {
            self.selection = self.order.iter().cloned().collect();
            self.refresh_details();
            return Task::none();
        }

        let ids = self.selected_ids();
        if ids.is_empty() {
            return Task::none();
        }

        match action {
            Action::Start => self.run(Command::Start(ids)),
            Action::Stop => self.run(Command::Stop(ids)),
            Action::ForceStart => self.run(Command::ForceStart(ids)),
            Action::ToggleStartStop => {
                let any_running = self.selection_any(|t| !t.stopped);
                self.run(if any_running { Command::Stop(ids) } else { Command::Start(ids) });
            }
            Action::Remove => return self.open_dialog(Dialog::ConfirmRemove { ids, delete_files: false }),
            Action::RemoveWithFiles => return self.open_dialog(Dialog::ConfirmRemove { ids, delete_files: true }),
            Action::Recheck if self.advanced.confirm_recheck => {
                return self.open_dialog(Dialog::ConfirmRecheck { ids })
            }
            Action::Recheck => self.run(Command::Recheck(ids)),
            Action::Reannounce => self.run(Command::Reannounce(ids)),
            Action::QueueTop => self.run(Command::QueueTop(ids)),
            Action::QueueUp => self.run(Command::QueueUp(ids)),
            Action::QueueDown => self.run(Command::QueueDown(ids)),
            Action::QueueBottom => self.run(Command::QueueBottom(ids)),
            Action::CopyName => return self.copy(ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.name.clone())),
            Action::CopyHash => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).filter_map(|t| t.info_hash_v1.clone()));
            }
            Action::CopyHashV2 => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).filter_map(|t| t.info_hash_v2.clone()));
            }
            Action::CopySavePath => {
                return self.copy(ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.save_path.clone()));
            }
            Action::Rename => {
                let name = self.torrent(&ids[0]).map(|t| t.name.clone()).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::Rename,
                    ids: vec![ids[0].clone()],
                    value: name,
                });
            }
            Action::NewCategory => {
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::NewCategory, ids, value: String::new() });
            }
            Action::SetCategory(category) => self.run(Command::SetCategory { ids, category }),
            Action::AddTag => {
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::AddTag, ids, value: String::new() });
            }
            Action::RemoveAllTags => {
                let tags: Vec<String> = ids
                    .iter()
                    .filter_map(|id| self.torrent(id))
                    .flat_map(|t| t.tags.iter().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if self.advanced.confirm_remove_all_tags {
                    return self.open_dialog(Dialog::ConfirmRemoveAllTags { ids, tags });
                }
                self.run(Command::RemoveTags { ids, tags });
            }
            Action::ExportTorrent => {
                // 預設是設定裡的儲存路徑（qBittorrent 的資料夾對話框從上次的位置開始）。
                let folder = self.backend.download_settings().map(|d| d.save_path).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::ExportTorrent, ids, value: folder });
            }
            Action::Move => {
                let path = self.torrent(&ids[0]).map(|t| t.save_path.clone()).unwrap_or_default();
                return self.open_dialog(Dialog::Prompt { kind: PromptKind::Move, ids, value: path });
            }
            Action::LimitDownload => {
                let current = self.torrent(&ids[0]).map(|t| t.download_limit / 1024).unwrap_or(0);
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::DownloadLimit,
                    ids,
                    value: current.to_string(),
                });
            }
            Action::LimitUpload => {
                let current = self.torrent(&ids[0]).map(|t| t.upload_limit / 1024).unwrap_or(0);
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::UploadLimit,
                    ids,
                    value: current.to_string(),
                });
            }
            // 同 qBittorrent `setSelectedAutoTMMEnabled`：開啟時檔案可能會搬走，先確認。
            Action::SetAutoManaged(true) => return self.open_dialog(Dialog::ConfirmAutoManaged { ids }),
            Action::SetAutoManaged(false) => self.run(Command::SetAutoManaged { ids, enabled: false }),
            Action::SetSequential(enabled) => self.run(Command::SetSequential { ids, enabled }),
            Action::SetFirstLastPiece(enabled) => self.run(Command::SetFirstLastPiece { ids, enabled }),
            Action::SetSuperSeeding(enabled) => self.run(Command::SetSuperSeeding { ids, enabled }),
            Action::TorrentOptions => return self.open_torrent_options(ids),
            Action::ShareLimits => {
                // 選取的設定都一樣就顯示那一組，不一樣就從「全部預設」開始（同 qBittorrent 的
                // Torrent 選項：不一致的欄位不預先填）。
                let mut limits = ids.iter().filter_map(|id| self.torrent(id)).map(|t| t.share_limits);
                let first = limits.next().unwrap_or_default();
                let same = limits.all(|l| l == first);
                let form = ShareLimitsForm::from_limits(&if same { first } else { Default::default() });
                return self.open_dialog(Dialog::ShareLimits { ids, form });
            }
            Action::SelectAll => {}
        }
        Task::none()
    }

    pub(super) fn update_web_seed(&mut self, message: WebSeedMessage) -> Task<Message> {
        let Some(id) = self.current().map(|t| t.id.clone()) else {
            return Task::none();
        };
        match message {
            WebSeedMessage::Input(text) => self.web_seed_form.input = text,
            WebSeedMessage::Submit => match crate::backend::parse_web_seed_url(&self.web_seed_form.input) {
                Err(error) => self.report(&error),
                Ok(url) => {
                    if let Some(old) = self.web_seed_form.editing.take().filter(|old| old != &url) {
                        if let Err(error) =
                            self.backend.execute(Command::RemoveWebSeeds { id: id.clone(), urls: vec![old] })
                        {
                            self.report(&error);
                            return Task::none();
                        }
                    }
                    self.web_seed_form = WebSeedForm::default();
                    self.run(Command::AddWebSeeds { id, urls: vec![url] });
                    self.refresh_details();
                }
            },
            WebSeedMessage::Edit(url) => {
                self.web_seed_form = WebSeedForm { input: url.clone(), editing: Some(url) };
                return operation::focus(Id::new(WEB_SEED_INPUT_ID));
            }
            WebSeedMessage::CancelEdit => self.web_seed_form = WebSeedForm::default(),
            WebSeedMessage::Remove(url) => {
                if self.web_seed_form.editing.as_ref() == Some(&url) {
                    self.web_seed_form = WebSeedForm::default();
                }
                self.run(Command::RemoveWebSeeds { id, urls: vec![url] });
                self.refresh_details();
            }
            WebSeedMessage::Copy(url) => return self.copy(std::iter::once(url)),
        }
        Task::none()
    }

    pub(super) fn copy(&self, lines: impl Iterator<Item = String>) -> Task<Message> {
        let text = lines.collect::<Vec<_>>().join("\n");
        if text.is_empty() {
            Task::none()
        } else {
            iced::clipboard::write(text)
        }
    }

    /// 側欄分類的右鍵選單（同 qBittorrent `CategoryFilterWidget`）。
    pub(crate) fn category_command(&mut self, command: CategoryCommand) -> Task<Message> {
        // 「全部」「未分類」不是真的分類。
        let current = self.filter.category.clone().filter(|c| !c.is_empty());
        let visible = self.order.clone();
        match command {
            CategoryCommand::Add | CategoryCommand::AddSubcategory => {
                // 同 qBittorrent `createCategory`：預先填「父分類/新分類」。
                let parent = if command == CategoryCommand::AddSubcategory {
                    current.unwrap_or_default()
                } else {
                    String::new()
                };
                let name = if parent.is_empty() { "新分類".to_string() } else { format!("{parent}/新分類") };
                let form = ShareLimitsForm::from_limits(&Default::default());
                return self.open_dialog(Dialog::Category {
                    name,
                    editing: false,
                    paths: CategoryPathsForm::default(),
                    form,
                });
            }
            CategoryCommand::Edit => {
                if let Some(name) = current {
                    let own =
                        self.backend.category_share_limits().and_then(|m| m.get(&name).copied()).unwrap_or_default();
                    let form = ShareLimitsForm::from_limits(&own);
                    let paths = self.backend.category_paths().get(&name).cloned().unwrap_or_default();
                    let paths = CategoryPathsForm::from_paths(&paths);
                    return self.open_dialog(Dialog::Category { name, editing: true, paths, form });
                }
            }
            CategoryCommand::Remove => {
                // qBittorrent 直接移除，不再確認（torrent 會改到父分類）。
                if let Some(name) = current {
                    self.run(Command::RemoveCategory(name));
                    self.filter.category = None;
                    return self.filter_changed();
                }
            }
            CategoryCommand::RemoveUnused => {
                // 數量已經包含子分類：是 0 的連子分類都沒有 torrent。
                let unused: Vec<String> =
                    self.counts.categories.iter().filter(|(_, n)| *n == 0).map(|(c, _)| c.clone()).collect();
                for name in unused {
                    self.run(Command::RemoveCategory(name));
                }
            }
            CategoryCommand::StartTorrents => self.run(Command::Start(visible)),
            CategoryCommand::ForceStartTorrents => self.run(Command::ForceStart(visible)),
            CategoryCommand::StopTorrents => self.run(Command::Stop(visible)),
            CategoryCommand::RemoveTorrents => {
                if !visible.is_empty() {
                    return self.open_dialog(Dialog::ConfirmRemove { ids: visible, delete_files: false });
                }
            }
        }
        Task::none()
    }

    /// 側欄標籤的右鍵選單（qBittorrent `TagFilterWidget`）。「全部」「無標籤」不是真的標籤。
    pub(crate) fn tag_command(&mut self, command: TagCommand) -> Task<Message> {
        let current = self.filter.tag.clone().filter(|t| !t.is_empty());
        let visible = self.order.clone();
        match command {
            TagCommand::Add => {
                return self.open_dialog(Dialog::Prompt {
                    kind: PromptKind::CreateTag,
                    ids: Vec::new(),
                    value: String::new(),
                });
            }
            TagCommand::Remove => {
                // qBittorrent 直接移除，不再確認：torrent 不受影響，只是拿掉這個標籤，之後還能再加回來。
                if let Some(name) = current {
                    if self.run_ok(Command::RemoveTag(name.clone())) {
                        self.notice = Some(format!("已移除標籤「{name}」"));
                    }
                    self.filter.tag = None;
                    return self.filter_changed();
                }
            }
            TagCommand::RemoveUnused => {
                let unused: Vec<String> =
                    self.counts.tags.iter().filter(|(_, n)| *n == 0).map(|(t, _)| t.clone()).collect();
                let count = unused.into_iter().filter(|name| self.run_ok(Command::RemoveTag(name.clone()))).count();
                if count > 0 {
                    self.notice = Some(format!("已移除 {count} 個未使用的標籤"));
                }
            }
            TagCommand::StartTorrents => {
                self.run(Command::Start(visible));
            }
            TagCommand::ForceStartTorrents => {
                self.run(Command::ForceStart(visible));
            }
            TagCommand::StopTorrents => {
                self.run(Command::Stop(visible));
            }
            TagCommand::RemoveTorrents => {
                if !visible.is_empty() {
                    return self.open_dialog(Dialog::ConfirmRemove { ids: visible, delete_files: false });
                }
            }
        }
        Task::none()
    }

    /// 「預設」實際用的分享限制：`category` 的設定，再往上是父分類與全域（同 qBittorrent
    /// `categoryShareLimits`）。後端不支援分享限制時回傳 `None`。
    pub fn category_limits(&self, category: &str) -> Option<crate::model::share_limits::ShareLimits> {
        let global = self.backend.global_share_limits()?;
        let own = self.backend.category_share_limits().unwrap_or_default();
        Some(crate::model::share_limits::category_limits(category, &own, &global))
    }
}
