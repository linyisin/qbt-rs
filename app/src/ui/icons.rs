// qbt-rs — 圖示：統一使用 Lucide 的 outline 圖示（ISC 授權，SVG 內嵌），不使用 emoji
// SPDX-License-Identifier: GPL-3.0-or-later
//
// SVG 檔在 app/assets/icons/，授權檔是同資料夾的 LICENSE。
// 圖示顏色一律由 theme.rs 的 token 決定（svg 的 color filter），這裡不寫任何色碼。

use std::collections::HashMap;
use std::sync::OnceLock;

use iced::widget::svg::{self, Svg};
use iced::Length;

use crate::model::StatusIcon;
use crate::theme::{self, IconTone};

macro_rules! icons {
    ($( $variant:ident => $file:literal ),+ $(,)?) => {
        /// 介面用到的圖示。
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Icon {
            $( $variant ),+
        }

        impl Icon {
            pub const ALL: &'static [Icon] = &[ $( Icon::$variant ),+ ];

            fn bytes(self) -> &'static [u8] {
                match self {
                    $( Icon::$variant => include_bytes!(concat!("../../assets/icons/", $file, ".svg")) ),+
                }
            }
        }
    };
}

icons! {
    ArrowDown => "arrow-down",
    ArrowUp => "arrow-up",
    ArrowDownUp => "arrow-down-up",
    Clock => "clock",
    Pause => "pause",
    Hourglass => "hourglass",
    Refresh => "refresh-cw",
    Warning => "triangle-alert",
    Check => "check",
    Play => "play",
    Stop => "square",
    Trash => "trash",
    Plus => "plus",
    Link => "link",
    FilePlus => "file-plus",
    Settings => "settings",
    Search => "search",
    ChevronUp => "chevron-up",
    ChevronDown => "chevron-down",
    ChevronRight => "chevron-right",
    ChevronsUp => "chevrons-up",
    ChevronsDown => "chevrons-down",
    Folder => "folder",
    FolderOpen => "folder-open",
    FolderPlus => "folder-plus",
    Tag => "tag",
    Tracker => "radio-tower",
    List => "list",
    CircleCheck => "circle-check",
    CircleX => "circle-alert",
    CirclePause => "circle-pause",
    CirclePlay => "circle-play",
    Activity => "activity",
    Close => "x",
    Gauge => "gauge",
    Globe => "globe",
    HardDrive => "hard-drive",
    Funnel => "funnel",
    Lock => "lock",
    Magnet => "magnet",
    Help => "circle-help",
    Info => "info",
    Layers => "layers",
    Users => "users",
    FileText => "file-text",
    ChartLine => "chart-line",
    Zap => "zap",
    Copy => "copy",
    Pencil => "pencil",
    Move => "move",
    Wifi => "wifi",
    WifiOff => "wifi-off",
    Rss => "rss",
    Inbox => "inbox",
}

impl Icon {
    /// SVG handle（每個圖示只建立一次）。
    pub fn handle(self) -> svg::Handle {
        static HANDLES: OnceLock<HashMap<Icon, svg::Handle>> = OnceLock::new();
        HANDLES
            .get_or_init(|| {
                Icon::ALL
                    .iter()
                    .map(|icon| (*icon, svg::Handle::from_memory(icon.bytes())))
                    .collect()
            })
            .get(&self)
            .cloned()
            .unwrap_or_else(|| svg::Handle::from_memory(self.bytes()))
    }
}

impl From<StatusIcon> for Icon {
    fn from(icon: StatusIcon) -> Self {
        match icon {
            StatusIcon::ArrowDown => Icon::ArrowDown,
            StatusIcon::ArrowUp => Icon::ArrowUp,
            StatusIcon::Clock => Icon::Clock,
            StatusIcon::Pause => Icon::Pause,
            StatusIcon::Hourglass => Icon::Hourglass,
            StatusIcon::Refresh => Icon::Refresh,
            StatusIcon::Warning => Icon::Warning,
            StatusIcon::Check => Icon::Check,
        }
    }
}

/// 指定大小與色調的圖示元件。
pub fn icon<'a>(icon: Icon, size: f32, tone: IconTone) -> Svg<'a> {
    Svg::new(icon.handle())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(theme::icon(tone))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StatusGroup;
    use std::collections::HashSet;

    #[test]
    fn every_icon_is_an_outline_svg() {
        for icon in Icon::ALL {
            let source = std::str::from_utf8(icon.bytes()).expect("SVG 必須是 UTF-8");
            assert!(source.contains("<svg"), "{icon:?}");
            // Lucide 的 outline 風格：不填色、用 currentColor 描邊。
            assert!(source.contains("fill=\"none\""), "{icon:?} 應該是 outline 圖示");
            assert!(source.contains("stroke=\"currentColor\""), "{icon:?}");
        }
    }

    #[test]
    fn status_groups_use_distinct_icons() {
        let icons: HashSet<Icon> = StatusGroup::ALL.iter().map(|g| Icon::from(g.icon())).collect();
        assert_eq!(icons.len(), StatusGroup::ALL.len());
    }
}
