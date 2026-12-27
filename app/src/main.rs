// qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
// SPDX-License-Identifier: GPL-3.0-or-later

// 還沒用到的程式碼（2026-11-17 共 21 處）大多是只有單元測試用的輔助函式，或里程碑 5 才會用到的
// 模型（佇列、強制開始等狀態判斷）。之後逐一改成 `#[cfg(test)]` 或刪掉，再移除這一行。
#![allow(dead_code)]

mod app;
mod backend;
mod format;
mod geoip;
mod autorun;
mod log;
mod file_logger;
mod password;
mod power;
mod watch;
mod mail;
mod ip_filter;
mod ui_state;
mod model;
mod net;
mod rss;
mod search;
mod theme;
mod tray;
mod ui;

use std::path::PathBuf;

use iced::Size;

use app::{App, BackendChoice, DetailTab, Options, StartDialog, ThemePref};
use backend::engine::EngineConfig;
use ui::menu_bar::MenuId;

const USAGE: &str = "\
用法：qbt-rs [選項] [.torrent 檔或磁力連結…]

命令列上的 .torrent 檔與磁力連結會在啟動後直接加入（同 qBittorrent）。

選項：
  --backend <librqbit|mock>
                          BT 引擎（預設 librqbit）；mock 是介面開發用的假資料
  --download-dir <資料夾> 預設下載資料夾（預設是系統的「下載」資料夾；設定頁改過預設儲存路徑後以設定為準）
  --data-dir <資料夾>     qbt-rs 的資料庫與續傳狀態放在哪裡
  --port <埠>             監聽外來連線的埠（預設第一次執行時隨機挑一個並記住）
  --no-upnp               不用 UPnP 自動在路由器上轉送連接埠
  --no-dht                關閉 DHT（不靠 tracker 尋找使用者的網路）
  --no-lsd                關閉區域網路的使用者探索（LSD）
  --no-tray               不在通知區域（系統匣）顯示圖示；關閉視窗就結束程式
  --mock-count <數量>     假資料的 torrent 數量（會改用 mock）
  --seed <數字>           假資料的亂數種子（會改用 mock）
  --theme <system|light|dark>
                          主題（預設用上次的設定，第一次是跟隨系統）
  --size <寬x高>          視窗大小，例如 1280x800（預設用上次的大小）
  --select <列>           啟動時選取第幾列（從 0 起算）
  --tab <general|trackers|peers|http|content|speed>
                          詳細面板一開始顯示的分頁（預設用上次的分頁）
  --menu <file|edit|view|tools|help|torrent|rss-feed|rss-article|category|peers|trackers>
                          啟動時開啟這個選單（除錯用）
  --page <transfers|search|rss|log>
                          啟動時顯示的分頁（除錯用；要先開啟搜尋引擎或 RSS 閱讀器）
  --dialog <add-link|remove|settings|about|rss-downloader|search-plugins|creator|share-limits|category|torrent-options|statistics|auto-confirm|lock-password|locked>
                          啟動時開啟這個對話框（除錯用；remove 要搭配 --select）
  --settings-page <behavior|downloads|connection|speed|bittorrent|rss|search|advanced>
                          設定對話框開在哪一頁（除錯用，搭配 --dialog settings）
  --screenshot <路徑>     畫面穩定後存成 PNG 再結束（除錯用）
  -h, --help              顯示這段說明";

/// 目前選項裡的引擎設定；還沒有就用平台預設值。
fn engine_config(options: &Options) -> EngineConfig {
    match &options.backend {
        BackendChoice::Librqbit(config) => config.clone(),
        BackendChoice::Mock => EngineConfig::platform_default(),
    }
}

