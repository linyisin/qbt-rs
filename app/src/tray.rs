// qbt-rs — 通知區域（系統匣）圖示
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent（ref/qBittorrent，commit d9aae7f）：
//   - src/gui/mainwindow.cpp `populateDesktopIntegrationMenu`：選單依序是
//     顯示／隱藏、（分隔）、新增 torrent 檔案、新增 torrent 連結、（分隔）、
//     替代速率限制（勾選）、全域速率限制、（分隔）、繼續／暫停工作階段、（分隔）、結束。
//   - 同檔 tooltip：「DL speed: …」「UP speed: …」兩行。
//   - src/base/preferences.cpp：`SystrayEnabled` 預設開、`CloseToTray`（關閉視窗時縮到通知區域）預設開。
//
// 和 qBittorrent 不同的地方：
//   - 引擎沒有「暫停整個工作階段」，所以「繼續／暫停工作階段」改成「全部開始／全部停止」
//     （對全部 torrent 執行開始或停止）。
//   - 全域速率限制拆成下載、上傳兩項，沿用工具選單現有的兩個對話框。
//
// Linux 用 StatusNotifierItem（D-Bus，ksni）：KDE、COSMIC、GNOME（裝 AppIndicator 擴充）都支援。
// Windows 用 Shell_NotifyIconW（tray_windows.rs）。macOS 同 qBittorrent 不建立通知區域圖示，改成 Dock 選單、
// 選單列的速度圖示與 Dock 徽章（tray_macos.rs）。其他平台 `subscription` 會直接回報「無法使用」，
// App 就照沒有通知區域的方式運作（關閉視窗＝結束）。

use iced::Subscription;

use crate::theme;

/// 使用者在通知區域圖示上做的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    /// 左鍵點圖示或選單的「顯示／隱藏」。
    ToggleWindow,
    /// 顯示主視窗（macOS 點 Dock 圖示；已經顯示時只是帶到前面）。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ShowWindow,
    AddFile,
    AddLink,
    ToggleAltSpeed,
    GlobalDownloadLimit,
    GlobalUploadLimit,
    StartAll,
    StopAll,
    Exit,
}

/// 圖示要顯示的狀態（App 每秒算一次，有變才送過去）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayState {
    pub window_visible: bool,
    /// 替代速率是否開啟；後端不支援時是 `None`（選單項目停用）。
    pub alt_speed: Option<bool>,
    /// 已經格式化好的速率文字。
    pub download: String,
    pub upload: String,
    /// 速率大於 0（macOS 的 Dock 徽章只顯示有速度的那一個）。
    pub downloading: bool,
    pub uploading: bool,
    /// 介面鎖住了：選單只剩「顯示」能用（qBittorrent 鎖住時整個選單停用，點圖示要先輸入密碼）。
    pub locked: bool,
}

impl TrayState {
    /// tooltip 的內文（同 qBittorrent：下載、上傳各一行）。
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn tooltip(&self) -> String {
        format!("下載速度：{}\n上傳速度：{}", self.download, self.upload)
    }
}

/// 一個選單項目（和平台無關的描述，方便測試）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    Item { label: &'static str, enabled: bool, event: TrayEvent },
    Check { label: &'static str, checked: bool, enabled: bool, event: TrayEvent },
    Separator,
}

/// 通知區域選單的內容。
pub fn menu_entries(state: &TrayState) -> Vec<MenuEntry> {
    use MenuEntry::*;
    use TrayEvent::*;
    let unlocked = !state.locked;
    let item = |label, event| Item { label, enabled: unlocked, event };
    vec![
        Item {
            label: if state.window_visible { "隱藏 qbt-rs" } else { "顯示 qbt-rs" },
            enabled: true,
            event: ToggleWindow,
        },
        Separator,
        item("新增 torrent 檔案…", AddFile),
        item("新增 torrent 連結…", AddLink),
        Separator,
        Check {
            label: "替代速率限制",
            checked: state.alt_speed.unwrap_or(false),
            enabled: unlocked && state.alt_speed.is_some(),
            event: ToggleAltSpeed,
        },
        item("全域下載速率限制…", GlobalDownloadLimit),
        item("全域上傳速率限制…", GlobalUploadLimit),
        Separator,
        item("全部開始", StartAll),
        item("全部停止", StopAll),
        Separator,
        item("結束", Exit),
    ]
}

/// 從通知區域送到 App 的訊息。
#[derive(Clone, Debug)]
pub enum TrayMessage {
    /// 圖示已經出現在通知區域。
    Ready(TrayHandle),
    /// 沒有通知區域可用（桌面不支援、沒有 D-Bus、或平台還沒做）；附上原因（給記錄用）。
    Unavailable(String),
    Event(TrayEvent),
}

