// qbt-rs 網頁 — 工具列
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::dialogs::{self, Dialog};
use crate::store::Store;
use crate::{api, icons, is_typing, menu, set_theme, store};

const THEMES: [(&str, &str); 3] = [("", "跟隨系統"), ("light", "淺色"), ("dark", "深色")];

#[component]
pub fn Toolbar() -> impl IntoView {
    let store = expect_context::<Store>();
    let search = NodeRef::<html::Input>::new();
    let none = move || store.selected.with(|s| s.is_empty());
    let button = move |label: &'static str, icon: &'static str, run: fn(Store)| {
        view! {
            <button class="tool" title=label aria-label=label disabled=none on:click=move |_| run(store)>
                {icons::icon(icon)}
            </button>
        }
    };
    let keys = window_event_listener(ev::keydown, move |e| {
        let busy = store.dialog.with_untracked(Option::is_some)
            || store.menu.with_untracked(Option::is_some);
        if e.key() == "f" && (e.ctrl_key() || e.meta_key()) && !busy && !is_typing(&e) {
            if let Some(input) = search.get_untracked() {
                e.prevent_default();
                let _ = input.focus();
            }
        }
    });
    on_cleanup(move || keys.remove());
    let more = move |e: web_sys::MouseEvent| {
        let at = event_target::<web_sys::Element>(&e);
        let button = at
            .closest("button")
            .ok()
            .flatten()
            .unwrap_or(at)
            .get_bounding_client_rect();
        store.menu.set(Some((button.left(), button.bottom() + 4.0)));
    };
    let logout = move |_| {
        spawn_local(async move {
            match api::post("auth/logout", &[]).await {
                Ok(_) => store.logged_out(),
                Err(failure) => store.fail(failure),
            }
        })
    };
    view! {
        <header class="toolbar">
            <button
                class="tool" title="側欄" aria-label="側欄"
                aria-expanded=move || store.sidebar_open.get().to_string()
                on:click=move |_| store.sidebar_open.update(|o| *o = !*o)
            >{icons::icon(icons::LIST)}</button>
            <button class="tool" title="新增 torrent" aria-label="新增 torrent" on:click=move |_| dialogs::add(store, None)>
                {icons::icon(icons::PLUS)}
            </button>
            <span class="gap"></span>
            {button("開始", icons::PLAY, |s| s.run_selected("torrents/start", vec![]))}
            {button("停止", icons::PAUSE, |s| s.run_selected("torrents/stop", vec![]))}
            {button("移除…", icons::TRASH, dialogs::remove)}
            <button
                class="tool" title="更多操作" aria-label="更多操作" aria-haspopup="menu" disabled=none on:click=more
            >{icons::icon(icons::CHEVRON_DOWN)}</button>
            <label class="search">
                {icons::icon(icons::SEARCH)}
                <span class="hidden">"篩選 torrent 名稱"</span>
                <input
                    node_ref=search type="search" placeholder="篩選 torrent 名稱…"
                    prop:value=move || store.search.get()
                    on:input=move |e| store.search.set(event_target_value(&e))
                />
            </label>
            <button
                class="tool" title="詳細資料" aria-label="詳細資料"
                aria-expanded=move || store.details_open.get().to_string()
                on:click=move |_| store.details_open.update(|o| *o = !*o)
            >{icons::icon(icons::INFO)}</button>
            <button
                class="tool wide-only" title="選擇欄位" aria-label="選擇欄位"
                on:click=move |_| store.dialog.set(Some(Dialog::Columns))
            >{icons::icon(icons::SETTINGS)}</button>
            <span class="wide-only"><ThemePicker/></span>
            <button class="tool" title="登出" aria-label="登出" on:click=logout>{icons::icon(icons::LOCK)}</button>
        </header>
    }
}

/// 深淺色的選擇：寬的畫面在工具列，窄的在側欄最下面。
#[component]
pub fn ThemePicker() -> impl IntoView {
    let theme = store::load("theme");
    view! {
        <select title="主題" aria-label="主題" on:change=move |e| set_theme(&event_target_value(&e))>
            {THEMES.map(|(value, label)| view! { <option value=value selected=theme == value>{label}</option> })}
        </select>
    }
}

/// 列表上的快捷鍵（同桌面）；處理了回傳 `true`。
pub fn shortcut(store: Store, e: &web_sys::KeyboardEvent) -> bool {
    match e.key().as_str() {
        "Delete" => dialogs::remove(store),
        "F2" => menu::rename(store),
        _ => return false,
    }
    true
}
