// qbt-rs — 下載完成後的動作（qBittorrent「工具 → 下載完成後」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）：
//   - src/app/application.cpp 的 allTorrentsFinished：全部下載完成時，依設定結束程式或讓電腦睡眠、
//     休眠、重新開機、關機；先顯示確認（只有「結束」可以設定不再確認）；電腦的動作做完一次就關掉
//     （setShutdownWhenDownloadsComplete(false) 等），「結束」會保留。
//   - src/base/bittorrent/sessionimpl.cpp：有 torrent 剛下載完、而且沒有其他還沒完成的（停止的、
//     錯誤的不算）才算「全部下載完成」。
//   - src/base/utils/os.cpp 的 shutdownComputer：Linux 用 D-Bus 的 logind；macOS 送 Apple 事件給系統；
//     Windows 用 SetSuspendState／InitiateSystemShutdown（關機、重新開機前等 10 秒）。
//
// 和 qBittorrent 不同：Linux 用 `systemctl`（同樣經過 logind 與 polkit 的權限檢查），macOS 用
// `osascript` 叫 System Events，Windows 用 `shutdown.exe` 與 `rundll32 powrprof.dll`，不直接呼叫系統 API。
// macOS 沒有休眠（qBittorrent 在 macOS 也沒有）。

use crate::model::TorrentSnapshot;

/// 下載完成後要做什麼。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AutoAction {
    #[default]
    Disabled,
    Exit,
    Suspend,
    Hibernate,
    Reboot,
    Shutdown,
}

impl AutoAction {
    /// 選單的順序同 qBittorrent `menuAutoShutdownOnDownloadsCompletion`。
    pub const ALL: [AutoAction; 6] = [
        AutoAction::Disabled,
        AutoAction::Exit,
        AutoAction::Suspend,
        AutoAction::Hibernate,
        AutoAction::Reboot,
        AutoAction::Shutdown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AutoAction::Disabled => "不做任何事",
            AutoAction::Exit => "結束 qbt-rs",
            AutoAction::Suspend => "讓電腦睡眠",
            AutoAction::Hibernate => "讓電腦休眠",
            AutoAction::Reboot => "重新開機",
            AutoAction::Shutdown => "關機",
        }
    }

    /// 確認對話框的標題、說明與按鈕（qBittorrent `ShutdownConfirmDialog::initText`）。
    pub fn confirm_texts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            AutoAction::Exit | AutoAction::Disabled => ("確認結束", "全部下載完成，qbt-rs 即將結束。", "立即結束"),
            AutoAction::Suspend => ("確認睡眠", "全部下載完成，電腦即將進入睡眠。", "立即睡眠"),
            AutoAction::Hibernate => ("確認休眠", "全部下載完成，電腦即將休眠。", "立即休眠"),
            AutoAction::Reboot => ("確認重新開機", "全部下載完成，電腦即將重新開機。", "立即重新開機"),
            AutoAction::Shutdown => ("確認關機", "全部下載完成，電腦即將關機。", "立即關機"),
        }
    }

    /// 這個平台做得到嗎（macOS 沒有休眠）。
    pub fn available(self) -> bool {
        !(cfg!(target_os = "macos") && self == AutoAction::Hibernate)
    }

    pub fn key(self) -> &'static str {
        match self {
            AutoAction::Disabled => "disabled",
            AutoAction::Exit => "exit",
            AutoAction::Suspend => "suspend",
            AutoAction::Hibernate => "hibernate",
            AutoAction::Reboot => "reboot",
            AutoAction::Shutdown => "shutdown",
        }
    }

    pub fn from_key(key: &str) -> Option<AutoAction> {
        AutoAction::ALL.into_iter().find(|a| a.key() == key)
    }

    /// 是電腦的動作（做完一次就關掉；「結束」會保留）。
    pub fn is_system(self) -> bool {
        !matches!(self, AutoAction::Disabled | AutoAction::Exit)
    }
}

/// 倒數幾秒後自動執行（qBittorrent `ShutdownConfirmDialog::m_timeout`）。
pub const CONFIRM_SECONDS: u32 = 15;

/// 還沒下載完的（停止的、錯誤的不算；同 qBittorrent `hasUnfinishedTorrents`）。
pub fn is_unfinished(t: &TorrentSnapshot) -> bool {
    !(t.state.is_completed() || t.stopped || t.state.is_errored())
}