/// 啟動通知區域圖示，並把使用者的操作送回來。
pub fn subscription() -> Subscription<TrayMessage> {
    Subscription::run(platform::run)
}

// ───────────────────────────── 圖示 ─────────────────────────────

/// 畫應用程式圖示：藍底圓角方塊＋「下載到底線」的箭頭（同 Lucide `arrow-down-to-line` 的構圖）。
/// 回傳 RGBA（每像素 4 bytes，未預乘 alpha）。
/// 圖示裡箭頭的線段（以邊長 1 的座標描述）。
const ARROW_SEGMENTS: [((f32, f32), (f32, f32)); 5] = [
    ((0.5, 0.22), (0.5, 0.60)),   // 箭桿
    ((0.31, 0.43), (0.5, 0.62)),  // 箭頭左
    ((0.69, 0.43), (0.5, 0.62)),  // 箭頭右
    ((0.29, 0.77), (0.71, 0.77)), // 底線
    ((0.5, 0.60), (0.5, 0.62)),   // 箭頭尖端補圓
];
/// 箭頭的線寬。
const ARROW_STROKE: f32 = 0.095;

fn arrow_distance(p: (f32, f32)) -> f32 {
    ARROW_SEGMENTS.iter().map(|&(a, b)| segment_distance(p, a, b)).fold(f32::MAX, f32::min)
}

/// 單色的箭頭（黑色，透明度是形狀）：macOS 選單列的 template 圖，系統依選單列深淺自動上色。
#[cfg(any(test, target_os = "macos"))]
pub fn template_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    // 選單列的圖示沒有底色，箭頭放大一點、線條粗一點才看得清楚。
    let scale = 1.25;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            let p = (0.5 + (p.0 - 0.5) / scale, 0.5 + (p.1 - 0.5) / scale - 0.03);
            let alpha = coverage((arrow_distance(p) - ARROW_STROKE * 0.6) * scale, s);
            out.extend_from_slice(&[0, 0, 0, (alpha * 255.0).round() as u8]);
        }
    }
    out
}

pub fn icon_rgba(size: u32) -> Vec<u8> {
    let (back, fore) = theme::app_icon_colors();
    let s = size as f32;
    // 以邊長 1 的座標描述形狀。
    let inset = 1.0 / 16.0;
    let radius = 0.22;
    let stroke = ARROW_STROKE;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let p = ((x as f32 + 0.5) / s, (y as f32 + 0.5) / s);
            // 圓角方塊的有號距離（內部為負）。
            let half = 0.5 - inset - radius;
            let q = ((p.0 - 0.5).abs() - half, (p.1 - 0.5).abs() - half);
            let outside = (q.0.max(0.0).hypot(q.1.max(0.0))) + q.0.max(q.1).min(0.0);
            let back_alpha = coverage(outside - radius, s);
            let line = arrow_distance(p);
            let fore_alpha = coverage(line - stroke / 2.0, s) * back_alpha;
            let mix = |b: f32, f: f32| b * (1.0 - fore_alpha) + f * fore_alpha;
            let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            out.extend_from_slice(&[
                channel(mix(back.r, fore.r)),
                channel(mix(back.g, fore.g)),
                channel(mix(back.b, fore.b)),
                channel(back_alpha),
            ]);
        }
    }
    out
}

/// 有號距離 → 覆蓋率（以一個像素寬做反鋸齒）。
fn coverage(distance: f32, size: f32) -> f32 {
    (0.5 - distance * size).clamp(0.0, 1.0)
}

fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (ab, ap) = ((b.0 - a.0, b.1 - a.1), (p.0 - a.0, p.1 - a.1));
    let len2 = ab.0 * ab.0 + ab.1 * ab.1;
    let t = if len2 == 0.0 { 0.0 } else { ((ap.0 * ab.0 + ap.1 * ab.1) / len2).clamp(0.0, 1.0) };
    (ap.0 - ab.0 * t).hypot(ap.1 - ab.1 * t)
}

/// 應用程式圖示的 PNG。
pub fn icon_png(size: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, size, size);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&icon_rgba(size)).ok()?;
    writer.finish().ok()?;
    Some(out)
}

