// qbt-rs 網頁 — 搜尋
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 搜尋在執行 qbt-rs 的那台電腦上進行，和桌面的搜尋分頁是同一份。篩選與排序的規則在 core，和桌面相同。

use gloo_timers::future::TimeoutFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use qbt_core::format::{format_count, format_size, format_timestamp};
use qbt_core::model::search::{visible, JobFilter, SearchColumn, SearchResult};
use qbt_core::web_api;

use crate::api;
use crate::dialogs::{self, Dialog};
use crate::forms::{explain, heading, hint, is_web_link, show_modal, tab_key, Problem};
use crate::icons::{self, icon};
use crate::store::{Store, UNITS};

#[derive(Clone, Debug, PartialEq)]
struct Job {
    id: u64,
    pattern: String,
    running: bool,
    message: String,
    total: u64,
}

#[derive(Clone, Debug, PartialEq)]
struct Source {
    id: String,
    name: String,
    kind: String,
    enabled: bool,
    built_in: bool,
    categories: Vec<(String, String)>,
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

fn list<T>(value: Value, one: impl Fn(&Value) -> T) -> Vec<T> {
    value.as_array().into_iter().flatten().map(one).collect()
}

fn job(v: &Value) -> Job {
    Job {
        id: v["id"].as_u64().unwrap_or(0),
        pattern: text(v, "pattern"),
        running: v["status"] == "Running",
        message: text(v, "message"),
        total: v["total"].as_u64().unwrap_or(0),
    }
}

fn source(v: &Value) -> Source {
    Source {
        id: text(v, "name"),
        name: text(v, "fullName"),
        kind: text(v, "kind"),
        enabled: v["enabled"] == true,
        built_in: v["builtIn"] == true,
        categories: list(v["supportedCategories"].clone(), |c| (text(c, "id"), text(c, "name"))),
    }
}

async fn load_sources(store: Store, to: RwSignal<Vec<Source>>) {
    match api::get("search/plugins", &[]).await {
        Ok(value) => drop(to.try_set(list(value, source))),
        Err(failure) => store.fail(failure),
    }
}

const COLUMNS: [(SearchColumn, &str, bool); 6] = [
    (SearchColumn::Name, "名稱", false),
    (SearchColumn::Size, "大小", true),
    (SearchColumn::Seeders, "種子", true),
    (SearchColumn::Leechers, "下載者", true),
    (SearchColumn::Engine, "來源", false),
    (SearchColumn::Published, "發布時間", true),
];
/// 窄的畫面只留最重要的，下載按鈕才看得到。
fn on_narrow(column: SearchColumn) -> bool {
    matches!(column, SearchColumn::Name | SearchColumn::Size | SearchColumn::Seeders)
}

/// 一次畫幾筆；再多用「顯示更多」。
const PAGE: usize = 200;

#[component]
pub fn Search() -> impl IntoView {
    let store = expect_context::<Store>();
    let sources = RwSignal::new(Vec::<Source>::new());
    let jobs = RwSignal::new(Vec::<Job>::new());
    let current = RwSignal::new(None::<u64>);
    // 目前那個搜尋的結果，和它是哪一個的。
    let results = RwSignal::new((0u64, Vec::<SearchResult>::new()));
    let (query, category, plugins) =
        (RwSignal::new(String::new()), RwSignal::new("all".to_string()), RwSignal::new("enabled".to_string()));
    let filter = RwSignal::new(JobFilter::default());
    let sort = RwSignal::new((SearchColumn::Seeders, true));
    let shown = RwSignal::new(PAGE);
    let busy = RwSignal::new(false);

    // 來源的對話框關掉後重讀。
    Effect::new(move |_| {
        if store.dialog.with(Option::is_none) {
            spawn_local(load_sources(store, sources));
        }
    });
    let update = move || async move {
        let Ok(value) = api::get("search/status", &[]).await else { return };
        let new = list(value, job);
        if jobs.try_with_untracked(|old| *old != new) == Some(true) {
            jobs.set(new);
        }
        let Some(Some(now)) = jobs.try_with_untracked(|jobs| {
            let wanted = current.get_untracked();
            jobs.iter().find(|j| Some(j.id) == wanted).or(jobs.last()).cloned()
        }) else {
            return;
        };
        if current.get_untracked() != Some(now.id) {
            current.set(Some(now.id));
            shown.set(PAGE);
        }
        // 結果只會增加：只拿新的。
        let have = results.with_untracked(|(id, list)| if *id == now.id { list.len() } else { 0 });
        if have as u64 == now.total && results.with_untracked(|(id, _)| *id == now.id) {
            return;
        }
        let (id, offset) = (now.id.to_string(), have.to_string());
        let Ok(value) = api::get("search/results", &[("id", &id), ("offset", &offset)]).await else { return };
        let new = value["results"].as_array().into_iter().flatten().filter_map(Value::as_object);
        let new: Vec<SearchResult> = new.map(web_api::search_result).collect();
        results.try_update(|(id, list)| {
            if *id != now.id {
                (*id, *list) = (now.id, Vec::new());
            }
            if list.len() == have {
                list.extend(new);
            }
        });
    };
    spawn_local(async move {
        while !jobs.is_disposed() {
            if !document().hidden() {
                update().await;
            }
            // 沒有在搜的也要看：桌面可能開了新的。
            let running = jobs.try_with_untracked(|j| j.iter().any(|j| j.running)).unwrap_or(false);
            TimeoutFuture::new(if running { 1000 } else { 4000 }).await;
        }
    });
    let choose = move |id: u64| {
        current.set(Some(id));
        shown.set(PAGE);
        spawn_local(update());
    };
    let start = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            let (pattern, category, plugins) =
                (query.get_untracked(), category.get_untracked(), plugins.get_untracked());
            let params = [("pattern", pattern.as_str()), ("category", &category), ("plugins", &plugins)];
            match api::post("search/start", &params).await {
                Ok(answer) => {
                    store.error.set(None);
                    let id = serde_json::from_str::<Value>(&answer).ok().and_then(|v| v["id"].as_u64());
                    if id.is_some() && !current.is_disposed() {
                        current.set(id);
                        shown.set(PAGE);
                        update().await;
                    }
                }
                Err(failure) => store.fail(failure),
            }
            busy.try_set(false);
        });
    };
    let end = move |path: &'static str, id: u64| {
        spawn_local(async move {
            if let Err(failure) = api::post(path, &[("id", &id.to_string())]).await {
                store.fail(failure);
            }
            update().await;
        });
    };
    let job_now = Memo::new(move |_| {
        let id = current.get();
        jobs.with(|jobs| jobs.iter().find(|j| Some(j.id) == id).cloned())
    });
    let rows = Memo::new(move |_| {
        let Some(job) = job_now.get() else { return Vec::new() };
        results.with(|(id, list)| {
            if *id != job.id {
                return Vec::new();
            }
            filter.with(|f| visible(list, &job.pattern, f, sort.get())).iter().map(|i| list[*i].clone()).collect()
        })
    });
    // 選到的來源支援的分類。
    let categories = Memo::new(move |_| {
        let wanted = plugins.get();
        let mut all: Vec<(String, String)> = sources.with(|s| {
            let used = s.iter().filter(|s| wanted == "all" || (wanted == "enabled" && s.enabled) || wanted == s.id);
            used.flat_map(|s| s.categories.clone()).filter(|(id, _)| id != "all").collect()
        });
        all.sort_by(|a, b| a.1.cmp(&b.1));
        all.dedup();
        all
    });
    let download = move |r: &SearchResult| {
        if r.file_url.to_ascii_lowercase().starts_with("magnet:") {
            return dialogs::add_link(store, r.file_url.clone());
        }
        let params = vec![("torrentUrl", r.file_url.clone()), ("pluginName", r.source.clone())];
        store.notice.set(format!("正在下載「{}」", r.name));
        store.run("search/downloadTorrent", params);
    };
    let row = move |r: SearchResult| {
        let size = u64::try_from(r.size).ok();
        let count = |n: i64| format_count(u64::try_from(n).ok());
        let page = is_web_link(&r.desc_link).then(|| r.desc_link.clone());
        let (name, title, label) = (r.name.clone(), r.name.clone(), format!("下載「{}」", r.name));
        view! {
            <tr>
                <td title=title>{match page {
                    Some(href) => view! {
                        <a href=href target="_blank" rel="noopener noreferrer">{name}</a>
                    }.into_any(),
                    None => name.into_any(),
                }}</td>
                <td class="right number">{format_size(size, UNITS)}</td>
                <td class="right number">{count(r.seeders)}</td>
                <td class="right number wide-only">{count(r.leechers)}</td>
                <td class="wide-only">{r.engine.clone()}</td>
                <td class="right number wide-only">{format_timestamp(r.pub_date)}</td>
                <td><button class="plain" title="下載" aria-label=label on:click=move |_| download(&r)>{icon(icons::ARROW_DOWN)}</button></td>
            </tr>
        }
    };
    let keys = move |e: web_sys::KeyboardEvent| {
        let ids: Vec<u64> = jobs.with_untracked(|j| j.iter().map(|j| j.id).collect());
        let at = ids.iter().position(|id| Some(*id) == current.get_untracked()).unwrap_or(0);
        if let Some(next) = (!ids.is_empty()).then(|| tab_key(&e, at, ids.len(), "job")).flatten() {
            choose(ids[next]);
        }
    };
    view! {
        <section class="page" aria-label="搜尋">
            <form class="actions" role="search" on:submit=start>
                <label class="grow"><span class="hidden">"要搜尋的關鍵字"</span>
                    <input
                        type="search" required placeholder="搜尋 torrent…" prop:value=query
                        on:input=move |e| query.set(event_target_value(&e))
                    />
                </label>
                <select aria-label="分類" on:change=move |e| category.set(event_target_value(&e))>
                    <option value="all">"所有分類"</option>
                    {move || categories.get().into_iter().map(|(id, name)| {
                        let chosen = category.get_untracked() == id;
                        view! { <option value=id selected=chosen>{name}</option> }
                    }).collect_view()}
                </select>
                <select aria-label="搜尋來源" on:change=move |e| {
                    plugins.set(event_target_value(&e));
                    category.set("all".into());
                }>
                    <option value="enabled">"只用啟用的來源"</option>
                    <option value="all">"全部來源"</option>
                    {move || sources.get().into_iter().map(|s| view! { <option value=s.id>{s.name}</option> }).collect_view()}
                </select>
                <button class="primary" type="submit" aria-busy=move || busy.get().to_string()>
                    {icon(icons::SEARCH)}"搜尋"
                </button>
                <button type="button" on:click=move |_| store.dialog.set(Some(Dialog::SearchSources))>"搜尋來源…"</button>
            </form>
            <Show
                when=move || !jobs.with(Vec::is_empty)
                fallback=|| view! { <p class="empty">"輸入關鍵字開始搜尋。可以在「搜尋來源…」加入 Jackett 或 Prowlarr"</p> }
            >
                <div class="tabs" >
                    <div role="tablist" aria-label="每次搜尋" on:keydown=keys>
                        {move || jobs.get().into_iter().enumerate().map(|(i, j)| {
                            let chosen = move || current.get() == Some(j.id);
                            view! {
                                <button
                                    id=format!("job-{i}") role="tab" aria-controls="search-results"
                                    aria-selected=move || chosen().to_string()
                                    tabindex=move || if chosen() { "0" } else { "-1" }
                                    on:click=move |_| choose(j.id)
                                >{j.pattern}" ("{j.total}")"</button>
                            }
                        }).collect_view()}
                    </div>
                </div>
                <div id="search-results" role="tabpanel" class="tab-panel">
                    {move || job_now.get().map(|j| view! {
                        <div class="actions">
                            <span role="status">{j.message}"，顯示 "{move || rows.with(Vec::len)}" 筆"</span>
                            {j.running.then(|| view! {
                                <button on:click=move |_| end("search/stop", j.id)>"停止"</button>
                            })}
                            <button on:click=move |_| end("search/delete", j.id)>{icon(icons::CLOSE)}"關閉這次搜尋"</button>
                        </div>
                    })}
                    <div class="actions">
                        <label class="check">
                            <input
                                type="checkbox" prop:checked=move || filter.with(|f| f.names_only)
                                on:change=move |e| filter.update(|f| f.names_only = event_target_checked(&e))
                            />"只看名稱符合的"
                        </label>
                        <label class="inline">"種子至少"
                            <input
                                class="short" type="number" inputmode="numeric" min="0"
                                on:input=move |e| filter.update(|f| f.min_seeds = event_target_value(&e))
                            />
                        </label>
                        <label class="inline">"大小（MiB）從"
                            <input
                                class="short" type="number" inputmode="decimal" min="0"
                                on:input=move |e| filter.update(|f| f.min_size = event_target_value(&e))
                            />
                        </label>
                        <label class="inline">"到"
                            <input
                                class="short" type="number" inputmode="decimal" min="0"
                                on:input=move |e| filter.update(|f| f.max_size = event_target_value(&e))
                            />
                        </label>
                    </div>
                    <div class="table-box"><table>
                        <caption class="hidden">"搜尋結果"</caption>
                        <thead><tr>
                            {COLUMNS.map(|(column, label, right)| {
                                let sorted = move || Some(sort.get()).filter(|s| s.0 == column).map(|s| s.1);
                                view! {
                                    <th scope="col" class:right=right class:wide-only=!on_narrow(column) aria-sort=move || match sorted() {
                                        None => "none",
                                        Some(false) => "ascending",
                                        Some(true) => "descending",
                                    }>
                                        <button class="plain" on:click=move |_| sort.update(|s| {
                                            // 數字欄位先由大到小。
                                            *s = if s.0 == column { (column, !s.1) } else { (column, right) };
                                        })>
                                            {label}
                                            {move || sorted().map(|down| {
                                                icon(if down { icons::CHEVRON_DOWN } else { icons::CHEVRON_UP })
                                            })}
                                        </button>
                                    </th>
                                }
                            })}
                            <th scope="col"><span class="hidden">"下載"</span></th>
                        </tr></thead>
                        <tbody>{move || rows.with(|r| r.iter().take(shown.get()).cloned().map(row).collect_view())}</tbody>
                    </table></div>
                    {move || (rows.with(Vec::len) > shown.get()).then(|| view! {
                        <button on:click=move |_| shown.update(|n| *n += PAGE)>"顯示更多"</button>
                    })}
                </div>
            </Show>
        </section>
    }
}

