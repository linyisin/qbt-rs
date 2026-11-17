// qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
// SPDX-License-Identifier: GPL-3.0-or-later

// 資料模型與後端介面裡有一些是給里程碑 4（LibrqbitBackend）或單元測試用的，介面還用不到。
// 接上真正的引擎之後移除這一行，再逐一清掉真的沒用的程式碼。
#![allow(dead_code)]

mod app;
mod backend;
mod format;
mod model;
mod theme;
mod ui;

use std::path::PathBuf;

use iced::Size;

use app::{App, DetailTab, Options, StartDialog, ThemePref};
use ui::menu_bar::MenuId;

const USAGE: &str = "\
用法：qbt-rs [選項]

選項：
  --mock-count <數量>     假資料的 torrent 數量
  --seed <數字>           假資料的亂數種子（同一個種子產生同一組資料）
  --theme <system|light|dark>
                          主題（預設跟隨系統）
  --size <寬x高>          視窗大小，例如 1280x800
  --select <列>           啟動時選取第幾列（從 0 起算）
  --tab <general|trackers|peers|content|speed>
                          詳細面板一開始顯示的分頁
  --menu <file|edit|view|tools|help>
                          啟動時開啟這個選單（除錯用）
  --dialog <add-link|remove|settings|about>
                          啟動時開啟這個對話框（除錯用；remove 要搭配 --select）
  --screenshot <路徑>     畫面穩定後存成 PNG 再結束（除錯用）
  -h, --help              顯示這段說明";

/// 解析啟動參數。錯誤訊息寫成「發生什麼事＋怎麼處理」。
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        let mut value = || args.next().ok_or_else(|| format!("{flag} 後面少了參數值，請參考 --help"));
        match flag.as_str() {
            "--mock-count" => {
                options.mock_count =
                    value()?.parse().map_err(|_| "--mock-count 必須是 0 以上的整數，請重新輸入".to_string())?;
            }
            "--seed" => {
                options.seed = value()?.parse().map_err(|_| "--seed 必須是 0 以上的整數，請重新輸入".to_string())?;
            }
            "--theme" => {
                options.theme = match value()?.as_str() {
                    "system" => ThemePref::System,
                    "light" => ThemePref::Light,
                    "dark" => ThemePref::Dark,
                    other => return Err(format!("不認得主題「{other}」，請改用 system、light 或 dark")),
                };
            }
            "--size" => {
                let raw = value()?;
                let parsed = raw
                    .split_once(['x', 'X'])
                    .and_then(|(w, h)| Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?)))
                    .filter(|(w, h)| *w >= 320.0 && *h >= 240.0);
                let (w, h) = parsed.ok_or_else(|| format!("視窗大小「{raw}」格式不對，請寫成「寬x高」，例如 1280x800（最小 320x240）"))?;
                options.window_size = Size::new(w, h);
            }
            "--select" => {
                options.select =
                    Some(value()?.parse().map_err(|_| "--select 必須是 0 以上的整數，請重新輸入".to_string())?);
            }
            "--tab" => {
                options.tab = match value()?.as_str() {
                    "general" => DetailTab::General,
                    "trackers" => DetailTab::Trackers,
                    "peers" => DetailTab::Peers,
                    "content" => DetailTab::Content,
                    "speed" => DetailTab::Speed,
                    other => {
                        return Err(format!("不認得分頁「{other}」，請改用 general、trackers、peers、content 或 speed"))
                    }
                };
            }
            "--menu" => {
                let raw = value()?;
                options.menu = Some(match raw.as_str() {
                    "file" => MenuId::File,
                    "edit" => MenuId::Edit,
                    "view" => MenuId::View,
                    "tools" => MenuId::Tools,
                    "help" => MenuId::Help,
                    other => return Err(format!("不認得選單「{other}」，請改用 file、edit、view、tools 或 help")),
                });
            }
            "--dialog" => {
                let raw = value()?;
                options.dialog = Some(match raw.as_str() {
                    "add-link" => StartDialog::AddLink,
                    "remove" => StartDialog::Remove,
                    "settings" => StartDialog::Settings,
                    "about" => StartDialog::About,
                    other => return Err(format!("不認得對話框「{other}」，請改用 add-link、remove、settings 或 about")),
                });
            }
            "--screenshot" => options.screenshot = Some(PathBuf::from(value()?)),
            other => return Err(format!("不認得選項「{other}」，請用 --help 查看可用的選項")),
        }
    }
    Ok(Some(options))
}

fn main() -> iced::Result {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("qbt-rs {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let window_size = options.window_size;

    let mut application = iced::application(move || App::boot(options.clone()), App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .window_size(window_size)
        .antialiasing(true)
        .default_font(theme::FONT_UI);
    for font in theme::FONT_BYTES {
        application = application.font(font);
    }
    application.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Options>, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn defaults_without_arguments() {
        let options = parse(&[]).unwrap().unwrap();
        assert_eq!(options.theme, ThemePref::System);
        assert!(options.screenshot.is_none());
    }

    #[test]
    fn parses_every_option() {
        let options = parse(&[
            "--mock-count", "5000", "--seed", "7", "--theme", "light", "--size", "1440x900", "--select", "3", "--tab",
            "peers", "--screenshot", "out.png",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.mock_count, 5000);
        assert_eq!(options.seed, 7);
        assert_eq!(options.theme, ThemePref::Light);
        assert_eq!(options.window_size, Size::new(1440.0, 900.0));
        assert_eq!(options.select, Some(3));
        assert_eq!(options.tab, DetailTab::Peers);
        assert_eq!(options.screenshot, Some(PathBuf::from("out.png")));
    }

    #[test]
    fn help_and_errors() {
        assert!(parse(&["--help"]).unwrap().is_none());
        for bad in [
            &["--theme", "blue"][..],
            &["--size", "abc"],
            &["--size", "10x10"],
            &["--seed"],
            &["--what"],
            &["--menu", "x"],
            &["--dialog", "x"],
        ] {
            let error = parse(bad).unwrap_err();
            assert!(error.contains('請'), "錯誤訊息要說明怎麼處理：{error}");
        }
    }
}
