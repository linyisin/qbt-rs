// qbt-rs — 主程式：視窗、通知區域、鎖定、結束與定時的工作
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

pub(super) const DEFAULT_WINDOW_SIZE: Size = Size::new(1280.0, 800.0);

/// 把截圖存成 PNG。
pub(super) fn save_png(path: &PathBuf, shot: &window::Screenshot) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), shot.size.width, shot.size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&shot.rgba).map_err(|e| e.to_string())
}

impl App {
    /// 每秒：每 10 秒在背景執行緒看一次監視的資料夾（qBittorrent `TorrentFilesWatcher` 的 `WATCH_INTERVAL`）。
    pub(super) fn watch_tick(&mut self, seconds: u32) -> Task<Message> {
        self.watch_ticks += seconds;
        if u64::from(self.watch_ticks) < crate::watch::WATCH_INTERVAL.as_secs() {
            return Task::none();
        }
        let Some(downloads) = self.backend.download_settings().filter(|d| !d.watched_folders.is_empty()) else {
            return Task::none();
        };
        let Some(mut state) = self.watch_state.take() else { return Task::none() };
        self.watch_ticks = 0;
        Task::perform(
            async move {
                let scan = move || {
                    let (found, log) = crate::watch::scan(&downloads.watched_folders, &downloads.save_path, &mut state);
                    crate::watch::ScanResult { state, found, log }
                };
                tokio::task::spawn_blocking(scan).await.unwrap_or_default()
            },
            |result| Message::WatchScanned(Box::new(result)),
        )
    }

    /// 每秒：全部下載完成時開始確認，確認對話框倒數，時間到就執行（qBittorrent `allTorrentsFinished`、
    /// `ShutdownConfirmDialog::updateSeconds`）。
    pub(super) fn auto_action_tick(&mut self) -> Task<Message> {
        use crate::power::{AutoAction, CONFIRM_SECONDS};
        if std::mem::take(&mut self.all_finished) && self.auto_action != AutoAction::Disabled {
            crate::log::log_msg("全部下載完成", crate::log::MsgType::Normal);
            if self.auto_action == AutoAction::Exit && self.dont_confirm_auto_exit {
                return self.perform_auto_action(AutoAction::Exit);
            }
            if !matches!(self.dialog, Some(Dialog::AutoActionConfirm { .. })) {
                self.stashed_dialog = self.dialog.take().map(Box::new);
                self.menu = None;
                self.dialog = Some(Dialog::AutoActionConfirm {
                    action: self.auto_action,
                    remaining: CONFIRM_SECONDS,
                    dont_show_again: false,
                    preview: false,
                });
            }
            // 縮到通知區域時也要看得到確認（qBittorrent 的確認是獨立、置頂的視窗）。
            if self.window.is_none() {
                return self.open_window();
            }
            return Task::none();
        }
        if let Some(Dialog::AutoActionConfirm { action, remaining, preview: false, .. }) = &mut self.dialog {
            *remaining = remaining.saturating_sub(1);
            if *remaining == 0 {
                let action = *action;
                return self.accept_auto_action(action);
            }
        }
        Task::none()
    }