/// 搜尋來源：啟用、移除、加入。
#[component]
pub fn Sources() -> impl IntoView {
    let store = expect_context::<Store>();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    let sources = RwSignal::new(Vec::<Source>::new());
    spawn_local(load_sources(store, sources));
    let (name, url, key, definition) = (
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
        RwSignal::new(String::new()),
    );
    let (error, done, busy) = (RwSignal::new(String::new()), RwSignal::new(String::new()), RwSignal::new(false));
    let run = move |path: &'static str, params: Vec<(&'static str, String)>, clear: &'static [usize]| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        done.set(String::new());
        spawn_local(async move {
            let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
            let result = api::post(path, &params).await;
            if busy.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(text) => {
                    done.set(text);
                    for i in clear {
                        [name, url, key, definition][*i].set(String::new());
                    }
                }
                Err(failure) => error.set(explain(store, failure)),
            }
            load_sources(store, sources).await;
        });
    };
    let row = move |s: Source| {
        let (a, b, c) = (s.id.clone(), s.id.clone(), s.id.clone());
        view! {
            <tr>
                <td><label class="check">
                    <input
                        type="checkbox" prop:checked=s.enabled on:change=move |e| {
                            let on = event_target_checked(&e).to_string();
                            run("search/enablePlugin", vec![("names", a.clone()), ("enable", on)], &[]);
                        }
                    />{s.name.clone()}
                </label></td>
                <td>{s.kind}</td>
                <td><button
                    type="button" aria-label=format!("測試「{}」", s.name)
                    on:click=move |_| run("search/testPlugin", vec![("name", b.clone())], &[])
                >"測試"</button></td>
                <td>{(!s.built_in).then(|| view! {
                    <button
                        type="button" class="plain" title="移除" aria-label=format!("移除「{}」", s.name)
                        on:click=move |_| run("search/uninstallPlugin", vec![("names", c.clone())], &[])
                    >{icon(icons::CLOSE)}</button>
                })}</td>
            </tr>
        }
    };
    let field = |label: &'static str, kind: &'static str, value: RwSignal<String>| {
        view! {
            <label>{label}
                <input
                    type=kind autocomplete="off" prop:value=value on:input=move |e| value.set(event_target_value(&e))
                />
            </label>
        }
    };
    view! {
        <dialog node_ref=dialog class="wide" aria-label="搜尋來源" on:close=move |_| store.dialog.set(None)>
            <form on:submit=move |e| { e.prevent_default(); store.dialog.set(None); }>
                <h2>"搜尋來源"</h2>
                <div class="scroll">
                    <div class="table-box"><table>
                        <caption class="hidden">"搜尋來源"</caption>
                        <thead><tr>
                            <th scope="col">"啟用"</th><th scope="col">"種類"</th>
                            <th scope="col"><span class="hidden">"測試"</span></th>
                            <th scope="col"><span class="hidden">"移除"</span></th>
                        </tr></thead>
                        <tbody>{move || sources.get().into_iter().map(row).collect_view()}</tbody>
                    </table></div>
                    {heading("加入 Torznab 伺服器（Jackett、Prowlarr）")}
                    {field("名稱（可以留空）", "text", name)}
                    {field("網址", "url", url)}
                    {field("API 金鑰", "password", key)}
                    <button type="button" class="start" disabled=move || url.with(|u| u.trim().is_empty()) on:click=move |_| {
                        let text = |s: RwSignal<String>| s.get_untracked();
                        let params = vec![("name", text(name)), ("url", text(url)), ("apiKey", text(key))];
                        run("search/addTorznab", params, &[0, 1, 2]);
                    }>{icon(icons::PLUS)}"加入"</button>
                    {heading("匯入設定檔")}
                    {field("設定檔的網址（.json）", "url", definition)}
                    <button
                        type="button" class="start" disabled=move || definition.with(|d| d.trim().is_empty())
                        on:click=move |_| run("search/installPlugin", vec![("sources", definition.get_untracked())], &[3])
                    >{icon(icons::PLUS)}"匯入"</button>
                    {hint("設定檔只有資料，不會執行程式。")}
                </div>
                <p role="status">{move || if busy.get() { "請稍候…".to_string() } else { done.get() }}</p>
                <Problem error/>
                <footer><button class="primary" type="submit">"關閉"</button></footer>
            </form>
        </dialog>
    }
}
