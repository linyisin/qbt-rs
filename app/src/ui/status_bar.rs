// qbt-rs — 狀態列
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 項目與順序對照 qBittorrent 的 src/gui/statusbar.cpp：
//   左邊：可用空間、外部 IP；右邊：DHT 節點數｜連線狀態｜替代速率｜↓ 下載｜↑ 上傳。
// 下載／上傳按一下開啟全域速率限制（同 qBittorrent）。

use iced::widget::{button, container, row, space, tooltip, Row};
use iced::{Alignment, Element, Length};

use crate::a11y::tree::{Info, Role};
use crate::app::{App, Message};
use crate::format;
use crate::model::{ConnectionStatus, StatusGroup};
use crate::theme::{self, size, IconTone, Surface};

use super::focusable::{described, focusable, group, Kind};
use super::icons::{icon, Icon};
use super::widgets::{small, small_number, tip, vline};

pub fn view(app: &App) -> Element<'_, Message> {
    let s = &app.session;
    let u = app.settings.units;
    let t = app.tokens();

    let mut left: Row<'_, Message> = row![].spacing(size::SPACE_3).align_y(Alignment::Center);
    if let Some(free) = s.free_space {
        left = left.push(
            row![
                icon(Icon::HardDrive, size::ICON_SMALL, IconTone::Secondary),
                small("可用空間"),
                small_number(format::format_size(Some(free), u)),
            ]
            .spacing(size::SPACE_1 + 2.0)
            .align_y(Alignment::Center),
        );
    }
    if let Some(ip) = &s.external_ip {
        left = left.push(
            row![icon(Icon::Globe, size::ICON_SMALL, IconTone::Secondary), small("外部 IP"), small_number(ip.as_str())]
                .spacing(size::SPACE_1 + 2.0)
                .align_y(Alignment::Center),
        );
    }

    let dht = match s.dht_nodes {
        Some(nodes) => format!("DHT：{nodes} 個節點"),
        None => "DHT：—".to_string(),
    };

    // 連線狀態：圖示＋色調，tooltip 說明狀態與可能的原因（純圖示一定要有 tooltip）。
    let (glyph, status) = match s.connection_status {
        ConnectionStatus::Connected => (Icon::Wifi, StatusGroup::Seeding),
        ConnectionStatus::Firewalled => (Icon::Warning, StatusGroup::Stalled),
        ConnectionStatus::Disconnected => (Icon::WifiOff, StatusGroup::Error),
    };
    let connection_text = format!("連線狀態：{}", s.connection_status.label());
    let connection = described(
        container(icon(glyph, size::ICON_SMALL, IconTone::Status(status))).padding([0.0, size::SPACE_1]),
        Info::new(Role::Status),
    )
    .name(connection_text.clone());
    let connection = tip(connection, connection_text, tooltip::Position::Top);

    // 替代速率：圖示＋「開啟／關閉」文字，不只靠顏色。
    let alt = flat(
        row![
            icon(
                Icon::Gauge,
                size::ICON_SMALL,
                if s.alt_speed_enabled { IconTone::Accent } else { IconTone::Secondary }
            ),
            small(if s.alt_speed_enabled { "替代速率：開啟" } else { "替代速率：關閉" }),
        ]
        .spacing(size::SPACE_1 + 2.0)
        .align_y(Alignment::Center)
        .into(),
        app.capabilities.alt_speed.then_some(Message::ToggleAltSpeed),
        "切換替代速率限制",
    );

    let rate =
        |arrow: Icon, tone: IconTone, color, rate: u64, limit: u64, total: u64, upload: bool, hint: &'static str| {
            let mut line: Row<'_, Message> = row![
                icon(arrow, size::ICON_SMALL, tone),
                small_number(format::format_speed(Some(rate), u)).color(color),
            ]
            .spacing(size::SPACE_1)
            .align_y(Alignment::Center);
            if limit > 0 {
                line = line.push(
                    small_number(format!("（{}）", format::format_speed_limit(limit, u))).style(theme::text_secondary),
                );
            }
            line = line
                .push(small_number(format!("[{}]", format::format_size(Some(total), u))).style(theme::text_secondary));
            flat(line.into(), Some(Message::OpenGlobalLimit { upload }), hint)
        };

    let download = rate(
        Icon::ArrowDown,
        IconTone::Status(StatusGroup::Downloading),
        t.download().text,
        s.download_rate,
        s.download_limit,
        s.session_downloaded,
        false,
        "下載速率（括號是全域限制，方括號是本次工作階段的總量）。按一下設定全域下載速率限制",
    );
    let upload = rate(
        Icon::ArrowUp,
        IconTone::Status(StatusGroup::Seeding),
        t.upload().text,
        s.upload_rate,
        s.upload_limit,
        s.session_uploaded,
        true,
        "上傳速率（括號是全域限制，方括號是本次工作階段的總量）。按一下設定全域上傳速率限制",
    );

    let divider = || container(vline()).height(Length::Fixed(size::STATUS_BAR_HEIGHT - size::SPACE_3));

    group(
        row![
            left,
            space().width(Length::Fill),
            small(dht),
            divider(),
            connection,
            divider(),
            alt,
            divider(),
            download,
            divider(),
            upload,
        ]
        .spacing(size::SPACE_2)
        .align_y(Alignment::Center),
    )
    .height(Length::Fixed(size::STATUS_BAR_HEIGHT))
    .padding([0.0, size::SPACE_3])
    .center_y(Length::Fixed(size::STATUS_BAR_HEIGHT))
    .width(Length::Fill)
    .style(theme::surface(Surface::Base))
    .into()
}

/// 狀態列上的平面按鈕（移過才有底色）。
fn flat<'a>(content: Element<'a, Message>, on_press: Option<Message>, hint: &'a str) -> Element<'a, Message> {
    let enabled = on_press.is_some();
    let button = button(container(content).center_y(Length::Fill))
        .height(Length::Fixed(size::STATUS_BAR_HEIGHT - size::SPACE_1))
        .padding([0.0, size::SPACE_2])
        .style(theme::toolbar_button)
        .on_press_maybe(on_press);
    let button = tip(button, hint, tooltip::Position::Top);
    focusable(button, Kind::Button).enabled(enabled).ring_inside().into()
}