/// Windows 的 .ico：檔頭、每個大小 16 bytes 的目錄，後面是 PNG（Vista 以後支援）。
/// packaging/windows/qbt-rs.ico 就是這個內容，編譯時放進執行檔（build.rs）。
#[cfg(test)]
pub fn ico() -> Option<Vec<u8>> {
    const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];
    let images: Vec<(u32, Vec<u8>)> = SIZES.iter().map(|&s| Some((s, icon_png(s)?))).collect::<Option<_>>()?;
    let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut offset = 6 + 16 * images.len();
    for (size, png) in &images {
        // 256 寫成 0；1 個平面、每像素 32 位元。
        let size = *size as u8;
        out.extend_from_slice(&[size, size, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += png.len();
    }
    images.iter().for_each(|(_, png)| out.extend_from_slice(png));
    Some(out)
}

/// macOS 的 .icns：檔頭，後面每個大小一段（4 個字元的類型、長度、PNG）。
#[cfg(any(test, target_os = "macos"))]
pub fn icns() -> Option<Vec<u8>> {
    const SIZES: [(&[u8; 4], u32); 6] =
        [(b"icp4", 16), (b"icp5", 32), (b"ic07", 128), (b"ic08", 256), (b"ic09", 512), (b"ic10", 1024)];
    let mut body = Vec::new();
    for (kind, size) in SIZES {
        let png = icon_png(size)?;
        body.extend_from_slice(kind);
        body.extend_from_slice(&(png.len() as u32 + 8).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut out = b"icns".to_vec();
    out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(&body);
    Some(out)
}

/// 把應用程式圖示寫成 hicolor 圖示主題的結構：`dir/<n>x<n>/apps/qbt-rs.png`（安裝腳本用，
/// 和視窗、通知區域的圖示是同一份程式畫的）。回傳寫出的檔案。
pub fn export_icons(dir: &std::path::Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut written = Vec::new();
    for size in theme::INSTALL_ICON_SIZES {
        let folder = dir.join(format!("{size}x{size}")).join("apps");
        std::fs::create_dir_all(&folder)?;
        let path = folder.join(format!("{}.png", crate::app::APP_ID));
        let png = icon_png(size).ok_or_else(|| std::io::Error::other("PNG 編碼失敗"))?;
        std::fs::write(&path, png)?;
        written.push(path);
    }
    Ok(written)
}

/// 視窗圖示（X11、Windows 會用；Wayland 由 .desktop 檔決定，這裡設了也不影響）。
pub fn window_icon() -> Option<iced::window::Icon> {
    let size = 64;
    iced::window::icon::from_rgba(icon_rgba(size), size, size).ok()
}

// ───────────────────────────── 平台實作 ─────────────────────────────

pub use platform::TrayHandle;
#[cfg(target_os = "macos")]
pub use platform::{replace_method, type_encoding};

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use iced::futures::{SinkExt, Stream};
    use ksni::menu::{CheckmarkItem, StandardItem};
    use ksni::TrayMethods;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

    /// 更新圖示用的把手。
    #[derive(Clone)]
    pub struct TrayHandle(ksni::Handle<SniTray>);

    impl std::fmt::Debug for TrayHandle {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("TrayHandle")
        }
    }

    impl TrayHandle {
        /// 換成新的狀態（選單文字、勾選、tooltip 會跟著更新）。
        pub async fn set_state(self, state: TrayState) {
            self.0.update(move |tray| tray.state = state).await;
        }
    }

    pub struct SniTray {
        pub(super) state: TrayState,
        events: UnboundedSender<TrayEvent>,
        icons: Vec<ksni::Icon>,
    }

    impl SniTray {
        pub(super) fn new(events: UnboundedSender<TrayEvent>) -> Self {
            let icons = theme::APP_ICON_SIZES
                .iter()
                .map(|&size| ksni::Icon { width: size as i32, height: size as i32, data: argb(&icon_rgba(size)) })
                .collect();
            SniTray { state: TrayState { window_visible: true, ..TrayState::default() }, events, icons }
        }

        fn send(&self, event: TrayEvent) {
            // App 已經結束時送不出去，沒關係。
            let _ = self.events.send(event);
        }
    }

    /// RGBA → StatusNotifierItem 要的 ARGB32（網路位元組順序）。
    fn argb(rgba: &[u8]) -> Vec<u8> {
        rgba.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [a, r, g, b]).collect()
    }

    impl ksni::Tray for SniTray {
        fn id(&self) -> String {
            crate::app::APP_ID.into()
        }

        fn title(&self) -> String {
            "qbt-rs".into()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            self.icons.clone()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "qbt-rs".into(), description: self.state.tooltip(), ..Default::default() }
        }

        fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
            self.send(TrayEvent::ToggleWindow);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            menu_entries(&self.state)
                .into_iter()
                .map(|entry| match entry {
                    MenuEntry::Separator => ksni::MenuItem::Separator,
                    MenuEntry::Item { label, enabled, event } => StandardItem {
                        label: label.into(),
                        enabled,
                        activate: Box::new(move |tray: &mut Self, _xdg_token| tray.send(event)),
                        ..Default::default()
                    }
                    .into(),
                    MenuEntry::Check { label, checked, enabled, event } => CheckmarkItem {
                        label: label.into(),
                        checked,
                        enabled,
                        activate: Box::new(move |tray: &mut Self, _xdg_token| tray.send(event)),
                        ..Default::default()
                    }
                    .into(),
                })
                .collect()
        }
    }

    pub(super) fn run() -> impl Stream<Item = TrayMessage> {
        iced::stream::channel(16, async |mut output| {
            let (sender, mut events) = unbounded_channel();
            match SniTray::new(sender).spawn().await {
                Ok(handle) => {
                    let _ = output.send(TrayMessage::Ready(TrayHandle(handle))).await;
                    while let Some(event) = events.recv().await {
                        if output.send(TrayMessage::Event(event)).await.is_err() {
                            break;
                        }
                    }
                }
                Err(error) => {
                    let _ = output.send(TrayMessage::Unavailable(error.to_string())).await;
                }
            }
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use ksni::Tray;

        #[test]
        fn argb_is_network_order() {
            assert_eq!(argb(&[1, 2, 3, 4, 5, 6, 7, 8]), vec![4, 1, 2, 3, 8, 5, 6, 7]);
        }

        #[test]
        fn menu_items_send_their_events() {
            let (sender, mut events) = unbounded_channel();
            let mut tray = SniTray::new(sender);
            tray.state.alt_speed = Some(true);
            let menu = tray.menu();
            assert_eq!(menu.len(), menu_entries(&tray.state).len());
            let mut sent = Vec::new();
            for item in menu {
                match item {
                    ksni::MenuItem::Standard(item) => (item.activate)(&mut tray, None),
                    ksni::MenuItem::Checkmark(item) => {
                        assert!(item.checked);
                        (item.activate)(&mut tray, None)
                    }
                    _ => continue,
                }
                sent.push(events.try_recv().expect("每個項目都要送出事件"));
            }
            use TrayEvent::*;
            assert_eq!(
                sent,
                vec![
                    ToggleWindow,
                    AddFile,
                    AddLink,
                    ToggleAltSpeed,
                    GlobalDownloadLimit,
                    GlobalUploadLimit,
                    StartAll,
                    StopAll,
                    Exit
                ]
            );
            tray.activate(0, 0, None);
            assert_eq!(events.try_recv().unwrap(), ToggleWindow);
        }

        #[test]
        fn icons_cover_all_sizes() {
            let (sender, _events) = unbounded_channel();
            let tray = SniTray::new(sender);
            let icons = tray.icon_pixmap();
            assert_eq!(icons.len(), theme::APP_ICON_SIZES.len());
            for icon in icons {
                assert_eq!(icon.data.len(), (icon.width * icon.height * 4) as usize);
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
use iced::futures;

#[cfg(target_os = "macos")]
#[path = "tray_macos.rs"]
mod platform;

#[cfg(windows)]
#[path = "tray_windows.rs"]
mod platform;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod platform {
    use super::*;
    use iced::futures::Stream;

    /// 這個平台還沒有通知區域圖示。
    #[derive(Clone, Debug)]
    pub struct TrayHandle;

    impl TrayHandle {
        pub async fn set_state(self, _state: TrayState) {}
    }

    pub(super) fn run() -> impl Stream<Item = TrayMessage> {
        iced::futures::stream::once(async {
            TrayMessage::Unavailable("這個平台還不支援通知區域圖示".to_string())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// packaging/windows/qbt-rs.ico 是不是現在的圖示。改了圖示之後，用 `QBT_RS_WRITE_ICO=1` 重新產生。
    #[test]
    fn windows_icon_file_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../packaging/windows/qbt-rs.ico");
        if std::env::var_os("QBT_RS_WRITE_ICO").is_some() {
            std::fs::write(&path, ico().unwrap()).unwrap();
        }
        let file = std::fs::read(&path).unwrap();
        let count = usize::from(file[4]);
        assert_eq!(count, 6);
        for entry in file[6..6 + 16 * count].as_chunks::<16>().0 {
            let number = |i: usize| u32::from_le_bytes([entry[i], entry[i + 1], entry[i + 2], entry[i + 3]]) as usize;
            let png = &file[number(12)..number(12) + number(8)];
            let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            let size = reader.next_frame(&mut pixels).unwrap().width;
            // 比畫素不比壓縮後的內容；浮點數在不同平台可能差 1。
            let same = pixels.iter().zip(icon_rgba(size)).all(|(a, b)| a.abs_diff(b) <= 1);
            assert!(same, "{size}px 的圖示和 icon_rgba 不同");
        }
    }

    #[test]
    fn icns_segments_fill_the_file() {
        let file = icns().unwrap();
        let length = |at: usize| u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((&file[..4], length(4)), (&b"icns"[..], file.len()));
        let mut at = 8;
        while at < file.len() {
            assert_eq!(&file[at + 9..at + 12], b"PNG");
            at += length(at + 4);
        }
        assert_eq!(at, file.len());
    }

    #[test]
    fn template_icon_is_a_black_arrow() {
        let size = 36;
        let icon = template_icon_rgba(size);
        assert_eq!(icon.len(), (size * size * 4) as usize);
        assert!(icon.chunks(4).all(|p| p[..3] == [0, 0, 0]), "template 圖只能用黑色");
        let alpha = |x: u32, y: u32| icon[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0, "角落透明（沒有底色）");
        assert!(alpha(size / 2, size / 3) > 200, "箭桿是實心的");
        let covered = icon.chunks(4).filter(|p| p[3] > 128).count();
        assert!(covered > 60 && covered < (size * size / 2) as usize, "{covered}");
    }

    #[test]
    fn menu_follows_qbittorrent_order() {
        let state = TrayState { window_visible: true, alt_speed: None, ..TrayState::default() };
        let entries = menu_entries(&state);
        let labels: Vec<&str> = entries
            .iter()
            .map(|e| match e {
                MenuEntry::Item { label, .. } | MenuEntry::Check { label, .. } => *label,
                MenuEntry::Separator => "—",
            })
            .collect();
        assert_eq!(
            labels,
            vec![
                "隱藏 qbt-rs",
                "—",
                "新增 torrent 檔案…",
                "新增 torrent 連結…",
                "—",
                "替代速率限制",
                "全域下載速率限制…",
                "全域上傳速率限制…",
                "—",
                "全部開始",
                "全部停止",
                "—",
                "結束"
            ]
        );
        // 後端沒有替代速率：項目停用、不打勾。
        assert!(entries.contains(&MenuEntry::Check {
            label: "替代速率限制",
            checked: false,
            enabled: false,
            event: TrayEvent::ToggleAltSpeed
        }));
    }

    #[test]
    fn locked_menu_only_shows_the_window() {
        let state = TrayState { window_visible: false, alt_speed: Some(true), locked: true, ..TrayState::default() };
        for entry in menu_entries(&state) {
            match entry {
                MenuEntry::Item { label, enabled, event } => {
                    assert_eq!(enabled, event == TrayEvent::ToggleWindow, "{label}")
                }
                MenuEntry::Check { enabled, .. } => assert!(!enabled),
                MenuEntry::Separator => {}
            }
        }
    }

    #[test]
    fn hidden_window_offers_show() {
        let state = TrayState { window_visible: false, ..TrayState::default() };
        assert_eq!(
            menu_entries(&state)[0],
            MenuEntry::Item { label: "顯示 qbt-rs", enabled: true, event: TrayEvent::ToggleWindow }
        );
    }

    #[test]
    fn tooltip_has_both_rates() {
        let state = TrayState { download: "1.5 MiB/s".into(), upload: "0 B/s".into(), ..TrayState::default() };
        assert_eq!(state.tooltip(), "下載速度：1.5 MiB/s\n上傳速度：0 B/s");
    }

    #[test]
    fn icon_has_opaque_body_and_transparent_corners() {
        for size in theme::APP_ICON_SIZES {
            let rgba = icon_rgba(size);
            assert_eq!(rgba.len(), (size * size * 4) as usize);
            let alpha = |x: u32, y: u32| rgba[((y * size + x) * 4 + 3) as usize];
            assert_eq!(alpha(0, 0), 0, "{size}px 左上角應該透明（圓角）");
            assert_eq!(alpha(size / 2, size / 2), 255, "{size}px 中心應該不透明");
            // 中心在箭桿上：顏色是前景色（箭頭），不是底色。
            let (back, fore) = theme::app_icon_colors();
            let center = ((size / 2 * size + size / 2) * 4) as usize;
            let red = rgba[center] as f32 / 255.0;
            assert!((red - fore.r).abs() < (red - back.r).abs(), "{size}px 中心應該是箭頭的顏色");
        }
    }
}
