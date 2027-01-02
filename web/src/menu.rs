// qbt-rs 網頁 — torrent 的操作選單（右鍵、選單鍵、工具列的「更多」）
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::dialogs::{self, Dialog};
use crate::icons::{self, icon};
use crate::store::{Row, Store};
use crate::{api, options};

type Run = fn(Store);

enum Entry {
    Line,
    Item(&'static str, &'static str, Run),
    /// 只能對一個 torrent 做的。
    One(&'static str, Run),
    /// 可以打勾的：目前開著沒有、怎麼切換。
    Check(&'static str, fn(&Row) -> bool, fn(Store, bool)),
}

use Entry::{Check, Item, Line, One};

fn flag(name: &'static str, on: bool) -> Vec<(&'static str, String)> {
    vec![(name, on.to_string())]
}

/// 哪一個選單。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    Torrent,
    Program,
}

const PROGRAM: &[Entry] = &[
    Item("設定…", icons::SETTINGS, |s| s.dialog.set(Some(Dialog::Settings))),
    Item("製作 torrent…", icons::PLUS, |s| s.dialog.set(Some(Dialog::Creator))),
    Item("統計…", icons::CHART, |s| s.dialog.set(Some(Dialog::Statistics))),
    Item("選擇欄位…", icons::LIST, |s| s.dialog.set(Some(Dialog::Columns))),
    Line,
    Item("登出", icons::LOCK, logout),
];

fn logout(store: Store) {
    spawn_local(async move {
        match api::post("auth/logout", &[]).await {
            Ok(_) => store.logged_out(),
            Err(failure) => store.fail(failure),
        }
    });
}

const TORRENT: &[Entry] = &[
    Item("開始", icons::PLAY, |s| s.run_selected("torrents/start", vec![])),
    Item("強制開始", icons::ZAP, |s| s.run_selected("torrents/setForceStart", flag("value", true))),
    Item("停止", icons::PAUSE, |s| s.run_selected("torrents/stop", vec![])),
    Item("移除…", icons::TRASH, dialogs::remove),
    Line,
    One("重新命名…", rename),
    Item("設定位置…", icons::FOLDER, dialogs::location),
    Item("分類…", icons::FOLDER, dialogs::category),
    Item("標籤…", icons::TAG, dialogs::tags),
    Check(
        "自動 torrent 管理",
        |t| t.auto_managed,
        |s, on| s.run_selected("torrents/setAutoManagement", flag("enable", on)),
    ),
    Line,
    Item("Torrent 選項…", icons::SETTINGS, options::torrent),
    Item("限制下載速率…", icons::ARROW_DOWN, |s| dialogs::torrent_limit(s, false)),
    Item("限制上傳速率…", icons::ARROW_UP, |s| dialogs::torrent_limit(s, true)),
    Item("分享限制…", icons::GAUGE, options::share_limits),
    Check("依順序下載", |t| t.sequential, |s, _| s.run_selected("torrents/toggleSequentialDownload", vec![])),
    Check(
        "先下載第一和最後一塊",
        |t| t.first_last_piece,
        |s, _| s.run_selected("torrents/toggleFirstLastPiecePrio", vec![]),
    ),
    Check("超級做種模式", |t| t.super_seeding, |s, on| s.run_selected("torrents/setSuperSeeding", flag("value", on))),
    Line,
    Item("強制重新檢查", icons::REFRESH, |s| s.run_selected("torrents/recheck", vec![])),
    Item("強制重新宣告", icons::TRACKER, |s| s.run_selected("torrents/reannounce", vec![])),
    Line,
    Item("移到佇列頂端", "", |s| s.run_selected("torrents/topPrio", vec![])),
    Item("佇列上移", "", |s| s.run_selected("torrents/increasePrio", vec![])),
    Item("佇列下移", "", |s| s.run_selected("torrents/decreasePrio", vec![])),
    Item("移到佇列底端", "", |s| s.run_selected("torrents/bottomPrio", vec![])),
    Line,
    Item("複製名稱", "", |s| copy(s, "名稱", |_, t| t.name.clone())),
    Item("複製磁力連結", "", |s| copy(s, "磁力連結", |s, t| s.field(t.id.as_str(), "magnet_uri"))),
    Item("複製資訊雜湊值", "", |s| copy(s, "資訊雜湊值", |_, t| t.id.0.clone())),
    Item("匯出 .torrent", "", export),
];

pub fn rename(store: Store) {
    if let [one] = store.selected_rows().as_slice() {
        dialogs::rename(store, one);
    }
}

fn copy(store: Store, what: &'static str, text: fn(Store, &Row) -> String) {
    let text: Vec<String> = store.selected_rows().iter().map(|t| text(store, t)).collect();
    let text = text.join("\n");
    // 剪貼簿只有 https 或本機的網頁能用；其他的顯示出來讓使用者自己複製。
    if !window().is_secure_context() {
        store.dialog.set(Some(Dialog::Text { title: what, text }));
        return;
    }
    spawn_local(async move {
        match JsFuture::from(window().navigator().clipboard().write_text(&text)).await {
            Ok(_) => store.notice.set(format!("已複製{what}")),
            Err(_) => store.dialog.set(Some(Dialog::Text { title: what, text })),
        }
    });
}

fn export(store: Store) {
    for t in store.selected_rows().iter().filter(|t| t.has_metadata) {
        let Ok(link) = document().create_element("a") else {
            return;
        };
        let _ = link.set_attribute("href", &format!("api/v2/torrents/export?hash={}", t.id.as_str()));
        let _ = link.set_attribute("download", "");
        link.unchecked_into::<web_sys::HtmlElement>().click();
    }
}

#[component]
pub fn Menu() -> impl IntoView {
    let store = expect_context::<Store>();
    move || store.menu.get().map(|(kind, x, y)| view! { <Open kind x y/> })
}

#[component]
fn Open(kind: MenuKind, x: f64, y: f64) -> impl IntoView {
    let store = expect_context::<Store>();
    let list = NodeRef::<html::Div>::new();
    let place = RwSignal::new((x, y));
    let items = move || {
        let found = list.get_untracked()?.query_selector_all("button:enabled").ok()?;
        let items = (0..found.length()).filter_map(|i| found.get(i)?.dyn_into::<web_sys::HtmlElement>().ok());
        Some(items.collect::<Vec<_>>())
    };
    // 放得下的位置，焦點移到第一項。
    Effect::new(move |_| {
        let Some(menu) = list.get() else { return };
        let size = menu.get_bounding_client_rect();
        let limit = |value: Result<JsValue, _>| value.ok().and_then(|v: JsValue| v.as_f64()).unwrap_or(600.0) - 8.0;
        let (right, bottom) = (limit(window().inner_width()), limit(window().inner_height()));
        place.set((x.min(right - size.width()).max(8.0), y.min(bottom - size.height()).max(8.0)));
        if let Some(first) = items().and_then(|i| i.into_iter().next()) {
            let _ = first.focus();
        }
    });
    let close = move || {
        store.menu.set(None);
        focus_table();
    };
    let on_key = move |e: web_sys::KeyboardEvent| {
        let Some(items) = items().filter(|i| !i.is_empty()) else {
            return;
        };
        let focused = document().active_element();
        let now = items.iter().position(|i| focused.as_ref() == Some(i.as_ref())).unwrap_or(0);
        let next = match e.key().as_str() {
            "ArrowDown" => (now + 1) % items.len(),
            "ArrowUp" => (now + items.len() - 1) % items.len(),
            "Home" => 0,
            "End" => items.len() - 1,
            "Escape" | "Tab" => {
                e.prevent_default();
                return close();
            }
            _ => return,
        };
        e.prevent_default();
        let _ = items[next].focus();
    };
    let (label, entries) = match kind {
        MenuKind::Torrent => ("torrent 的操作", TORRENT),
        MenuKind::Program => ("程式選單", PROGRAM),
    };
    let rows = store.selected_rows();
    let entry = move |entry: &'static Entry| match entry {
        Line => view! { <hr/> }.into_any(),
        Item(label, svg, run) => {
            let run = *run;
            view! {
                <button role="menuitem" tabindex="-1" on:click=move |_| { close(); run(store) }>{icon(svg)}{*label}</button>
            }.into_any()
        }
        One(label, run) => {
            let (run, off) = (*run, rows.len() != 1);
            view! {
                <button role="menuitem" tabindex="-1" disabled=off on:click=move |_| { close(); run(store) }>
                    {icon("")}{*label}
                </button>
            }
            .into_any()
        }
        Check(label, is_on, toggle) => {
            let (on, toggle) = (!rows.is_empty() && rows.iter().all(is_on), *toggle);
            view! {
                <button
                    role="menuitemcheckbox" tabindex="-1" aria-checked=on.to_string()
                    on:click=move |_| { close(); toggle(store, !on) }
                >{icon(if on { icons::CHECK } else { "" })}{*label}</button>
            }
            .into_any()
        }
    };
    view! {
        <div class="menu-back" on:click=move |_| close() on:contextmenu=move |e| { e.prevent_default(); close() }></div>
        <div
            class="menu" role="menu" aria-label=label node_ref=list on:keydown=on_key
            style:left=move || format!("{}px", place.get().0) style:top=move || format!("{}px", place.get().1)
        >{entries.iter().map(entry).collect_view()}</div>
    }
}

/// 選單、對話框關閉後回到列表。
pub fn focus_table() {
    if let Some(table) = document().get_element_by_id("torrents") {
        let _ = table.unchecked_into::<web_sys::HtmlElement>().focus();
    }
}
