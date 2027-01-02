// qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
// SPDX-License-Identifier: GPL-3.0-or-later

// Windows 的發佈版是視窗程式，執行時不會多一個主控台視窗（除錯版保留，看得到訊息）。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// 和網頁共用的資料模型與顯示格式。
use qbt_core::{format, model};

mod a11y;
mod app;
mod autorun;
mod backend;
#[cfg(target_os = "linux")]
mod drop_wayland;
mod file_logger;
mod geoip;
mod install;
mod instance;
mod ip_filter;
mod log;
#[cfg(target_os = "macos")]
mod macos_events;
mod mail;
mod net;
mod password;
mod platform;
mod power;
mod rss;
mod search;
mod theme;
mod tray;
mod ui;
mod ui_state;
mod watch;
mod web;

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
  --webui <連接埠>        這次執行在 127.0.0.1 開啟網頁介面，密碼是臨時的，寫在 stderr
                          （平常在「設定 → 網頁介面」開啟）
  --no-tray               不在通知區域（系統匣）顯示圖示；關閉視窗就結束程式
  --mock-count <數量>     假資料的 torrent 數量（會改用 mock）
  --seed <數字>           假資料的亂數種子（會改用 mock）
  --theme <system|light|dark>
                          主題（預設用上次的設定，第一次是跟隨系統）
  --size <寬x高>          視窗大小，例如 1280x800（預設用上次的大小）
  --select <列>           啟動時選取第幾列（從 0 起算）
  --tab <general|trackers|peers|http|content|speed>
                          詳細面板一開始顯示的分頁（預設用上次的分頁）
  --menu <file|edit|view|tools|help|torrent|rss-feed|rss-article|category|tag|peers|trackers>
                          啟動時開啟這個選單（除錯用）
  --page <transfers|search|rss|log>
                          啟動時顯示的分頁（除錯用；要先開啟搜尋引擎或 RSS 閱讀器）
  --dialog <add-link|add-file|remove|settings|about|rss-downloader|search-sources|creator|share-limits|category|torrent-options|statistics|auto-confirm|lock-password|locked>
                          啟動時開啟這個對話框（除錯用；remove 要搭配 --select）
  --settings-page <behavior|downloads|connection|speed|bittorrent|rss|search|web|advanced>
                          設定對話框開在哪一頁（除錯用，搭配 --dialog settings）
  --screenshot <路徑>     畫面穩定後存成 PNG 再結束（除錯用）
  --export-icons <資料夾> 把應用程式圖示寫成 PNG（<資料夾>/<n>x<n>/apps/qbt-rs.png）後結束
  --export-app <資料夾>   （macOS）在資料夾裡產生 qbt-rs.app 後結束
  --install [--no-default]
                          把這個執行檔裝到使用者自己的資料夾（不需要系統管理員權限），加上選單項目與圖示，
                          並設成 .torrent 檔與磁力連結的預設程式（--no-default 不改預設程式）
                          位置：Linux ~/.local、Windows %LOCALAPPDATA%\\Programs\\qbt-rs、macOS ~/Applications
  --uninstall             移除安裝的檔案（下載的檔案與 qbt-rs 的資料都保留）
  --skip-dialog           直接加入命令列上的 torrent，不顯示新增對話框（同 qBittorrent）
  --add-stopped           命令列上的 torrent 加入後不要開始（同 qBittorrent）
  --                      後面的都是要加入的 torrent，不是選項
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
    let mut options = Options {
        backend: BackendChoice::Librqbit(EngineConfig::platform_default()),
        tray: true,
        ..Options::default()
    };
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "-h" || flag == "--help" {
            return Ok(None);
        }
        if flag == "--" {
            options.add.extend(args.by_ref().map(|a| local_source(&a)));
            break;
        }
        // 不能默默換回真的引擎：它會連上網路，也會請路由器開連接埠。
        let engine_only = ["--download-dir", "--data-dir", "--port", "--no-upnp", "--no-dht", "--no-lsd"];
        if options.backend == BackendChoice::Mock && engine_only.contains(&flag.as_str()) {
            return Err(format!("假資料（--seed、--mock-count、--backend mock）用不到 {flag}，請拿掉其中一個"));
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
            "--webui" => {
                let raw = value()?;
                let port = raw.parse().map_err(|_| format!("「{raw}」不是正確的連接埠，請用 1 到 65535 的數字"))?;
                options.webui = Some(port);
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
                let (w, h) = parsed.ok_or_else(|| {
                    format!("視窗大小「{raw}」格式不對，請寫成「寬x高」，例如 1280x800（最小 320x240）")
                })?;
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
                    "tag" => MenuId::Tag,
                    "peers" => MenuId::Peers,
                    "trackers" => MenuId::Trackers,
                    "columns" => MenuId::Columns,
                    other => {
                        return Err(format!("不認得選單「{other}」，請改用 file、edit、view、tools、help、torrent、rss-feed、rss-article、category、tag、peers 或 trackers"))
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
                    "add-file" => StartDialog::AddFile,
                    "remove" => StartDialog::Remove,
                    "settings" => StartDialog::Settings,
                    "about" => StartDialog::About,
                    "rss-downloader" => StartDialog::RssDownloader,
                    "search-sources" => StartDialog::SearchSources,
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
                    "add-trackers" => StartDialog::AddTrackers,
                    other => return Err(format!("不認得對話框「{other}」，請改用 add-link、add-file、remove、settings、about、rss-downloader、search-sources、creator、share-limits、category、torrent-options、statistics、auto-confirm、lock-password、locked、merge-trackers、confirm-recheck 或 add-trackers")),
                });
            }
            "--settings-page" => {
                let raw = value()?;
                options.settings_page = crate::app::SettingsPage::ALL
                    .into_iter()
                    .find(|p| format!("{p:?}").to_lowercase() == raw)
                    .ok_or_else(|| format!("不認得設定頁「{raw}」，請改用 behavior、downloads、connection、speed、bittorrent、rss、search、web 或 advanced"))?;
            }
            "--screenshot" => options.screenshot = Some(PathBuf::from(value()?)),
            "--no-tray" => options.tray = false,
            // 排在 torrent 前面，才會套用到它們；在另一份正在執行時也會跟著交過去。
            "--skip-dialog" => options.add.insert(0, app::SKIP_DIALOG.to_string()),
            "--add-stopped" => options.add.insert(0, app::ADD_STOPPED.to_string()),
            other if other.starts_with("--") => {
                return Err(format!("不認得選項「{other}」，請用 --help 查看可用的選項"))
            }
            // 不是選項的參數：要加入的 .torrent 檔或磁力連結。
            other => options.add.push(local_source(other)),
        }
    }
    Ok(Some(options))
}

