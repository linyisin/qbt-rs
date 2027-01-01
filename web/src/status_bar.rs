// qbt-rs 網頁 — 狀態列
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::prelude::*;
use qbt_core::format::{format_size, format_speed};
use qbt_core::model::ConnectionStatus;

use crate::dialogs;
use crate::icons::{self, icon};
use crate::store::{Store, UNITS};

/// `12.4 MiB/s [上限] (這次執行的總量)`，同桌面。
fn speed(rate: u64, limit: u64, total: u64) -> String {
    let limit = if limit > 0 {
        format!(" [{}]", format_speed(Some(limit), UNITS))
    } else {
        String::new()
    };
    format!(
        "{}{limit} ({})",
        format_speed(Some(rate), UNITS),
        format_size(Some(total), UNITS)
    )
}

#[component]
pub fn StatusBar() -> impl IntoView {
    let store = expect_context::<Store>();
    let s = store.server;
    let alternative = Memo::new(move |_| s.with(|s| s.alt_speed));
    let connection = Memo::new(move |_| s.with(|s| s.connection));
    view! {
        <footer class="status-bar">
            <span class="wide-only" title="可用空間">
                {icon(icons::HARD_DRIVE)}"可用空間 "{move || s.with(|s| format_size(Some(s.free_space), UNITS))}
            </span>
            <span class="wide-only">{move || s.with(|s| format!("DHT：{} 個節點", s.dht_nodes))}</span>
            <span title=move || connection.get().label()>
                {move || icon(match connection.get() {
                    ConnectionStatus::Connected => icons::WIFI,
                    ConnectionStatus::Firewalled => icons::WARNING,
                    ConnectionStatus::Disconnected => icons::WIFI_OFF,
                })}
                <span class="hidden">"連線狀態："{move || connection.get().label()}</span>
            </span>
            <button
                class="plain" title="替代速率限制" aria-label="替代速率限制"
                aria-pressed=move || alternative.get().to_string()
                on:click=move |_| store.run("transfer/toggleSpeedLimitsMode", vec![])
            >{icon(icons::GAUGE)}{move || if alternative.get() { "替代速率" } else { "" }}</button>
            <button
                class="plain number tone downloading" title="下載速率。按一下設定全域的限制"
                on:click=move |_| dialogs::global_limit(store, false)
            >
                {icon(icons::ARROW_DOWN)}<span class="hidden">"下載 "</span>
                {move || s.with(|s| speed(s.download_rate, s.download_limit, s.session_downloaded))}
            </button>
            <button
                class="plain number tone seeding" title="上傳速率。按一下設定全域的限制"
                on:click=move |_| dialogs::global_limit(store, true)
            >
                {icon(icons::ARROW_UP)}<span class="hidden">"上傳 "</span>
                {move || s.with(|s| speed(s.upload_rate, s.upload_limit, s.session_uploaded))}
            </button>
        </footer>
    }
}
