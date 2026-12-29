// qbt-rs — 執行外部程式（qBittorrent「選項 → 下載 → 執行外部程式」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/app/application.cpp 的 runExternalProgram：先把命令列切成參數、去掉多餘的引號，再在每個
//     參數裡代換 %N、%D 等變數，最後不經過 shell 直接執行（避免 torrent 名稱造成命令注入，見
//     qBittorrent issue #10925）。變數由後往前代換，代換後跳過前一個字元。
//   - src/base/utils/string.cpp 的 splitCommand：以空白分隔，雙引號裡的空白不分隔。
//
// 和 qBittorrent 不同：Windows 也用同一套切法（qBittorrent 在 Windows 先代換再交給
// CommandLineToArgvW），也沒有「顯示主控台視窗」選項。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2006  Christophe Dumez
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, write to the Free Software
// Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
//
// In addition, as a special exception, the copyright holders give permission to
// link this program with the OpenSSL project's "OpenSSL" library (or with
// modified versions of it that use the same license as the "OpenSSL" library),
// and distribute the linked executables. You must obey the GNU General Public
// License in all respects for all of the code used other than "OpenSSL".  If you
// modify file(s), you may extend this exception to your version of the file(s),
// but you are not obligated to do so. If you do not wish to do so, delete this
// exception statement from your version.

use std::process::{Command, Stdio};

use crate::platform::NoConsole;

/// 代換變數用的 torrent 資料。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunInfo {
    /// %N
    pub name: String,
    /// %L
    pub category: String,
    /// %G（以逗號分隔）
    pub tags: Vec<String>,
    /// %F：內容路徑（多檔案時同根目錄）
    pub content_path: String,
    /// %R：根目錄（沒有的話是空字串）
    pub root_path: String,
    /// %D
    pub save_path: String,
    /// %C
    pub file_count: usize,
    /// %Z（bytes）
    pub total_size: u64,
    /// %T
    pub current_tracker: String,
    /// %I、%J：沒有時是 `None`（代換成「-」）
    pub info_hash_v1: Option<String>,
    pub info_hash_v2: Option<String>,
    /// %K
    pub id: String,
    /// %M
    pub comment: String,
}

impl RunInfo {
    /// 搬到新的儲存路徑之後的路徑（完成後從未完成的資料夾搬走時用）。
    pub fn retarget(&mut self, save_path: &str) {
        let old = std::mem::replace(&mut self.save_path, save_path.to_string());
        let moved = |p: &str| match std::path::Path::new(p).strip_prefix(&old) {
            Ok(rest) if !p.is_empty() => std::path::Path::new(save_path).join(rest).display().to_string(),
            _ => p.to_string(),
        };
        self.content_path = moved(&self.content_path);
        self.root_path = moved(&self.root_path);
    }
}

/// 「執行外部程式」的說明（同 qBittorrent 設定頁列出的變數）。
pub const HELP: &str = "可用的變數（大小寫有別）：%N 名稱、%L 分類、%G 標籤（以逗號分隔）、%F 內容路徑（多檔案時同根目錄）、\
%R 根目錄、%D 儲存路徑、%C 檔案數、%Z 大小（bytes）、%T 目前的 tracker、%I v1 雜湊值、%J v2 雜湊值、%K torrent ID、%M 註解。\
參數裡有空白時請用雙引號括起來，例如 \"%N\"。程式不經過 shell 執行。";

