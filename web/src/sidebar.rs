// qbt-rs 網頁 — 側欄：狀態、分類、標籤、tracker
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::prelude::*;
use qbt_core::model::{StatusFilter, StatusGroup, TorrentFilter};

use crate::dialogs;
use crate::icons::{self, icon};
use crate::store::Store;
use crate::toolbar::ThemePicker;

fn look(filter: StatusFilter) -> (&'static str, &'static str) {
    use StatusFilter::*;
    let group = match filter {
        All => return (icons::LAYERS, ""),
        Running | Active => return (icons::PLAY, ""),
        Inactive => return (icons::PAUSE, ""),
        Downloading => StatusGroup::Downloading,
        Seeding => StatusGroup::Seeding,
        Completed => StatusGroup::Completed,
        Stopped => StatusGroup::Paused,
        Stalled | StalledUploading | StalledDownloading => StatusGroup::Stalled,
        Checking | Moving => StatusGroup::Checking,
        Errored => StatusGroup::Error,
    };
    (icons::of(group.icon()), group.name())
}

/// 一個選項：點了套用 `filter`。
fn item<V: IntoView + 'static>(
    store: Store,
    icon: V,
    label: String,
    chosen: impl Fn(&TorrentFilter) -> bool + Send + Sync + 'static,
    count: impl Fn() -> usize + Send + Sync + 'static,
    choose: impl Fn(&mut TorrentFilter) + 'static,
) -> impl IntoView {
    let chosen = Memo::new(move |_| store.filter.with(&chosen));
    let count = Memo::new(move |_| count());
    let title = label.clone();
    view! {
        <button
            class="side-item" title=title
            aria-pressed=move || chosen.get().to_string()
            on:click=move |_| store.set_filter(|f| choose(f))
        >{icon}<span class="label">{label}</span><span class="number">{count}</span></button>
    }
}

fn matching(store: Store, filter: TorrentFilter) -> usize {
    store
        .torrents
        .with(|t| t.values().filter(|t| filter.matches(t)).count())
}

#[component]
pub fn Sidebar() -> impl IntoView {
    let store = expect_context::<Store>();
    let categories = Memo::new(move |_| store.labels.with(|l| l.categories.clone()));
    let tags = Memo::new(move |_| store.labels.with(|l| l.tags.clone()));
    let hosts = Memo::new(move |_| {
        store
            .labels
            .with(|l| l.trackers.keys().cloned().collect::<Vec<_>>())
    });

    let by_category = move |label: String, category: Option<String>| {
        let (a, b, c) = (category.clone(), category.clone(), category);
        let count = move || {
            matching(
                store,
                TorrentFilter {
                    category: b.clone(),
                    ..Default::default()
                },
            )
        };
        item(
            store,
            icon(icons::FOLDER),
            label,
            move |f| f.category == a,
            count,
            move |f| f.category = c.clone(),
        )
    };
    let by_tag = move |label: String, tag: Option<String>| {
        let (a, b, c) = (tag.clone(), tag.clone(), tag);
        let count = move || {
            matching(
                store,
                TorrentFilter {
                    tag: b.clone(),
                    ..Default::default()
                },
            )
        };
        item(
            store,
            icon(icons::TAG),
            label,
            move |f| f.tag == a,
            count,
            move |f| f.tag = c.clone(),
        )
    };
    // tracker 清單在另外的資料裡，用「編號在不在這個 tracker 的清單裡」篩選。
    let by_tracker = move |host: String| {
        let name = host.clone();
        let ids = move || {
            store
                .labels
                .with(|l| l.trackers.get(&name).cloned().unwrap_or_default())
        };
        let (a, b, c) = (ids.clone(), ids.clone(), ids);
        let chosen = move |f: &TorrentFilter| f.id_set.is_some() && f.id_set == Some(a());
        item(
            store,
            icon(icons::TRACKER),
            host,
            chosen,
            move || b().len(),
            move |f| {
                f.id_set = Some(untrack(&c));
            },
        )
    };

    view! {
        <nav class="sidebar" aria-label="篩選">
            <h2>"狀態"</h2>
            {StatusFilter::ALL.map(|filter| {
                let (svg, tone) = look(filter);
                let svg = view! { <span class=format!("tone {tone}")>{icon(svg)}</span> };
                let chosen = move |f: &TorrentFilter| f.status == filter;
                item(store, svg, filter.label().into(), chosen, move || store.count(filter), move |f| f.status = filter)
            })}
            <h2>"分類"
                <button class="plain" title="新增分類" aria-label="新增分類" on:click=move |_| dialogs::new_category(store)>
                    {icon(icons::PLUS)}
                </button>
            </h2>
            {by_category("全部".into(), None)}
            {by_category("未分類".into(), Some(String::new()))}
            <For each=move || categories.get() key=|name| name.clone() let:name>
                <div class="side-row">
                    {by_category(name.clone(), Some(name.clone()))}
                    <button
                        class="plain" title="移除分類" aria-label=format!("移除分類「{name}」")
                        on:click=move |_| dialogs::remove_category(store, name.clone())
                    >{icon(icons::CLOSE)}</button>
                </div>
            </For>
            <h2>"標籤"
                <button class="plain" title="新增標籤" aria-label="新增標籤" on:click=move |_| dialogs::new_tag(store)>
                    {icon(icons::PLUS)}
                </button>
            </h2>
            {by_tag("全部".into(), None)}
            {by_tag("無標籤".into(), Some(String::new()))}
            <For each=move || tags.get() key=|name| name.clone() let:name>
                <div class="side-row">
                    {by_tag(name.clone(), Some(name.clone()))}
                    <button
                        class="plain" title="移除標籤" aria-label=format!("移除標籤「{name}」")
                        on:click=move |_| dialogs::remove_tag(store, name.clone())
                    >{icon(icons::CLOSE)}</button>
                </div>
            </For>
            <h2>"Tracker"</h2>
            {item(
                store, icon(icons::TRACKER), "全部".into(), |f| f.id_set.is_none(),
                move || store.torrents.with(|t| t.len()), |f| f.id_set = None,
            )}
            <For each=move || hosts.get() key=|host| host.clone() let:host>{by_tracker(host)}</For>
            <Show when=move || store.narrow.get()><h2>"主題"</h2><ThemePicker/></Show>
        </nav>
    }
}
