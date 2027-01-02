// qbt-rs 網頁 — 版面：側欄、工具列、列表、詳細面板、狀態列（骨架同桌面與 qBittorrent）
// SPDX-License-Identifier: GPL-3.0-or-later

mod api;
mod creator;
mod details;
mod dialogs;
mod forms;
mod icons;
mod login;
mod menu;
mod options;
mod rss;
mod search;
mod settings;
mod sidebar;
mod status_bar;
mod store;
mod table;
mod toolbar;

use leptos::ev;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use store::{Page, Session, Store};

fn main() {
    // 載入前的說明（index.html）換成介面。
    if let Some(loading) = document().get_element_by_id("loading") {
        loading.remove();
    }
    leptos::mount::mount_to_body(App);
}

/// 深淺色：空的是跟著系統。
pub fn set_theme(theme: &str) {
    if let Some(root) = document().document_element() {
        let _ = match theme {
            "" => root.remove_attribute("data-theme"),
            name => root.set_attribute("data-theme", name),
        };
    }
    store::save("theme", theme);
}

#[component]
fn App() -> impl IntoView {
    let store = Store::new();
    provide_context(store);
    set_theme(&store::load("theme"));
    store.start();

    let woke = window_event_listener(ev::visibilitychange, move |_| store.refresh());
    let resized = window_event_listener(ev::resize, move |_| {
        let narrow = store::is_narrow();
        if store.narrow.get_untracked() != narrow {
            store.narrow.set(narrow);
            store.sidebar_open.set(!narrow);
            store.details_open.set(!narrow);
        }
    });
    on_cleanup(move || {
        woke.remove();
        resized.remove();
    });

    view! {
        {move || match store.session.get() {
            Session::Unknown => view! {
                <p class="center" role="status">
                    {move || if store.offline.get() { "連不上 qbt-rs，正在重試…" } else { "連線中…" }}
                </p>
            }.into_any(),
            Session::LoggedOut => view! { <login::Login/> }.into_any(),
            Session::LoggedIn => view! { <Main/> }.into_any(),
        }}
    }
}

#[component]
fn Main() -> impl IntoView {
    let store = expect_context::<Store>();
    let dropping = RwSignal::new(false);
    let has_files = |e: &web_sys::DragEvent| e.data_transfer().is_some_and(|d| d.types().includes(&"Files".into(), 0));
    let on_drop = move |e: web_sys::DragEvent| {
        if !has_files(&e) {
            return;
        }
        e.prevent_default();
        dropping.set(false);
        if let Some(files) = e.data_transfer().and_then(|d| d.files()) {
            dialogs::add(store, Some(files));
        }
    };
    view! {
        <h1 class="hidden">"qbt-rs"</h1>
        <a class="skip" href="#torrents">"跳到 torrent 列表"</a>
        <div
            class="app"
            class:dropping=move || dropping.get()
            on:dragover=move |e| if has_files(&e) { e.prevent_default(); dropping.set(true); }
            on:dragleave=move |e: web_sys::DragEvent| if e.related_target().is_none() { dropping.set(false) }
            on:drop=on_drop
        >
            <toolbar::Toolbar/>
            <div class="alerts" role="alert">
                {move || store.offline.get().then(|| view! {
                    <p class="alert">{icons::icon(icons::WIFI_OFF)}"連不上 qbt-rs，畫面上是之前的資料。正在重試…"</p>
                })}
                {move || store.error.get().map(|text| view! {
                    <p class="alert">
                        {icons::icon(icons::WARNING)}<span>{text}</span>
                        <button class="plain" aria-label="關閉這則訊息" on:click=move |_| store.error.set(None)>
                            {icons::icon(icons::CLOSE)}
                        </button>
                    </p>
                })}
            </div>
            <p class="hidden" role="status">{move || store.notice.get()}</p>
            <PageTabs/>
            <div id="page" role="tabpanel" aria-labelledby=move || format!("page-{}", page_index(store.page.get()))>
                {move || match store.page.get() {
                    Page::Transfers => view! {
                        <div class="body">
                            <Show when=move || store.sidebar_open.get()><sidebar::Sidebar/></Show>
                            <main>
                                <Show when=move || store.narrow.get()><table::SortBar/></Show>
                                <table::Table/>
                                <Show when=move || store.details_open.get()><details::Details/></Show>
                            </main>
                        </div>
                    }.into_any(),
                    Page::Search => view! { <search::Search/> }.into_any(),
                    Page::Rss => view! { <rss::Rss/> }.into_any(),
                }}
            </div>
            <status_bar::StatusBar/>
        </div>
        <menu::Menu/>
        <dialogs::Dialogs/>
    }
}

const PAGES: [(Page, &str, &str); 3] =
    [(Page::Transfers, "傳輸", icons::LAYERS), (Page::Search, "搜尋", icons::SEARCH), (Page::Rss, "RSS", icons::RSS)];

fn page_index(page: Page) -> usize {
    PAGES.iter().position(|p| p.0 == page).unwrap_or(0)
}

#[component]
fn PageTabs() -> impl IntoView {
    let store = expect_context::<Store>();
    let keys = move |e: web_sys::KeyboardEvent| {
        if let Some(next) = forms::tab_key(&e, page_index(store.page.get_untracked()), PAGES.len(), "page") {
            store.page.set(PAGES[next].0);
        }
    };
    view! {
        <div class="tabs">
            <div role="tablist" aria-label="分頁" on:keydown=keys>
                {PAGES.iter().enumerate().map(|(i, (page, label, svg))| {
                    let chosen = move || store.page.get() == *page;
                    view! {
                        <button
                            id=format!("page-{i}") role="tab" aria-controls="page"
                            aria-selected=move || chosen().to_string() tabindex=move || if chosen() { "0" } else { "-1" }
                            on:click=move |_| store.page.set(*page)
                        >{icons::icon(svg)}{*label}</button>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

/// 事件的目標是輸入框之類的：快捷鍵不處理。
pub fn is_typing(event: &web_sys::KeyboardEvent) -> bool {
    let target = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok());
    target.is_some_and(|t| matches!(t.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
}