    /// 確認（按下按鈕或倒數結束）。
    pub(super) fn accept_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if let Some(Dialog::AutoActionConfirm { dont_show_again, .. }) = &self.dialog {
            // 同 qBittorrent `ShutdownConfirmDialog::accept`：記下「不要再顯示」。
            self.dont_confirm_auto_exit = *dont_show_again;
        }
        self.dialog = None;
        self.stashed_dialog = None;
        self.perform_auto_action(action)
    }

    pub(super) fn perform_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if action.is_system() {
            // 同 qBittorrent：電腦的動作做完一次就關掉，下次不會自動再做。
            self.auto_action = crate::power::AutoAction::Disabled;
            self.save_ui_state();
            self.backend.save_before_exit();
            crate::file_logger::flush();
            // 關機時系統會直接結束程式：先把下載進度寫進磁碟（不停止，動作失敗時還能繼續下載）。
            return Task::perform(self.backend.flush(), move |()| Message::RunAutoAction(action));
        }
        self.exit()
    }

    pub(super) fn run_auto_action(&mut self, action: crate::power::AutoAction) -> Task<Message> {
        if let Err(why) = crate::power::run(action) {
            let text = format!("無法{}：{why}。請手動操作，或確認系統允許這個帳號{}。", action.label(), action.label());
            crate::log::log_msg(text.clone(), crate::log::MsgType::Critical);
            self.notice = Some(text);
            return Task::none();
        }
        self.exit()
    }

    /// 鎖住介面（qBittorrent `on_actionLock_triggered`）：關掉選單，有通知區域就縮進去；視窗再打開時
    /// 是鎖定畫面。開著的對話框留著，解鎖後還在。
    pub(super) fn lock(&mut self) -> Task<Message> {
        if self.lock_password.is_none() {
            return Task::none();
        }
        self.locked = true;
        self.widget_focus = false;
        self.menu = None;
        self.unlock_input.clear();
        self.unlock_error = None;
        self.unlock_show = false;
        self.save_ui_state();
        let hide = if self.tray.is_some() && self.window.is_some() { self.hide_window() } else { Task::none() };
        Task::batch([hide, operation::focus(Id::new(UNLOCK_INPUT_ID)), self.sync_tray()])
    }

    /// 鎖定畫面按「解鎖」（qBittorrent `unlockUI`）。
    pub(super) fn unlock(&mut self) -> Task<Message> {
        if !self.locked {
            return Task::none();
        }
        let input = std::mem::take(&mut self.unlock_input);
        if self.lock_password.as_deref().is_some_and(|secret| crate::password::verify(secret, &input)) {
            self.locked = false;
            self.widget_focus = false;
            self.unlock_error = None;
            self.save_ui_state();
            let next = self.next_queued_add();
            return Task::batch([self.sync_tray(), next]);
        }
        self.unlock_error = Some("密碼不正確，請再輸入一次".to_string());
        operation::focus(Id::new(UNLOCK_INPUT_ID))
    }

    /// 結束程式前先保存介面設定，關掉視窗，停止引擎（暫停每個 torrent、把下載進度寫進磁碟），
    /// 停好才真的結束（`Message::ExitNow`）。
    pub(super) fn exit(&mut self) -> Task<Message> {
        if std::mem::replace(&mut self.exiting, true) {
            return Task::none();
        }
        // 記下開始與停好的時間：結束得很慢時看得出卡在哪一步。
        crate::log::log_msg("開始結束 qbt-rs", crate::log::MsgType::Info);
        self.save_ui_state();
        // 引擎停止的途中不再接受網頁的操作。
        self.web.apply(None, std::sync::Arc::clone(&self.backend));
        self.backend.save_before_exit();
        crate::file_logger::flush();
        self.menu = None;
        let close = self.window.take().map_or_else(Task::none, window::close);
        Task::batch([close, Task::perform(self.backend.shutdown(), |()| Message::ExitNow)])
    }

    /// 引擎已經停好、資料都寫進磁碟了：真的結束。
    pub(super) fn exit_now(&mut self) -> Task<Message> {
        crate::log::log_msg("qbt-rs 已經可以結束", crate::log::MsgType::Info);
        crate::file_logger::flush();
        if !cfg!(test) {
            let wake = crate::platform::event_loop_waker();
            std::thread::spawn(move || {
                for _ in 0..50 {
                    std::thread::sleep(Duration::from_millis(100));
                    wake();
                }
                // 沒有要保存的東西了，不讓還沒收尾的背景工作（例如等網路回應）把程式留在背景。
                eprintln!("qbt-rs：背景工作沒有在 5 秒內收尾，直接結束");
                std::process::exit(0);
            });
        }
        // 一定要在事件迴圈結束之前：它用的是 winit 的連線。
        #[cfg(target_os = "linux")]
        crate::drop_wayland::stop();
        iced::exit()
    }

    /// 啟動時：照保存的設定開啟網頁介面。`--webui` 是這次執行用的：只聽本機，密碼每次都不同，不保存。
    pub(super) fn start_web(&mut self, temporary: Option<u16>) {
        if let Some(dir) = self.data_dir() {
            self.web_settings = crate::web::settings::WebSettings::load(dir);
        }
        let Some(port) = temporary else {
            if self.web_settings.enabled {
                self.apply_web_settings();
            }
            return;
        };
        let Some(password) = crate::web::random_text(12) else { return };
        let Some(secret) = crate::password::generate(&password) else { return };
        eprintln!("網頁介面：http://127.0.0.1:{port}　帳號 admin　這次執行的密碼 {password}");
        let settings = crate::web::Settings {
            address: std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            username: "admin".into(),
            password: secret,
            api_key: None,
            domains: Vec::new(),
            tls: None,
        };
        self.web.apply(Some(settings), std::sync::Arc::clone(&self.backend));
    }

    /// 照 `web_settings` 開啟、重新開啟或關閉。
    pub(super) fn apply_web_settings(&mut self) {
        match self.web_settings.server() {
            Ok(server) => self.web.apply(server, std::sync::Arc::clone(&self.backend)),
            Err(error) => {
                self.web.apply(None, std::sync::Arc::clone(&self.backend));
                self.web_status_changed(crate::web::Status::Failed(error.to_string()));
            }
        }
    }

    pub(super) fn web_status_changed(&mut self, status: crate::web::Status) {
        use crate::log::{log_msg, MsgType};
        match &status {
            crate::web::Status::Running(url) => log_msg(format!("網頁介面：{url}"), MsgType::Normal),
            crate::web::Status::Off if self.web_status != status => log_msg("網頁介面已關閉", MsgType::Normal),
            crate::web::Status::Off => {}
            crate::web::Status::Failed(why) => {
                log_msg(why.clone(), MsgType::Critical);
                self.notice = Some(why.clone());
            }
        }
        self.web_status = status;
    }

    /// 主視窗的設定。關閉鈕由 App 處理（可能只是縮到通知區域）。
    pub(super) fn window_settings(&self) -> window::Settings {
        window::Settings {
            size: self.window_size,
            icon: tray::window_icon(),
            // 掛上螢幕閱讀器支援之後才顯示（見 a11y.rs）。
            visible: false,
            exit_on_close_request: false,
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: APP_ID.to_string(),
                ..Default::default()
            },
            ..window::Settings::default()
        }
    }

    /// 開啟主視窗；已經開著就移到前景。
    pub(super) fn open_window(&mut self) -> Task<Message> {
        if let Some(id) = self.window {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(self.window_settings());
        self.window = Some(id);
        self.refresh_details();
        let opened = open.then(|id| {
            window::run(id, |window| {
                #[cfg(target_os = "linux")]
                crate::drop_wayland::start(window);
                crate::a11y::attach(window);
            })
            .then(move |()| {
                let scale = window::scale_factor(id).map(|scale| Message::A11y(crate::a11y::Event::Scale(scale)));
                Task::batch([window::set_mode(id, window::Mode::Windowed), scale])
            })
        });
        Task::batch([opened, self.sync_tray()])
    }

    /// 縮到通知區域。Wayland 不能隱藏視窗，所以直接關掉，要顯示時再開一個新的（App 的狀態都還在）。
    pub(super) fn hide_window(&mut self) -> Task<Message> {
        let Some(id) = self.window.take() else {
            return Task::none();
        };
        self.menu = None;
        self.resizing = None;
        Task::batch([window::close(id), self.sync_tray()])
    }

    /// 把目前的速率、替代速率、視窗狀態送給通知區域圖示（有變才送）。
    pub(super) fn sync_tray(&mut self) -> Task<Message> {
        let Some(handle) = &self.tray else {
            return Task::none();
        };
        let units = self.settings.units;
        let state = TrayState {
            window_visible: self.window.is_some(),
            alt_speed: self.capabilities.alt_speed.then_some(self.session.alt_speed_enabled),
            download: format::format_speed(Some(self.session.download_rate), units),
            upload: format::format_speed(Some(self.session.upload_rate), units),
            downloading: self.session.download_rate > 0,
            uploading: self.session.upload_rate > 0,
            locked: self.locked,
        };
        if self.tray_state.as_ref() == Some(&state) {
            return Task::none();
        }
        self.tray_state = Some(state.clone());
        Task::perform(handle.clone().set_state(state), |_| Message::Noop)
    }

    pub(super) fn on_tray(&mut self, event: TrayEvent) -> Task<Message> {
        // 會開對話框的項目要先把視窗叫出來。
        let with_window = |app: &mut App, message: Message| {
            let show = app.open_window();
            let then = app.update(message);
            Task::batch([show, then])
        };
        let task = match event {
            TrayEvent::ToggleWindow => {
                if self.window.is_some() {
                    self.hide_window()
                } else {
                    self.open_window()
                }
            }
            TrayEvent::ShowWindow => self.open_window(),
            // 鎖住時只能叫出視窗（顯示鎖定畫面）；選單的其他項目也已經停用。
            _ if self.locked => Task::none(),
            TrayEvent::AddFile => {
                let dialog = self.new_add_dialog(false);
                with_window(self, Message::OpenDialog(Box::new(dialog)))
            }
            TrayEvent::AddLink => {
                let dialog = self.new_add_dialog(true);
                with_window(self, Message::OpenDialog(Box::new(dialog)))
            }
            TrayEvent::GlobalDownloadLimit => with_window(self, Message::OpenGlobalLimit { upload: false }),
            TrayEvent::GlobalUploadLimit => with_window(self, Message::OpenGlobalLimit { upload: true }),
            TrayEvent::ToggleAltSpeed => {
                if self.capabilities.alt_speed {
                    self.update(Message::ToggleAltSpeed)
                } else {
                    Task::none()
                }
            }
            TrayEvent::StartAll | TrayEvent::StopAll => {
                let ids: Vec<TorrentId> = self.torrents.keys().cloned().collect();
                if !ids.is_empty() {
                    self.run(if event == TrayEvent::StartAll { Command::Start(ids) } else { Command::Stop(ids) });
                }
                Task::none()
            }
            TrayEvent::Exit => return self.exit(),
        };
        let focus = if self.locked { operation::focus(Id::new(UNLOCK_INPUT_ID)) } else { Task::none() };
        Task::batch([task, focus, self.sync_tray()])
    }
}