/// 要執行的命令：(程式, 參數)。`target_os` 讓測試能檢查每個平台的命令。
pub fn command_for(action: AutoAction, target_os: &str) -> Option<(&'static str, Vec<&'static str>)> {
    use AutoAction::*;
    match (target_os, action) {
        (_, Disabled | Exit) => None,
        ("linux" | "freebsd", Suspend) => Some(("systemctl", vec!["suspend"])),
        ("linux" | "freebsd", Hibernate) => Some(("systemctl", vec!["hibernate"])),
        ("linux" | "freebsd", Reboot) => Some(("systemctl", vec!["reboot"])),
        ("linux" | "freebsd", Shutdown) => Some(("systemctl", vec!["poweroff"])),
        ("macos", Suspend) => Some(("osascript", vec!["-e", "tell application \"System Events\" to sleep"])),
        ("macos", Reboot) => Some(("osascript", vec!["-e", "tell application \"System Events\" to restart"])),
        ("macos", Shutdown) => Some(("osascript", vec!["-e", "tell application \"System Events\" to shut down"])),
        ("macos", Hibernate) => None,
        ("windows", Suspend) => Some(("rundll32.exe", vec!["powrprof.dll,SetSuspendState", "0,1,0"])),
        ("windows", Hibernate) => Some(("shutdown.exe", vec!["/h"])),
        // 同 qBittorrent：關機、重新開機前等 10 秒。
        ("windows", Reboot) => Some(("shutdown.exe", vec!["/r", "/t", "10"])),
        ("windows", Shutdown) => Some(("shutdown.exe", vec!["/s", "/t", "10"])),
        _ => None,
    }
}

/// 讓電腦執行動作。測試時不會真的執行，只記下來。
pub fn run(action: AutoAction) -> Result<(), String> {
    let Some((program, args)) = command_for(action, std::env::consts::OS) else {
        return Err(format!("這個系統不支援「{}」", action.label()));
    };
    crate::log::log_msg(
        format!("全部下載完成，執行「{}」：{program} {}", action.label(), args.join(" ")),
        crate::log::MsgType::Info,
    );
    #[cfg(test)]
    {
        RAN.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(action);
        Ok(())
    }
    #[cfg(not(test))]
    {
        use crate::platform::NoConsole;
        std::process::Command::new(program)
            .args(&args)
            .stdin(std::process::Stdio::null())
            .no_console()
            .spawn()
            .map(crate::autorun::reap)
            .map_err(|e| format!("{program}：{e}"))
    }
}

/// 測試用：記下「執行」過的動作（不會真的讓電腦關機）。
#[cfg(test)]
pub static RAN: std::sync::Mutex<Vec<AutoAction>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{TorrentId, TorrentState};

    #[test]
    fn commands_for_each_platform() {
        assert_eq!(command_for(AutoAction::Shutdown, "linux"), Some(("systemctl", vec!["poweroff"])));
        assert_eq!(command_for(AutoAction::Suspend, "linux"), Some(("systemctl", vec!["suspend"])));
        assert_eq!(command_for(AutoAction::Hibernate, "macos"), None, "macOS 沒有休眠");
        assert_eq!(command_for(AutoAction::Reboot, "windows"), Some(("shutdown.exe", vec!["/r", "/t", "10"])));
        assert_eq!(command_for(AutoAction::Exit, "linux"), None);
        assert_eq!(command_for(AutoAction::Disabled, "windows"), None);
        for a in AutoAction::ALL {
            assert_eq!(AutoAction::from_key(a.key()), Some(a));
        }
        assert!(AutoAction::Reboot.is_system() && !AutoAction::Exit.is_system());
    }

    #[test]
    fn unfinished_means_still_downloading() {
        let t = |state, stopped| {
            let mut t = TorrentSnapshot::new(TorrentId::from("x"), "x", state);
            t.stopped = stopped;
            t
        };
        assert!(is_unfinished(&t(TorrentState::Downloading, false)));
        assert!(is_unfinished(&t(TorrentState::QueuedDownloading, false)), "佇列中的也還沒完成");
        assert!(!is_unfinished(&t(TorrentState::StalledUploading, false)));
        assert!(!is_unfinished(&t(TorrentState::StoppedDownloading, true)), "停止的不算");
        assert!(!is_unfinished(&t(TorrentState::Error, false)), "錯誤的不算");
    }
}