/// 命令列上的 `file://` 網址轉成本機路徑（.desktop 檔的 `%U` 可能給網址；同 qBittorrent
/// `GUIAddTorrentManager::addTorrent` 的 `QUrl::toLocalFile`），其他照原樣。
pub fn local_source(arg: &str) -> String {
    let Some(rest) = arg.get(..7).filter(|p| p.eq_ignore_ascii_case("file://")).map(|_| &arg[7..]) else {
        return arg.to_string();
    };
    // file://主機/路徑：只接受本機（空的或 localhost）。
    let path = match rest.find('/') {
        Some(0) => rest,
        Some(i) if rest[..i].eq_ignore_ascii_case("localhost") => &rest[i..],
        _ => return arg.to_string(),
    };
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1).and_then(|&b| hex(b)), bytes.get(i + 2).and_then(|&b| hex(b))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    let path = String::from_utf8_lossy(&out).into_owned();
    // file:///C:/資料夾/a.torrent：Windows 的路徑前面沒有斜線。
    match path.strip_prefix('/') {
        Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => path,
    }
}

/// `--export-icons <資料夾>`：寫出圖示就結束（不開視窗、不啟動引擎）。
fn export_icons_request(args: &[String]) -> Option<Result<std::path::PathBuf, String>> {
    let i = args.iter().position(|a| a == "--export-icons")?;
    Some(
        args.get(i + 1)
            .map(std::path::PathBuf::from)
            .ok_or_else(|| "--export-icons 後面少了資料夾，請參考 --help".to_string()),
    )
}

/// `--install`／`--uninstall`：安裝或移除就結束（不開視窗、不啟動引擎）。
fn run_install(request: Result<install::Action, String>) -> Result<Vec<String>, String> {
    install::run(request?, &current_exe()?)
}

fn current_exe() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|e| format!("找不到正在執行的 qbt-rs 在哪裡（{e}），請用完整路徑執行 qbt-rs"))
}

/// `--export-app <資料夾>`：產生 qbt-rs.app 就結束（發佈時打包用）。
#[cfg(target_os = "macos")]
fn export_app_request(args: &[String]) -> Option<Result<PathBuf, String>> {
    let i = args.iter().position(|a| a == "--export-app")?;
    let dir = args.get(i + 1).ok_or_else(|| "--export-app 後面少了資料夾，請參考 --help".to_string());
    Some(dir.and_then(|dir| install::export_app(std::path::Path::new(dir), &current_exe()?)))
}

