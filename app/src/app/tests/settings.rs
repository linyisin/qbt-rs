// qbt-rs — 主程式的測試：設定對話框與保存的設定
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn settings_dialog_submits_queue_settings() {
    let mut app = app(10);
    let _ = app.update(alt("o"));
    let Some(Dialog::Settings(form)) = app.dialog.clone() else { panic!("Alt+O 開啟設定") };
    let queue = form.queue.expect("假資料後端有佇列");
    assert_eq!(queue.max_downloads, "3");

    let _ = app.update(Message::Settings(SettingsMessage::QueueLimit(QueueLimit::Downloads, "abc".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some() && app.notice.is_some(), "不是數字時要提示並保留對話框");

    let _ = app.update(Message::Settings(SettingsMessage::QueueLimit(QueueLimit::Downloads, "8".into())));
    let _ = app.update(Message::Settings(SettingsMessage::QueueLimit(QueueLimit::Active, "-1".into())));
    let _ = app.update(Message::Settings(SettingsMessage::QueueEnabled(false)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let saved = app.backend.queue_settings().unwrap();
    assert_eq!(saved, QueueSettings { enabled: false, max_downloads: Some(8), max_uploads: Some(3), max_active: None });
}

#[test]
fn settings_dialog_saves_peer_protocol() {
    let mut app = app(10);
    assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpAndUtp), "預設同 qBittorrent");
    let _ = app.update(alt("o"));
    let _ = app.update(Message::Settings(SettingsMessage::PeerProtocol(PeerProtocol::TcpOnly)));
    assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpAndUtp), "按「完成」才送出");
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.backend.peer_protocol(), Some(PeerProtocol::TcpOnly));

    let _ = app.update(alt("o"));
    let _ = app.update(Message::Settings(SettingsMessage::Encryption(EncryptionMode::Require)));
    let _ = app.update(Message::DialogSubmit);
    assert_eq!(app.backend.encryption(), Some(EncryptionMode::Require));
}

#[test]
fn limits_parse_like_qbittorrent() {
    assert_eq!(parse_limit("5"), Some(Some(5)));
    assert_eq!(parse_limit(" -1 "), Some(None));
    assert_eq!(parse_limit(""), Some(None));
    assert_eq!(parse_limit("-2"), None);
    assert_eq!(parse_limit("x"), None);
}

#[test]
fn theme_preference() {
    let mut app = app(5);
    assert!(app.is_dark(), "偵測不到系統主題時預設深色");
    let _ = app.update(Message::SystemTheme(iced::theme::Mode::Light));
    assert!(!app.is_dark());
    let _ = app.update(Message::SetTheme(ThemePref::Dark));
    assert!(app.is_dark());
    assert!(app.tokens().is_dark);
    let _ = app.update(Message::SetTheme(ThemePref::Light));
    assert!(!app.is_dark());
}