/// qBittorrent `Utils::String::splitCommand`：空白分隔，雙引號裡的空白不分隔（引號本身保留）。
pub fn split_command(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_quotes = false;
    let mut current = String::new();
    for c in command.chars() {
        if c == ' ' && !in_quotes {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }
        if c == '"' {
            in_quotes = !in_quotes;
        }
        current.push(c);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// 代換一個參數裡的變數（qBittorrent `replaceVariables`：由後往前，代換後跳過前一個字元）。
pub fn replace_variables(arg: &str, info: &RunInfo) -> String {
    let mut chars: Vec<char> = arg.chars().collect();
    let mut i = chars.len() as isize - 2;
    while i >= 0 {
        let at = i as usize;
        if chars[at] != '%' {
            i -= 1;
            continue;
        }
        let value = match chars[at + 1] {
            'C' => Some(info.file_count.to_string()),
            'D' => Some(info.save_path.clone()),
            'F' => Some(info.content_path.clone()),
            'G' => Some(info.tags.join(",")),
            'I' => Some(info.info_hash_v1.clone().unwrap_or_else(|| "-".into())),
            'J' => Some(info.info_hash_v2.clone().unwrap_or_else(|| "-".into())),
            'K' => Some(info.id.clone()),
            'L' => Some(info.category.clone()),
            'M' => Some(info.comment.clone()),
            'N' => Some(info.name.clone()),
            'R' => Some(info.root_path.clone()),
            'T' => Some(info.current_tracker.clone()),
            'Z' => Some(info.total_size.to_string()),
            _ => None,
        };
        if let Some(value) = value {
            chars.splice(at..at + 2, value.chars());
        }
        // 同 qBittorrent：跳過前一個字元，避免它和代換出來的內容組成新的變數。
        i -= 2;
    }
    chars.into_iter().collect()
}

/// 命令列樣板 → 程式與參數（已代換變數）；空白時回傳 `None`。
pub fn prepare(template: &str, info: &RunInfo) -> Option<(String, Vec<String>)> {
    let mut args: Vec<String> = split_command(template.trim())
        .into_iter()
        .map(|arg| {
            // 去掉多餘的引號（qBittorrent 只去掉頭尾成對的）。
            let arg = if arg.len() >= 2 && arg.starts_with('"') && arg.ends_with('"') {
                &arg[1..arg.len() - 1]
            } else {
                &arg
            };
            replace_variables(arg, info)
        })
        .collect();
    if args.is_empty() {
        return None;
    }
    let program = args.remove(0);
    Some((program, args))
}

/// 在背景執行（不等它結束；結束後回收，避免殭屍行程）。失敗時回傳給使用者看的說明。
pub fn run(template: &str, info: &RunInfo) -> Result<(), String> {
    let Some((program, args)) = prepare(template, info) else {
        return Ok(());
    };
    eprintln!("執行外部程式（torrent「{}」）：{program} {args:?}", info.name);
    // 同 qBittorrent：記下實際的命令（變數已代換）。
    crate::log::log_msg(
        format!(
            "執行外部程式。torrent：「{}」，命令：{}",
            info.name,
            std::iter::once(program.as_str()).chain(args.iter().map(String::as_str)).collect::<Vec<_>>().join(" ")
        ),
        crate::log::MsgType::Normal,
    );
    let child = Command::new(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .no_console()
        .spawn()
        .map_err(|e| format!("{program}：{e}"))?;
    reap(child);
    Ok(())
}

/// 不等程序結束，結束後回收（避免殭屍行程）。
pub fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> RunInfo {
        RunInfo {
            name: "電影 2026".into(),
            category: "影片".into(),
            tags: vec!["高畫質".into(), "收藏".into()],
            save_path: "/下載".into(),
            content_path: "/下載/電影 2026".into(),
            root_path: "/下載/電影 2026".into(),
            file_count: 3,
            total_size: 1024,
            info_hash_v1: Some("aa".into()),
            ..RunInfo::default()
        }
    }

    #[test]
    fn splits_like_qbittorrent() {
        assert_eq!(split_command(r#"  /bin/echo  "%N" a"b c"d  "#), vec!["/bin/echo", "\"%N\"", "a\"b c\"d"]);
        assert_eq!(split_command(""), Vec::<String>::new());
    }

    #[test]
    fn replaces_variables() {
        let i = info();
        assert_eq!(replace_variables("%N|%L|%G|%C|%Z|%I|%J", &i), "電影 2026|影片|高畫質,收藏|3|1024|aa|-");
        // 同 qBittorrent：代換後跳過前一個字元，"%%N" 的第一個 % 不會和代換出來的內容再組成變數。
        assert_eq!(replace_variables("%%N", &i), "%電影 2026");
        assert_eq!(replace_variables("%%%N", &RunInfo { name: "N".into(), ..RunInfo::default() }), "%%N");
        assert_eq!(replace_variables("100%", &i), "100%");
        assert_eq!(replace_variables("%x%D", &i), "%x/下載");
    }

    #[test]
    fn names_with_spaces_stay_one_argument() {
        let (program, args) = prepare(r#"notify-send "完成：%N" %F"#, &info()).unwrap();
        assert_eq!(program, "notify-send");
        assert_eq!(args, vec!["完成：電影 2026", "/下載/電影 2026"], "名稱裡的空白不會切開、也不經過 shell");
        // 名稱裡有引號或 shell 符號也只是參數內容。
        let tricky = RunInfo { name: "a\"; rm -rf ~; \"".into(), ..RunInfo::default() };
        let (_, args) = prepare("echo %N", &tricky).unwrap();
        assert_eq!(args, vec!["a\"; rm -rf ~; \""]);
        assert_eq!(prepare("   ", &info()), None);
    }

    #[cfg(unix)]
    #[test]
    fn runs_the_program() {
        let dir = std::env::temp_dir().join(format!("qbt-autorun-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.txt");
        let script = dir.join("write.sh");
        std::fs::write(&script, format!("printf '%s' \"$1\" > '{}'\n", out.display())).unwrap();
        let template = format!("/bin/sh {} \"%N\"", script.display());
        run(&template, &info()).unwrap();
        let start = std::time::Instant::now();
        while !out.exists() && start.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "電影 2026");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(run("/不存在的程式", &info()).is_err());
    }
}