/// 開視窗之前就結束：顯示結果，失敗時結束碼不是 0。
fn finish(result: Result<String, String>, failure_code: i32) -> iced::Result {
    match result {
        Ok(text) => platform::show_message(&text, false),
        Err(text) => {
            platform::show_message(&text, true);
            std::process::exit(failure_code);
        }
    }
    Ok(())
}

fn main() -> iced::Result {
    platform::attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(request) = install::request(&args) {
        return finish(run_install(request).map(|lines| lines.join("\n")).map_err(|e| format!("qbt-rs 安裝：{e}")), 1);
    }
    #[cfg(target_os = "macos")]
    if let Some(result) = export_app_request(&args) {
        return finish(result.map(|app| app.display().to_string()), 1);
    }
    if let Some(request) = export_icons_request(&args) {
        let result = request.and_then(|dir| {
            tray::export_icons(&dir)
                .map_err(|e| format!("無法寫入圖示到「{}」（{e}），請確認資料夾有寫入權限", dir.display()))
        });
        let list = |files: Vec<PathBuf>| files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n");
        return finish(result.map(list), 2);
    }
    let options = match parse_args(args) {
        Ok(Some(options)) => options,
        Ok(None) => {
            return finish(Ok(format!("qbt-rs {}\n\n{USAGE}", env!("CARGO_PKG_VERSION"))), 0);
        }
        Err(message) => return finish(Err(message), 2),
    };
    // 只執行一份（同 qBittorrent）：同一個資料資料夾已經有一份在執行時，把要加入的 torrent
    // 交給它就結束，不然兩份會同時寫同一個資料庫與續傳狀態。假資料不碰資料資料夾，不檢查。
    if let BackendChoice::Librqbit(config) = &options.backend {
        match instance::acquire(&config.data_dir, &instance::absolute_sources(&options.add)) {
            Ok(instance::Instance::First(guard)) => {
                if let Some(warning) = &guard.warning {
                    log::log_msg(warning.clone(), log::MsgType::Warning);
                }
                instance::install(guard);
            }
            Ok(instance::Instance::Forwarded) => {
                println!("qbt-rs 已經在執行，已經把要加入的 torrent 交給它（沒有的話就是把視窗叫出來）");
                return Ok(());
            }
            Err(message) => return finish(Err(message), 1),
        }
    }
    limit_malloc_arenas();
    // iced 固定要「高效能」的顯示卡，有兩張顯示卡的筆電會因此叫醒獨立顯示卡；清單用省電的那張就夠了。
    // Linux 上用 CPU 畫圖：載入顯示卡驅動程式要多用 60 MiB 以上、啟動多 0.1 秒，而這個介面用 CPU 畫（只畫有變的
    // 部分，見 vendor/iced_tiny_skia）連 4K 都比 qBittorrent 快。Windows 與 macOS 沒有實測過，照 iced 的預設
    // （macOS 每次都要送整張畫面）。使用者自己設了就照他的，例如 ICED_BACKEND=wgpu。
    if cfg!(target_os = "linux") && std::env::var_os("ICED_BACKEND").is_none() {
        std::env::set_var("ICED_BACKEND", "tiny-skia");
    }
    // 使用者自己設了 WGPU_POWER_PREF 就照他的。
    if std::env::var_os("WGPU_POWER_PREF").is_none() {
        std::env::set_var("WGPU_POWER_PREF", "low");
    }
    // 用 daemon：關掉視窗時程式可以繼續在通知區域執行，之後再開新視窗（Wayland 不能隱藏視窗，
    // 只能關掉再開）。視窗由 `App::boot` 開啟。
    load_fonts();
    #[cfg(target_os = "macos")]
    macos_events::install();
    iced::daemon(move || App::boot(options.clone()), App::on_message, App::view)
        .title(App::title)
        .theme(App::theme)
        .subscription(App::subscription)
        .antialiasing(true)
        .default_font(theme::FONT_UI)
        .run()
}

/// 載入內嵌的字型。不用 iced 的 `font()`：它會把 11 MiB 的字型再複製一份到記憶體，這裡直接用執行檔裡的
/// （沒用到的部分作業系統可以隨時收回）。
fn load_fonts() {
    use iced::advanced::graphics::text::{cosmic_text::fontdb::Source, font_system};
    let mut fonts = font_system().write().unwrap_or_else(std::sync::PoisonError::into_inner);
    for font in theme::FONT_BYTES {
        fonts.raw().db_mut().load_font_source(Source::Binary(std::sync::Arc::new(font)));
    }
}