#[test]
fn settings_pages_and_connection_settings() {
    let mut app = app(10);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let page = |app: &App| match &app.dialog {
        Some(Dialog::Settings(form)) => form.page,
        _ => panic!("設定對話框關掉了"),
    };
    assert_eq!(page(&app), SettingsPage::Behavior);
    // Ctrl+Tab／Ctrl+Shift+Tab 換頁（循環）。
    let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL));
    assert_eq!(page(&app), SettingsPage::Downloads, "同 qBittorrent：行為之後是下載");
    let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL | Modifiers::SHIFT));
    let _ = app.update(key_with(Key::Named(Named::Tab), Modifiers::CTRL | Modifiers::SHIFT));
    assert_eq!(page(&app), SettingsPage::Advanced);

    // 「隨機」給 1024～65535 的埠。
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::RandomPort)));
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    let port: u16 = form.connection.as_ref().unwrap().port.parse().unwrap();
    assert!(port >= 1024);
    // 不正確的值：對話框留著。
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::Port("70000".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "埠超過 65535");
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::Port("6881".into()))));
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::MaxChecking("0".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "同時檢查至少 1 個");
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::MaxChecking("2".into()))));
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::Pex(false))));
    let _ = app.update(Message::Settings(SettingsMessage::Connection(ConnectionChange::PortForwarding(false))));
    let _ = app.update(Message::Settings(SettingsMessage::ConnectionLimits(false, "abc".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "連線數上限要是整數");
    let _ = app.update(Message::Settings(SettingsMessage::ConnectionLimits(false, "-1".into())));
    let _ = app.update(Message::Settings(SettingsMessage::ConnectionLimits(true, "40".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.backend.connection_limits(), Some(ConnectionLimits { global: None, per_torrent: Some(40) }));

    let saved = app.backend.connection_settings().unwrap();
    assert_eq!(
        saved,
        ConnectionSettings {
            port: Some(6881),
            port_forwarding: false,
            dht: true,
            pex: false,
            lsd: true,
            max_checking: 2,
            ..ConnectionSettings::default()
        }
    );

    // Proxy：選了類型就要有主機與正確的連接埠。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let proxy = |c: ProxyChange| Message::Settings(SettingsMessage::Connection(ConnectionChange::Proxy(c)));
    let _ = app.update(proxy(ProxyChange::Kind(ProxyKind::Http)));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "沒有主機");
    let _ = app.update(proxy(ProxyChange::Host(" proxy.example ".into())));
    let _ = app.update(proxy(ProxyChange::Port("0".into())));
    let _ = app.update(Message::DialogSubmit);
    assert!(matches!(app.dialog, Some(Dialog::Settings(_))), "連接埠 0");
    let _ = app.update(proxy(ProxyChange::Port("3128".into())));
    let _ = app.update(proxy(ProxyChange::Rss(true)));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let saved = app.backend.connection_settings().unwrap().proxy;
    assert_eq!(saved.url().as_deref(), Some("http://proxy.example:3128"));
    assert_eq!(saved.rss_url().as_deref(), Some("http://proxy.example:3128"));
    assert_eq!(saved.general_url(), None);
}

#[test]
fn ui_settings_survive_a_restart() {
    let dir = std::env::temp_dir().join(format!("qbt-ui-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut app = app(5);
    app.ui_state_dir = Some(dir.clone());
    app.restore_ui_state(None, None, None);
    let _ = app.update(Message::Tick);
    assert!(!dir.join("ui.json").exists(), "沒有改變：不寫檔");

    let _ = app.update(Message::SetTheme(ThemePref::Dark));
    let _ = app.update(Message::ToggleToolbar);
    let _ = app.update(Message::SetUnits(UnitSystem::Decimal));
    let _ = app.update(Message::Log(LogMessage::Toggle));
    let _ = app.update(Message::TabSelected(DetailTab::Trackers));
    app.columns.iter_mut().find(|c| c.column == Column::Size).unwrap().width = 150.0;
    app.sort = SortSpec { column: Column::Ratio, descending: true, ..app.sort };
    app.details_ratio = 0.45;
    let _ = app.update(Message::Tick);
    assert!(dir.join("ui.json").exists(), "每秒檢查，有變就寫");

    // 「重新啟動」：新的 App 讀回來。
    let mut again = app_with_dir(&dir, None);
    assert_eq!(again.settings.theme, ThemePref::Dark);
    assert!(!again.settings.show_toolbar);
    assert_eq!(again.settings.units, UnitSystem::Decimal);
    assert!(again.log_page.enabled);
    assert_eq!(again.active_tab, DetailTab::Trackers);
    assert_eq!(again.columns.iter().find(|c| c.column == Column::Size).unwrap().width, 150.0);
    assert_eq!((again.sort.column, again.sort.descending), (Column::Ratio, true));
    assert_eq!(again.details_ratio, 0.45);

    // 結束前也會保存。
    let _ = again.update(Message::ToggleToolbar);
    let _ = again.update(Message::Exit);
    assert!(app_with_dir(&dir, None).settings.show_toolbar);
    // 命令列指定的主題優先。
    assert_eq!(app_with_dir(&dir, Some(ThemePref::Light)).settings.theme, ThemePref::Light);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn downloads_settings_page() {
    let mut app = app(10);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::Settings(SettingsMessage::Page(SettingsPage::Downloads)));
    let set = |app: &mut App, c: DownloadsChange| {
        let _ = app.update(Message::Settings(SettingsMessage::Downloads(c)));
    };
    // 「取消加入的也刪除」要先勾「加入後刪除」。
    set(&mut app, DownloadsChange::DeleteCancelled(true));
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    assert_eq!(form.downloads.as_ref().unwrap().delete_torrent_file, TorrentFileDelete::Never);
    set(&mut app, DownloadsChange::DeleteTorrentFile(true));
    set(&mut app, DownloadsChange::DeleteCancelled(true));
    set(&mut app, DownloadsChange::AddStopped(true));
    set(&mut app, DownloadsChange::Preallocate(true));
    set(&mut app, DownloadsChange::AppendExtension(true));
    set(&mut app, DownloadsChange::UnwantedFolder(true));
    set(&mut app, DownloadsChange::UnwantedFolder(false));
    set(&mut app, DownloadsChange::MergeTrackers(true));
    set(&mut app, DownloadsChange::ConfirmMergeTrackers(false));
    set(&mut app, DownloadsChange::SavePath(format!(" {} ", crate::platform::abs("/資料/完成"))));
    set(&mut app, DownloadsChange::ExcludedEnabled(true));
    set(
        &mut app,
        DownloadsChange::ExcludedNames(iced::widget::text_editor::Action::Edit(
            iced::widget::text_editor::Edit::Paste(Arc::new("*.nfo\n\n[壞掉".into())),
        )),
    );
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "萬用字元樣式錯誤：不送出");
    let Some(Dialog::Settings(form)) = &mut app.dialog else { panic!() };
    form.downloads.as_mut().unwrap().excluded_names =
        creator::EditorText(iced::widget::text_editor::Content::with_text("*.nfo\n\nsample"));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let saved = app.backend.download_settings().unwrap();
    assert_eq!(saved.save_path, crate::platform::abs("/資料/完成"));
    assert_eq!(saved.excluded_names, vec!["*.nfo".to_string(), "sample".to_string()], "空白行去掉");
    assert_eq!(saved.delete_torrent_file, TorrentFileDelete::Always);
    assert!(saved.preallocate && saved.append_extension && !saved.unwanted_folder, "磁碟選項");
    assert!(saved.merge_trackers && !saved.confirm_merge_trackers, "合併 tracker");
    // 新增對話框：預設路徑與「加入後不要開始」。
    let Dialog::AddLink(form) = app.new_add_dialog(true) else { panic!() };
    assert_eq!(form.save_path, crate::platform::abs("/資料/完成"));
    assert!(!form.start);
}

#[test]
fn lock_with_password() {
    let mut app = app(3);
    let ctrl = Modifiers::COMMAND;
    // 還沒有密碼：Ctrl+L 先要求設定（同 qBittorrent），設好就鎖定。
    let _ = app.update(key_with(Key::Character("l".into()), ctrl));
    assert!(matches!(app.dialog, Some(Dialog::LockPassword { then_lock: true, .. })));
    let _ = app.update(Message::LockPasswordInput("ab".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some() && !app.locked, "少於 3 個字元");
    let _ = app.update(Message::ShowLockPassword(true));
    assert!(matches!(app.dialog, Some(Dialog::LockPassword { show: true, .. })), "顯示密碼");
    let _ = app.update(Message::LockPasswordInput("開門123".into()));
    let _ = app.update(key(Named::Enter));
    assert!(app.dialog.is_none());
    assert!(app.locked);
    let secret = app.lock_password.clone().expect("存了雜湊");
    assert!(!secret.contains("開門123"), "不存明文");
    assert_eq!((app.ui_state().lock_password, app.ui_state().locked), (Some(secret), true), "存進 ui.json");

    // 鎖住：快捷鍵、通知區域選單都不作用。
    let _ = app.update(key_with(Key::Character("i".into()), ctrl));
    let _ = app.update(Message::Tray(TrayMessage::Event(TrayEvent::AddLink)));
    let _ = app.update(key(Named::Escape));
    assert!(app.dialog.is_none() && app.locked);

    let _ = app.update(Message::ShowLockPassword(true));
    assert!(app.unlock_show, "鎖定畫面也可以顯示密碼");
    // 密碼錯：留在鎖定畫面，說明並清掉輸入。
    let _ = app.update(Message::UnlockInput("開門".into()));
    let _ = app.update(Message::Unlock);
    assert!(app.locked);
    assert!(app.unlock_error.is_some());
    assert!(app.unlock_input.is_empty());
    let _ = app.update(Message::UnlockInput("開門123".into()));
    let _ = app.update(Message::Unlock);
    assert!(!app.locked && app.unlock_error.is_none());

    // 已經有密碼：直接鎖；開著的對話框解鎖後還在。
    let _ = app.update(Message::OpenDialog(Box::new(Dialog::About)));
    let _ = app.update(Message::Lock);
    assert!(app.locked && matches!(app.dialog, Some(Dialog::About)));
    let _ = app.update(Message::UnlockInput("開門123".into()));
    let _ = app.update(Message::Unlock);
    assert!(matches!(app.dialog, Some(Dialog::About)));
    let _ = app.update(Message::CloseDialog);

    // 換密碼：從選單設定，不會鎖。
    let _ = app.update(Message::OpenLockPassword);
    let _ = app.update(Message::LockPasswordInput("新的密碼".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(!app.locked);
    assert!(crate::password::verify(app.lock_password.as_deref().unwrap(), "新的密碼"));

    // 清除密碼：Enter 是取消；按「清除密碼」才清。
    let _ = app.update(Message::OpenClearLockPassword);
    let _ = app.update(key(Named::Enter));
    assert!(app.dialog.is_none() && app.lock_password.is_some());
    let _ = app.update(Message::OpenClearLockPassword);
    let _ = app.update(Message::ClearLockPassword);
    assert!(app.dialog.is_none() && app.lock_password.is_none());
    assert!(
        menu_bar::entries(&app, MenuId::View).iter().any(|e| matches!(e, Entry::Submenu { title: "鎖定密碼", entries }
        if entries.iter().any(|e| matches!(e, Entry::Action { title: "清除密碼…", message: None, .. })))),
        "沒有密碼時「清除」停用"
    );
}

#[test]
fn speed_in_title_bar() {
    let mut app = app(3);
    let id = window::Id::unique();
    assert!(app.title(id).starts_with("qbt-rs "), "預設不顯示（同 qBittorrent）");
    let _ = app.update(Message::ToggleSpeedInTitle);
    app.session.download_rate = 3 * 1024 * 1024 / 2;
    app.session.upload_rate = 0;
    assert!(app.title(id).starts_with("[下載 1.5 MiB/s，上傳 0 B/s] qbt-rs "), "{}", app.title(id));
    assert!(app.ui_state().settings.speed_in_title);
}

/// 「設定 → 進階」（qBittorrent `AdvancedSettings`）：確認對話框、執行個體名稱、
/// .torrent 檔大小上限、完成時重新檢查。
#[test]
fn advanced_settings() {
    let mut app = app(10);
    let window = window::Id::unique();
    assert_eq!(app.advanced, AdvancedPrefs::default());
    assert!(app.advanced.confirm_recheck && app.advanced.confirm_remove_all_tags, "同 qBittorrent 預設要確認");

    // 重新檢查：先確認，按 Enter（預設按鈕）才檢查。
    let id = app.order[0].clone();
    app.selection = std::collections::HashSet::from([id.clone()]);
    let _ = app.perform(Action::Recheck);
    assert!(matches!(&app.dialog, Some(Dialog::ConfirmRecheck { ids }) if *ids == vec![id.clone()]));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let _ = app.update(Message::Tick);
    assert!(app.torrent(&id).is_some_and(|t| t.state.is_checking()), "確認後開始檢查");

    // 移除所有標籤：先確認，取消就不移除。
    app.backend.execute(Command::AddTags { ids: vec![id.clone()], tags: vec!["甲".into(), "乙".into()] }).unwrap();
    let _ = app.update(Message::Tick);
    let _ = app.perform(Action::RemoveAllTags);
    let Some(Dialog::ConfirmRemoveAllTags { tags, .. }) = &app.dialog else { panic!("{:?}", app.dialog) };
    assert!(tags.contains(&"甲".to_string()) && tags.contains(&"乙".to_string()));
    let _ = app.update(Message::CloseDialog);
    let _ = app.update(Message::Tick);
    assert!(app.torrent(&id).is_some_and(|t| t.tags.contains("甲")), "取消就不移除");

    // 進階頁：關掉兩個確認、設定執行個體名稱與大小上限。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::Settings(SettingsMessage::Page(SettingsPage::Advanced)));
    let _ = app.update(Message::Settings(SettingsMessage::Advanced(AdvancedChange::ConfirmRecheck(false))));
    let _ = app.update(Message::Settings(SettingsMessage::Advanced(AdvancedChange::ConfirmRemoveAllTags(false))));
    let _ = app.update(Message::Settings(SettingsMessage::Advanced(AdvancedChange::InstanceName(format!(
        "  公司{}  ",
        "長".repeat(100)
    )))));
    let _ = app.update(Message::Settings(SettingsMessage::Downloads(DownloadsChange::RecheckOnCompletion(true))));
    let _ = app.update(Message::Settings(SettingsMessage::Downloads(DownloadsChange::AnnounceAllTrackers(true))));
    let _ = app.update(Message::Settings(SettingsMessage::Downloads(DownloadsChange::AnnounceAllTiers(false))));
    let _ = app.update(Message::Settings(SettingsMessage::Downloads(DownloadsChange::SizeLimit("0".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "大小上限要 1 以上：不送出");
    let _ = app.update(Message::Settings(SettingsMessage::Downloads(DownloadsChange::SizeLimit(" 5 ".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "{:?}", app.notice);
    let d = app.backend.download_settings().unwrap();
    assert!(d.recheck_on_completion && d.announce_all_trackers && !d.announce_all_tiers);
    assert_eq!(d.torrent_file_size_limit_mib, 5);
    assert!(!app.advanced.confirm_recheck && !app.advanced.confirm_remove_all_tags);
    assert_eq!(app.advanced.instance_name.chars().count(), MAX_INSTANCE_NAME - 2, "前面的空白算在上限裡，送出時去掉");
    assert!(app.title(window).contains(" - 公司長"), "{}", app.title(window));
    assert_eq!(app.ui_state().advanced, app.advanced, "存進 ui.json");

    // 關掉確認之後直接執行。
    let _ = app.perform(Action::RemoveAllTags);
    assert!(app.dialog.is_none());
    let _ = app.update(Message::Tick);
    assert!(app.torrent(&id).is_some_and(|t| t.tags.is_empty()));
    let _ = app.perform(Action::Recheck);
    assert!(app.dialog.is_none());
}

#[test]
fn file_log_settings() {
    use crate::file_logger::AgeType;
    let mut app = app(3);
    assert_eq!(app.file_log, crate::file_logger::FileLogSettings::default(), "預設開啟（同 qBittorrent）");
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let set = |app: &mut App, c: FileLogChange| {
        let _ = app.update(Message::Settings(SettingsMessage::FileLog(c)));
    };
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    assert_eq!((form.file_log.max_size.as_str(), form.file_log.age.as_str()), ("65", "1"), "以 KiB 顯示");

    // 用得到的欄位填錯：不送出。
    set(&mut app, FileLogChange::MaxSize("0".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "備份大小至少 1 KiB");
    set(&mut app, FileLogChange::MaxSize("2048".into()));
    set(&mut app, FileLogChange::Age("366".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "保留時間最多 365");
    set(&mut app, FileLogChange::Path("  ".into()));
    set(&mut app, FileLogChange::Age("14".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "資料夾不能空白");

    set(&mut app, FileLogChange::Path(format!(" {} ", crate::platform::abs("/var/log/qbt-rs"))));
    set(&mut app, FileLogChange::AgeType(AgeType::Days));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let expected = crate::file_logger::FileLogSettings {
        enabled: true,
        path: crate::platform::abs("/var/log/qbt-rs"),
        backup: true,
        max_size: 2048 * 1024,
        delete_old: true,
        age: 14,
        age_type: AgeType::Days,
    };
    assert_eq!(app.file_log, expected);
    assert_eq!(app.ui_state().file_log, expected, "存進 ui.json");

    // 關閉：停用的欄位填錯不擋，保留原本的值。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    set(&mut app, FileLogChange::Enabled(false));
    set(&mut app, FileLogChange::MaxSize("快".into()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.file_log, crate::file_logger::FileLogSettings { enabled: false, ..expected.clone() });

    // 只關掉備份：大小填錯也不擋。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    set(&mut app, FileLogChange::Enabled(true));
    set(&mut app, FileLogChange::Backup(false));
    set(&mut app, FileLogChange::MaxSize(String::new()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    assert_eq!(app.file_log, crate::file_logger::FileLogSettings { backup: false, ..expected });
}

#[test]
fn mail_notification_settings() {
    let mut app = app(3);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::Settings(SettingsMessage::Page(SettingsPage::Downloads)));
    let set = |app: &mut App, c: DownloadsChange| app.update(Message::Settings(SettingsMessage::Downloads(c)));
    let _ = set(&mut app, DownloadsChange::MailEnabled(true));
    let _ = set(&mut app, DownloadsChange::MailSender("qbt@example.com".into()));
    // 沒有收件人：測試郵件不寄、也不能存。
    let _ = set(&mut app, DownloadsChange::MailTest);
    assert!(app.notice.as_deref().is_some_and(|n| n.contains("收件人")), "{:?}", app.notice);
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some());
    assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("郵件通知的設定不完整")), "{:?}", app.notice);
    let _ = set(&mut app, DownloadsChange::MailRecipients(" me@example.com ".into()));
    let _ = set(&mut app, DownloadsChange::MailServer("smtp.example.com".into()));
    let _ = set(&mut app, DownloadsChange::MailEncryption(crate::mail::SmtpEncryption::StartTls));
    let _ = set(&mut app, DownloadsChange::MailAuth(true));
    let _ = set(&mut app, DownloadsChange::MailUsername("我".into()));
    let _ = set(&mut app, DownloadsChange::MailPassword(" 有空白的密碼 ".into()));
    let _ = set(&mut app, DownloadsChange::MailShowPassword(true));
    // 測試郵件：寄送中按鈕停用，寄完在狀態列說明。
    let _ = set(&mut app, DownloadsChange::MailTest);
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    assert!(form.downloads.as_ref().unwrap().mail_testing);
    let _ = app.update(Message::TestMailSent(vec![Err("連不上郵件伺服器".into())]));
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    assert!(!form.downloads.as_ref().unwrap().mail_testing);
    assert_eq!(app.notice.as_deref(), Some("測試郵件沒有寄出：連不上郵件伺服器"));
    let _ = app.update(Message::TestMailSent(vec![Ok(())]));
    assert!(app.notice.as_deref().is_some_and(|n| n.starts_with("已寄出測試郵件")));

    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "{:?}", app.notice);
    let saved = app.backend.download_settings().unwrap().mail;
    assert_eq!(saved.recipients, "me@example.com", "去掉前後空白");
    assert_eq!(saved.password, " 有空白的密碼 ", "密碼照原樣");
    assert_eq!(saved.encryption, crate::mail::SmtpEncryption::StartTls);
    // 關閉時不檢查（可以先存著）。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = set(&mut app, DownloadsChange::MailEnabled(false));
    let _ = set(&mut app, DownloadsChange::MailRecipients(String::new()));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none(), "{:?}", app.notice);
}

#[test]
fn speed_settings_page() {
    use crate::model::speed_schedule::parse_time;
    let mut app = app(10);
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let _ = app.update(Message::Settings(SettingsMessage::Page(SettingsPage::Speed)));
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    let f = form.speed.as_ref().expect("mock 支援速度設定");
    assert_eq!((f.alt_download.as_str(), f.alt_upload.as_str()), ("1024", "256"), "以 KiB/s 顯示");
    assert!(f.limit_utp && f.limit_lan, "預設都套用（同 qBittorrent）");

    // 格式錯誤：留在對話框、不送出。
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Download("快".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some());
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Download("500".into()))));
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Scheduler(true))));
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Start("25:00".into()))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_some(), "時間不對");

    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Start("22:00".into()))));
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::End("6:30".into()))));
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::Days(ScheduleDays::Weekend))));
    let _ = app.update(Message::Settings(SettingsMessage::Speed(SpeedChange::LimitLan(false))));
    let _ = app.update(Message::DialogSubmit);
    assert!(app.dialog.is_none());
    let saved = app.backend.speed_settings().unwrap();
    assert_eq!(saved.download, 500 * 1024);
    assert_eq!(saved.upload, 0);
    assert!(saved.scheduler && !saved.limit_lan && saved.limit_utp);
    assert_eq!(saved.schedule.start, parse_time("22:00").unwrap());
    assert_eq!(saved.schedule.end, parse_time("06:30").unwrap());
    assert_eq!(saved.schedule.days, ScheduleDays::Weekend);
    // 沒開替代速率：全域限制馬上用新的值。
    app.refresh();
    assert_eq!(app.session.download_limit, 500 * 1024);
}

