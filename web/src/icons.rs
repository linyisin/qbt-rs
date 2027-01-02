// qbt-rs 網頁 — 圖示：和桌面同一套（Lucide，ISC 授權，見 app/assets/icons/LICENSE）
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::prelude::*;
use qbt_core::model::StatusIcon;

macro_rules! icons {
    ($($name:ident => $file:literal),+ $(,)?) => {
        $(pub const $name: &str = include_str!(concat!("../../app/assets/icons/", $file, ".svg"));)+
    };
}

icons! {
    ARROW_DOWN => "arrow-down",
    ARROW_UP => "arrow-up",
    CHART => "chart-line",
    CHECK => "check",
    CHEVRON_DOWN => "chevron-down",
    CHEVRON_UP => "chevron-up",
    CLOCK => "clock",
    CLOSE => "x",
    FOLDER => "folder",
    GAUGE => "gauge",
    HARD_DRIVE => "hard-drive",
    HOURGLASS => "hourglass",
    INFO => "info",
    LAYERS => "layers",
    LIST => "list",
    LOCK => "lock",
    PAUSE => "pause",
    PENCIL => "pencil",
    PLAY => "play",
    PLUS => "plus",
    REFRESH => "refresh-cw",
    RSS => "rss",
    SEARCH => "search",
    SETTINGS => "settings",
    TAG => "tag",
    TRACKER => "radio-tower",
    TRASH => "trash",
    WARNING => "triangle-alert",
    WIFI => "wifi",
    WIFI_OFF => "wifi-off",
    ZAP => "zap",
}

pub fn of(icon: StatusIcon) -> &'static str {
    match icon {
        StatusIcon::ArrowDown => ARROW_DOWN,
        StatusIcon::ArrowUp => ARROW_UP,
        StatusIcon::Clock => CLOCK,
        StatusIcon::Pause => PAUSE,
        StatusIcon::Hourglass => HOURGLASS,
        StatusIcon::Refresh => REFRESH,
        StatusIcon::Warning => WARNING,
        StatusIcon::Check => CHECK,
    }
}

/// 裝飾用的圖示：旁邊一定有文字，或按鈕有 `aria-label`。
pub fn icon(svg: &'static str) -> impl IntoView {
    view! { <span class="icon" aria-hidden="true" inner_html=svg></span> }
}