/// glibc 預設最多替每個 CPU 執行緒開 8 塊記憶體區，用過的留在各區裡不容易還給系統。這裡的執行緒多半
/// 閒著，少開幾塊省下十幾 MiB，速度量不出差別。
fn limit_malloc_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: 只設定配置器的參數；在建立其他執行緒之前呼叫。
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Options>, String> {
        parse_args(args.iter().map(std::string::ToString::to_string))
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
            "--mock-count",
            "5000",
            "--seed",
            "7",
            "--theme",
            "light",
            "--size",
            "1440x900",
            "--select",
            "3",
            "--tab",
            "peers",
            "--screenshot",
            "out.png",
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
    fn file_urls_become_paths() {
        assert_eq!(local_source("file:///home/a%20b/%E4%B8%AD%E6%96%87.torrent"), "/home/a b/中文.torrent");
        assert_eq!(local_source("FILE://localhost/x.torrent"), "/x.torrent");
        assert_eq!(local_source("file:///100%.torrent"), "/100%.torrent", "不完整的 % 照原樣");
        assert_eq!(local_source("file://別台/x.torrent"), "file://別台/x.torrent", "別台主機的不轉");
        assert_eq!(local_source("magnet:?xt=urn:btih:abc"), "magnet:?xt=urn:btih:abc");
        assert_eq!(local_source("相對/路徑.torrent"), "相對/路徑.torrent");
        assert_eq!(parse(&["file:///tmp/a.torrent"]).unwrap().unwrap().add, vec!["/tmp/a.torrent"]);
    }

    #[test]
    fn options_for_the_torrents_on_the_command_line() {
        let options = parse(&["a.torrent", "--skip-dialog", "--add-stopped"]).unwrap().unwrap();
        assert_eq!(options.add, vec![app::ADD_STOPPED, app::SKIP_DIALOG, "a.torrent"], "選項排在 torrent 前面");
        assert_eq!(instance::absolute_sources(&options.add)[..2], options.add[..2], "交給另一份時照原樣");
    }

    #[test]
    fn nothing_after_two_dashes_is_an_option() {
        let options = parse(&["--no-tray", "--", "magnet:?xt=urn:btih:abc", "--data-dir", "x"]).unwrap().unwrap();
        assert_eq!(options.add, vec!["magnet:?xt=urn:btih:abc", "--data-dir", "x"]);
        assert!(!options.tray);
    }

    #[test]
    fn export_icons_option() {
        let args = |a: &[&str]| a.iter().map(std::string::ToString::to_string).collect::<Vec<_>>();
        assert!(export_icons_request(&args(&["a.torrent"])).is_none());
        assert!(export_icons_request(&args(&["--export-icons"])).unwrap().is_err());
        let dir = std::env::temp_dir().join(format!("qbt-icons-{}", std::process::id()));
        let got = export_icons_request(&args(&["--export-icons", dir.to_str().unwrap()])).unwrap().unwrap();
        let files = tray::export_icons(&got).unwrap();
        assert_eq!(files.len(), theme::INSTALL_ICON_SIZES.len());
        for size in theme::INSTALL_ICON_SIZES {
            let path = dir.join(format!("{size}x{size}/apps/qbt-rs.png"));
            let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
            let info = decoder.read_info().unwrap().info().clone();
            assert_eq!((info.width, info.height), (size, size), "{}", path.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn positional_arguments_are_torrents_to_add() {
        let options =
            parse(&["--no-upnp", "a.torrent", "magnet:?xt=urn:btih:abc", "--no-dht", "--no-lsd"]).unwrap().unwrap();
        assert_eq!(options.add, vec!["a.torrent", "magnet:?xt=urn:btih:abc"]);
        let BackendChoice::Librqbit(config) = options.backend else { panic!("要是 librqbit") };
        assert!(!config.upnp && !config.dht && !config.lsd);
    }

    #[test]
    fn engine_options() {
        let options =
            parse(&["--download-dir", "/tmp/dl", "--data-dir", "/tmp/data", "--port", "51413"]).unwrap().unwrap();
        let BackendChoice::Librqbit(config) = options.backend else { panic!("要是 librqbit") };
        assert_eq!(config.download_dir, PathBuf::from("/tmp/dl"));
        assert_eq!(config.data_dir, PathBuf::from("/tmp/data"));
        assert_eq!(config.listen_port, Some(51413));
        assert_eq!(parse(&["--backend", "mock"]).unwrap().unwrap().backend, BackendChoice::Mock);
        for engine_only in [&["--seed", "7", "--data-dir", "x"][..], &["--backend", "mock", "--no-dht"]] {
            assert!(parse(engine_only).unwrap_err().contains("假資料"), "不能默默換成真的引擎");
        }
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