/// 網頁介面：沒有密碼不能啟用；密碼與金鑰只存雜湊；按「完成」才生效。
#[test]
fn web_settings_page() {
    use crate::web::settings::hash_key;
    let mut app = app(3);
    let set = |app: &mut App, c: WebChange| {
        let _ = app.update(Message::Settings(SettingsMessage::Web(c)));
    };
    let submit = |app: &mut App| {
        let _ = app.update(Message::DialogSubmit);
        app.dialog.is_none()
    };
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    set(&mut app, WebChange::Enabled(true));
    assert!(!submit(&mut app), "還沒有密碼");
    set(&mut app, WebChange::Password("1234567".into()));
    assert!(!submit(&mut app), "太短");
    set(&mut app, WebChange::Password("一二三四五六七八".into()));
    set(&mut app, WebChange::Port("0".into()));
    assert!(!submit(&mut app), "連接埠不正確");
    set(&mut app, WebChange::Port(" 9123 ".into()));
    set(&mut app, WebChange::Username(" ".into()));
    assert!(!submit(&mut app), "沒有帳號");
    set(&mut app, WebChange::Username("我".into()));
    set(&mut app, WebChange::Https(true));
    set(&mut app, WebChange::Certificate("/沒有這個檔案".into()));
    assert!(!submit(&mut app), "憑證讀不到");
    set(&mut app, WebChange::Https(false));
    set(&mut app, WebChange::Domains(" NAS.local, b.example ".into()));
    set(&mut app, WebChange::NewKey);
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    let KeyChange::New(key) = form.web.key.clone() else { panic!() };
    assert!(app.web_settings == Default::default(), "還沒按「完成」");
    assert!(submit(&mut app), "{:?}", app.notice);

    let saved = app.web_settings.clone();
    assert!(saved.enabled && !saved.other_computers, "預設只有這台電腦");
    assert_eq!((saved.port, saved.username.as_str()), (9123, "我"));
    assert!(crate::password::verify(&saved.password, "一二三四五六七八"));
    assert_eq!(saved.api_key, Some(hash_key(&key)));
    assert_eq!(saved.domains, ["nas.local", "b.example"]);

    // 再開一次：沒有改的不變，看不到金鑰與密碼。
    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    let Some(Dialog::Settings(form)) = &app.dialog else { panic!() };
    assert!(form.web.password.is_empty() && form.web.key == KeyChange::Keep);
    assert!(submit(&mut app));
    assert_eq!(app.web_settings, saved);

    let _ = app.update(Message::OpenDialog(Box::new(app.new_settings_dialog())));
    set(&mut app, WebChange::RemoveKey);
    set(&mut app, WebChange::Enabled(false));
    set(&mut app, WebChange::Port("x".into()));
    assert!(submit(&mut app), "沒有啟用時不檢查");
    assert_eq!((app.web_settings.api_key.clone(), app.web_settings.port), (None, 9123));
}