/// 解析啟動參數。錯誤訊息寫成「發生什麼事＋怎麼處理」。
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut options =
        Options { backend: BackendChoice::Librqbit(EngineConfig::platform_default()), tray: true, ..Options::default() };
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        let mut value = || args.next().ok_or_else(|| format!("{flag} 後面少了參數值，請參考 --help"));
        match flag.as_str() {
            "--backend" => {
                options.backend = match value()?.as_str() {
                    "mock" => BackendChoice::Mock,
                    "librqbit" => BackendChoice::Librqbit(engine_config(&options)),
                    other => return Err(format!("不認得後端「{other}」，請改用 librqbit 或 mock")),
                };
            }
            "--download-dir" | "--data-dir" | "--port" => {
                let raw = value()?;
                let mut config = engine_config(&options);
                match flag.as_str() {
                    "--download-dir" => config.download_dir = PathBuf::from(raw),
                    "--data-dir" => config.data_dir = PathBuf::from(raw),
                    _ => {
                        let port: u16 = raw
                            .parse()
                            .ok()
                            .filter(|p| *p >= 1024)
                            .ok_or_else(|| format!("連接埠「{raw}」不對，請輸入 1024 到 65535 之間的數字"))?;
                        config.listen_port = Some(port);
                    }
                }
                options.backend = BackendChoice::Librqbit(config);
            }
            "--no-upnp" | "--no-dht" | "--no-lsd" => {
                let mut config = engine_config(&options);
                match flag.as_str() {
                    "--no-upnp" => config.upnp = false,
                    "--no-dht" => config.dht = false,
                    _ => config.lsd = false,
                }
                options.backend = BackendChoice::Librqbit(config);
            }
            "--mock-count" => {
                options.backend = BackendChoice::Mock;
                options.mock_count =
                    value()?.parse().map_err(|_| "--mock-count 必須是 0 以上的整數，請重新輸入".to_string())?;
            }
            "--seed" => {
                options.backend = BackendChoice::Mock;
                options.seed = value()?.parse().map_err(|_| "--seed 必須是 0 以上的整數，請重新輸入".to_string())?;
            }
            "--theme" => {
                options.theme = Some(match value()?.as_str() {
                    "system" => ThemePref::System,
                    "light" => ThemePref::Light,
                    "dark" => ThemePref::Dark,
                    other => return Err(format!("不認得主題「{other}」，請改用 system、light 或 dark")),
                });
            }
            "--size" => {
                let raw = value()?;
                let parsed = raw
                    .split_once(['x', 'X'])
                    .and_then(|(w, h)| Some((w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?)))
                    .filter(|(w, h)| *w >= 320.0 && *h >= 240.0);
                let (w, h) = parsed.ok_or_else(|| format!("視窗大小「{raw}」格式不對，請寫成「寬x高」，例如 1280x800（最小 320x240）"))?;
                options.window_size = Some(Size::new(w, h));
            }
            "--select" => {
                options.select =
                    Some(value()?.parse().map_err(|_| "--select 必須是 0 以上的整數，請重新輸入".to_string())?);
            }
            "--tab" => {
                options.tab = Some(match value()?.as_str() {
                    "general" => DetailTab::General,
                    "trackers" => DetailTab::Trackers,
                    "peers" => DetailTab::Peers,
                    "http" => DetailTab::HttpSources,
                    "content" => DetailTab::Content,
                    "speed" => DetailTab::Speed,
                    other => {
                        return Err(format!("不認得分頁「{other}」，請改用 general、trackers、peers、content 或 speed"))
                    }
                });
            }
            "--menu" => {
                let raw = value()?;
                options.menu = Some(match raw.as_str() {
                    "file" => MenuId::File,
                    "edit" => MenuId::Edit,
                    "view" => MenuId::View,
                    "tools" => MenuId::Tools,
                    "help" => MenuId::Help,
                    "torrent" => MenuId::Torrent,
                    "rss-feed" => MenuId::RssFeed,
                    "rss-article" => MenuId::RssArticle,
                    "category" => MenuId::Category,
                    "peers" => MenuId::Peers,
                    "trackers" => MenuId::Trackers,
                    other => {
                        return Err(format!("不認得選單「{other}」，請改用 file、edit、view、tools、help、torrent、rss-feed、rss-article、category、peers 或 trackers"))
                    }
                });
            }
            "--page" => {
                options.page = match value()?.as_str() {
                    "transfers" => crate::app::Page::Transfers,
                    "search" => crate::app::Page::Search,
                    "rss" => crate::app::Page::Rss,
                    "log" => crate::app::Page::Log,
                    other => return Err(format!("不認得分頁「{other}」，請改用 transfers、search、rss 或 log")),
                };
            }
            "--dialog" => {
                let raw = value()?;
                options.dialog = Some(match raw.as_str() {
                    "add-link" => StartDialog::AddLink,
                    "remove" => StartDialog::Remove,
                    "settings" => StartDialog::Settings,
                    "about" => StartDialog::About,
                    "rss-downloader" => StartDialog::RssDownloader,
                    "search-plugins" => StartDialog::SearchPlugins,
                    "creator" => StartDialog::Creator,
                    "share-limits" => StartDialog::ShareLimits,
                    "category" => StartDialog::Category,
                    "torrent-options" => StartDialog::TorrentOptions,
                    "statistics" => StartDialog::Statistics,
                    "auto-confirm" => StartDialog::AutoConfirm,
                    "lock-password" => StartDialog::LockPassword,
                    "locked" => StartDialog::Locked,
                    "merge-trackers" => StartDialog::MergeTrackers,
                    "confirm-recheck" => StartDialog::ConfirmRecheck,
                    other => return Err(format!("不認得對話框「{other}」，請改用 add-link、remove、settings、about、rss-downloader、search-plugins、creator、share-limits、category、torrent-options、statistics、auto-confirm、lock-password、locked、merge-trackers 或 confirm-recheck")),
                });
            }
            "--settings-page" => {
                let raw = value()?;
                options.settings_page = crate::app::SettingsPage::ALL
                    .into_iter()
                    .find(|p| format!("{p:?}").to_lowercase() == raw)
                    .ok_or_else(|| format!("不認得設定頁「{raw}」，請改用 behavior、downloads、connection、speed、bittorrent、rss、search 或 advanced"))?;
            }
            "--screenshot" => options.screenshot = Some(PathBuf::from(value()?)),
            "--no-tray" => options.tray = false,
            other if other.starts_with("--") => {
                return Err(format!("不認得選項「{other}」，請用 --help 查看可用的選項"))
            }
            // 不是選項的參數：要加入的 .torrent 檔或磁力連結。
            other => options.add.push(other.to_string()),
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
    // 用 daemon：關掉視窗時程式可以繼續在通知區域執行，之後再開新視窗（Wayland 不能隱藏視窗，
    // 只能關掉再開）。視窗由 `App::boot` 開啟。
    let mut application = iced::daemon(move || App::boot(options.clone()), App::update, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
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
        assert_eq!(options.theme, None, "沒有指定：用上次保存的主題");
        assert!(matches!(options.backend, BackendChoice::Librqbit(_)), "命令列預設用真正的引擎");
        assert!(options.screenshot.is_none());
        assert!(options.tray, "預設在通知區域顯示圖示（同 qBittorrent）");
        assert!(!parse(&["--no-tray"]).unwrap().unwrap().tray);
    }

    #[test]
    fn parses_every_option() {
        let options = parse(&[
            "--mock-count", "5000", "--seed", "7", "--theme", "light", "--size", "1440x900", "--select", "3", "--tab",
            "peers", "--screenshot", "out.png",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.backend, BackendChoice::Mock, "--mock-count 會改用假資料");
        assert_eq!(options.mock_count, 5000);
        assert_eq!(options.seed, 7);
        assert_eq!(options.theme, Some(ThemePref::Light));
        assert_eq!(options.window_size, Some(Size::new(1440.0, 900.0)));
        assert_eq!(options.select, Some(3));
        assert_eq!(options.tab, Some(DetailTab::Peers));
        assert_eq!(options.screenshot, Some(PathBuf::from("out.png")));
    }

    #[test]
    fn positional_arguments_are_torrents_to_add() {
        let options = parse(&["--no-upnp", "a.torrent", "magnet:?xt=urn:btih:abc", "--no-dht", "--no-lsd"]).unwrap().unwrap();
        assert_eq!(options.add, vec!["a.torrent", "magnet:?xt=urn:btih:abc"]);
        let BackendChoice::Librqbit(config) = options.backend else { panic!("要是 librqbit") };
        assert!(!config.upnp && !config.dht && !config.lsd);
    }

    #[test]
    fn engine_options() {
        let options = parse(&["--download-dir", "/tmp/dl", "--data-dir", "/tmp/data", "--port", "51413"]).unwrap().unwrap();
        let BackendChoice::Librqbit(config) = options.backend else { panic!("要是 librqbit") };
        assert_eq!(config.download_dir, PathBuf::from("/tmp/dl"));
        assert_eq!(config.data_dir, PathBuf::from("/tmp/data"));
        assert_eq!(config.listen_port, Some(51413));
        assert_eq!(parse(&["--backend", "mock"]).unwrap().unwrap().backend, BackendChoice::Mock);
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
            &["--backend", "x"],
            &["--port", "80"],
            &["--port", "abc"],
        ] {
            let error = parse(bad).unwrap_err();
            assert!(error.contains('請'), "錯誤訊息要說明怎麼處理：{error}");
        }
    }
}
