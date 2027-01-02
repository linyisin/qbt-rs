// qbt-rs 網頁 — 詳細面板：一般、Tracker、使用者、HTTP 來源、內容、速度
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use qbt_core::format::{format_count, format_duration, format_progress, format_size, format_speed, NO_DATA};
use qbt_core::model::pieces::piece_runs;
use qbt_core::model::{Column, DownloadPriority, FileColumn, FileEntry, FileSort, PeerInfo, StatusGroup, TrackerState};
use qbt_core::web_api::{self, TrackerRow};

use crate::api::{self, Failure};
use crate::dialogs;
use crate::icons::{self, icon};
use crate::store::{now, Row, Store, UNITS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    General,
    Trackers,
    Peers,
    Http,
    Content,
    Speed,
}

const TABS: [(Tab, &str, &str); 6] = [
    (Tab::General, "一般", icons::INFO),
    (Tab::Trackers, "Tracker", icons::TRACKER),
    (Tab::Peers, "使用者", icons::LAYERS),
    (Tab::Http, "HTTP 來源", icons::WIFI),
    (Tab::Content, "內容", icons::FOLDER),
    (Tab::Speed, "速度", icons::CHART),
];

impl Tab {
    /// 資料從哪裡來；速度圖用同步時已經有的。
    fn path(self) -> Option<&'static str> {
        match self {
            Tab::General => Some("torrents/properties"),
            Tab::Trackers => Some("torrents/trackers"),
            Tab::Peers => Some("sync/torrentPeers"),
            Tab::Http => Some("torrents/webseeds"),
            Tab::Content => Some("torrents/files"),
            Tab::Speed => None,
        }
    }
}

/// 收到的資料，和它是哪個 torrent、哪個分頁的。
type Answer = RwSignal<Option<(String, Tab, Value)>>;

#[component]
pub fn Details() -> impl IntoView {
    let store = expect_context::<Store>();
    let tab = RwSignal::new(Tab::General);
    let answer: Answer = RwSignal::new(None);
    let busy = StoredValue::new(None::<(String, Tab)>);
    Effect::new(move |_| {
        store.tick.track();
        let (Some(hash), tab) = (store.cursor.get(), tab.get()) else {
            return answer.set(None);
        };
        let Some(path) = tab.path() else { return };
        let asked = (hash.clone(), tab);
        // 上一次的還沒回來：同樣的不用再問。
        if busy.get_value().as_ref() == Some(&asked) {
            return;
        }
        busy.set_value(Some(asked.clone()));
        spawn_local(async move {
            let result = api::get(path, &[("hash", &hash)]).await;
            if busy.try_get_value().flatten() != Some(asked) {
                return;
            }
            busy.set_value(None);
            match result {
                Ok(value) => answer.set(Some((hash, tab, value))),
                Err(Failure::LoggedOut) => store.logged_out(),
                // 剛被移除、暫時連不上：下次同步就會更新。
                Err(_) => {}
            }
        });
    });
    // 換了 torrent 或分頁，舊的資料不能留著。
    let data = move |wanted: Tab| {
        Memo::new(move |_| {
            let hash = store.cursor.get()?;
            answer.with(|a| a.as_ref().filter(|(h, t, _)| *h == hash && *t == wanted).map(|(_, _, v)| v.clone()))
        })
    };
    let on_key = move |e: web_sys::KeyboardEvent| {
        let at = TABS.iter().position(|(t, ..)| *t == tab.get_untracked()).unwrap_or(0);
        let next = match e.key().as_str() {
            "ArrowRight" => (at + 1) % TABS.len(),
            "ArrowLeft" => (at + TABS.len() - 1) % TABS.len(),
            "Home" => 0,
            "End" => TABS.len() - 1,
            _ => return,
        };
        e.prevent_default();
        tab.set(TABS[next].0);
        if let Some(button) = document().get_element_by_id(&format!("tab-{next}")) {
            use wasm_bindgen::JsCast;
            let _ = button.unchecked_into::<web_sys::HtmlElement>().focus();
        }
    };
    let none = Memo::new(move |_| store.cursor.with(Option::is_none));
    view! {
        <section class="details" aria-label="詳細資料">
            <div class="tabs">
                <div role="tablist" on:keydown=on_key>
                    {TABS.iter().enumerate().map(|(i, (t, label, svg))| {
                        let chosen = move || tab.get() == *t;
                        view! {
                            <button
                                id=format!("tab-{i}") role="tab" aria-controls="tab-panel"
                                aria-selected=move || chosen().to_string()
                                tabindex=move || if chosen() { "0" } else { "-1" }
                                on:click=move |_| tab.set(*t)
                            >{icon(svg)}{*label}</button>
                        }
                    }).collect_view()}
                </div>
                <button
                    class="plain" title="關閉詳細資料" aria-label="關閉詳細資料"
                    on:click=move |_| store.details_open.set(false)
                >{icon(icons::CLOSE)}</button>
            </div>
            <div id="tab-panel" role="tabpanel" class="tab-panel">
                {move || match tab.get() {
                    Tab::Speed => view! { <Speed/> }.into_any(),
                    _ if none.get() => {
                        view! { <p class="empty">"選取一個 torrent 就能在這裡看到它的詳細資料"</p> }.into_any()
                    }
                    Tab::General => view! { <General data=data(Tab::General)/> }.into_any(),
                    Tab::Trackers => view! { <Trackers data=data(Tab::Trackers)/> }.into_any(),
                    Tab::Peers => view! { <Peers data=data(Tab::Peers)/> }.into_any(),
                    Tab::Http => view! { <Http data=data(Tab::Http)/> }.into_any(),
                    Tab::Content => view! { <Content data=data(Tab::Content)/> }.into_any(),
                }}
            </div>
        </section>
    }
}

type Data = Memo<Option<Value>>;

fn pair(label: &'static str, value: impl Fn() -> String + Send + Sync + 'static) -> impl IntoView {
    let value = Memo::new(move |_| value());
    view! { <div><dt>{label}</dt><dd title=value>{value}</dd></div> }
}

#[component]
fn General(data: Data) -> impl IntoView {
    let store = expect_context::<Store>();
    let row = Memo::new(move |_| store.current());
    let number = move |name: &'static str| data.with(|d| d.as_ref().and_then(|d| d[name].as_f64()));
    let text = move |name: &'static str| {
        let text = data.with(|d| d.as_ref().and_then(|d| d[name].as_str().map(str::to_string)));
        text.filter(|t| !t.is_empty()).unwrap_or_else(|| NO_DATA.into())
    };
    let positive = move |name| number(name).filter(|n| *n >= 0.0).map(|n| n as u64);
    // 和列表一樣的內容就用列表的欄位。
    let column = move |c: Column| {
        pair(c.title(), move || row.with(|t| t.as_ref().map(|t| c.display(t, UNITS))).unwrap_or_default())
    };
    let session = move |all: fn(&Row) -> u64, now: fn(&Row) -> u64| {
        row.with(|t| {
            t.as_ref()
                .map(|t| format!("{}（本次 {}）", format_size(Some(all(t)), UNITS), format_size(Some(now(t)), UNITS)))
        })
        .unwrap_or_default()
    };
    let rate = move |now: fn(&Row) -> u64, average: &'static str| {
        let now = row.with(|t| t.as_ref().map(now));
        format!("{}（平均 {}）", format_speed(now, UNITS), format_speed(positive(average), UNITS))
    };
    let tone = move || row.with(|t| t.as_ref().map_or("", |t| StatusGroup::of(t.state).name()));
    let progress = move || row.with(|t| t.as_ref().map_or(0.0, |t| t.progress));
    view! {
        <div class="progress-line">
            <span class="track" aria-hidden="true">
                <span class=move || format!("fill {}", tone()) style:width=move || format!("{}%", progress() * 100.0)></span>
            </span>
            <span class="number">{move || format_progress(progress())}</span>
        </div>
        <Pieces/>
        <h3>"傳輸"</h3>
        <dl>
            {column(Column::Status)}
            {column(Column::TimeElapsed)}
            {column(Column::Eta)}
            {pair("連線數", move || format_count(positive("nb_connections")))}
            {pair("已下載", move || session(|t| t.total_downloaded, |t| t.session_downloaded))}
            {pair("已上傳", move || session(|t| t.total_uploaded, |t| t.session_uploaded))}
            {pair("下載速率", move || rate(|t| t.download_rate, "dl_speed_avg"))}
            {pair("上傳速率", move || rate(|t| t.upload_rate, "up_speed_avg"))}
            {column(Column::Seeds)}
            {column(Column::Peers)}
            {column(Column::DlLimit)}
            {column(Column::UpLimit)}
            {pair("浪費", move || format_size(positive("total_wasted"), UNITS))}
            {column(Column::Ratio)}
            {column(Column::Popularity)}
            {column(Column::Availability)}
            {column(Column::Reannounce)}
            {column(Column::SeenCompleteDate)}
        </dl>
        <h3>"資訊"</h3>
        <dl>
            {column(Column::TotalSize)}
            {pair("分塊", move || match (positive("pieces_num"), positive("piece_size"), positive("pieces_have")) {
                (Some(count), Some(size), Some(have)) if count > 0 => {
                    format!("{count} × {}（已有 {have}）", format_size(Some(size), UNITS))
                }
                _ => NO_DATA.into(),
            })}
            {pair("建立者", move || text("created_by"))}
            {column(Column::AddDate)}
            {column(Column::SeedDate)}
            {column(Column::CreateDate)}
            {column(Column::Private)}
            {column(Column::Category)}
            {column(Column::Tags)}
        </dl>
        <dl class="wide">
            {column(Column::InfoHashV1)}
            {column(Column::InfoHashV2)}
            {column(Column::SavePath)}
            {pair("註解", move || text("comment"))}
        </dl>
    }
}

/// 分塊圖：哪些地方已經有了。有多的分塊時才重讀。
#[component]
fn Pieces() -> impl IntoView {
    const COLUMNS: usize = 400;
    let store = expect_context::<Store>();
    // （torrent, 每一塊有沒有）。
    let pieces = RwSignal::new((String::new(), Vec::<bool>::new()));
    let wanted = Memo::new(move |_| store.current().map(|t| (t.id.0.clone(), t.completed_size, t.has_metadata)));
    let (busy, last) = (StoredValue::new(false), StoredValue::new((String::new(), 0)));
    Effect::new(move |_| {
        // 跟著同步，但是內容沒變就不讀；上一次還沒回來也先不讀，下次同步再看。
        store.tick.track();
        let Some((hash, size, true)) = wanted.get() else { return };
        if busy.get_value() || last.with_value(|(h, s)| *h == hash && *s == size) {
            return;
        }
        busy.set_value(true);
        spawn_local(async move {
            let answer = api::get("torrents/pieceStates", &[("hash", &hash)]).await;
            if busy.try_set_value(false).is_some() {
                return;
            }
            if let Ok(Value::Array(states)) = answer {
                last.set_value((hash.clone(), size));
                pieces.set((hash, states.iter().map(|s| *s == 2).collect()));
            }
        });
    });
    let shown = move || {
        let hash = store.cursor.get()?;
        pieces.with(|(of, list)| (*of == hash && !list.is_empty()).then(|| list.clone()))
    };
    move || {
        shown().map(|list| {
            let have = list.iter().filter(|p| **p).count();
            let label = format!("分塊圖：{} 塊裡有 {have} 塊", list.len());
            let tone = store.current().map_or("", |t| StatusGroup::of(t.state).name());
            let class = format!("pieces {tone}");
            let parts = piece_runs(&list, COLUMNS).into_iter().filter(|(_, _, part)| *part > 0.0);
            view! {
                <svg class=class viewBox=format!("0 0 {COLUMNS} 1") preserveAspectRatio="none" role="img" aria-label=label>
                    {parts.map(|(x, width, part)| view! {
                        <rect x=x y="0" width=width height="1" fill-opacity=part></rect>
                    }).collect_view()}
                </svg>
            }
        })
    }
}

/// 一個清單：列用 `key` 辨識，更新時不重建，按鈕的焦點、展開的下拉選單才不會不見。
fn list<T: Clone + PartialEq + Send + Sync + 'static, V: IntoView + 'static>(
    heads: &'static [(&'static str, bool)],
    label: &'static str,
    rows: Memo<Option<Vec<(String, T)>>>,
    empty: &'static str,
    cells: impl Fn(String, Memo<Option<T>>) -> V + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let map = Memo::new(move |_| rows.with(|r| r.iter().flatten().cloned().collect::<HashMap<String, T>>()));
    let keys = Memo::new(move |_| rows.with(|r| r.iter().flatten().map(|(k, _)| k.clone()).collect::<Vec<_>>()));
    view! {
        <table>
            <caption class="hidden">{label}</caption>
            <thead><tr>{heads.iter().map(|(name, right)| view! { <th scope="col" class:right=*right>{*name}</th> }).collect_view()}</tr></thead>
            <tbody>
                <For each=move || keys.get() key=|k| k.clone() let:key>
                    <tr>{
                        let id = key.clone();
                        cells(key, Memo::new(move |_| map.with(|m| m.get(&id).cloned())))
                    }</tr>
                </For>
            </tbody>
        </table>
        {move || rows.with(|r| r.as_ref().is_some_and(Vec::is_empty)).then(|| view! { <p class="empty">{empty}</p> })}
    }
}

fn td<T: Send + Sync + 'static>(
    row: Memo<Option<T>>,
    right: bool,
    text: impl Fn(&T) -> String + Send + Sync + 'static,
) -> impl IntoView {
    let text = Memo::new(move |_| row.with(|r| r.as_ref().map(&text).unwrap_or_default()));
    view! { <td class:right=right class:number=right title=text>{text}</td> }
}

fn current_hash(store: Store) -> String {
    store.cursor.get_untracked().unwrap_or_default()
}

fn remove_button(label: &'static str, run: impl Fn() + 'static) -> impl IntoView {
    view! {
        <td><button class="plain" title=label aria-label=label on:click=move |_| run()>{icon(icons::CLOSE)}</button></td>
    }
}

#[component]
fn Trackers(data: Data) -> impl IntoView {
    let store = expect_context::<Store>();
    let rows = Memo::new(move |_| {
        let list = data.with(|d| d.as_ref().map(|d| web_api::trackers(d, now())))?;
        let key = |row: &TrackerRow| match row {
            TrackerRow::Source { name, .. } => name.clone(),
            TrackerRow::Tracker(t) => t.url.clone(),
        };
        Some(list.into_iter().map(|r| (key(&r), r)).collect::<Vec<_>>())
    });
    let tracker = |row: &TrackerRow, text: fn(&qbt_core::model::TrackerEntry) -> String| match row {
        TrackerRow::Tracker(t) => text(t),
        TrackerRow::Source { .. } => String::new(),
    };
    let count = |n: Option<u32>| format_count(n.map(u64::from));
    let cells = move |url: String, row: Memo<Option<TrackerRow>>| {
        let removable = row.with_untracked(|r| matches!(r, Some(TrackerRow::Tracker(_))));
        view! {
            {td(row, false, |r| match r {
                TrackerRow::Source { name, .. } => name.clone(),
                TrackerRow::Tracker(t) => t.url.clone(),
            })}
            {td(row, true, move |r| tracker(r, |t| (t.tier + 1).to_string()))}
            {td(row, false, |r| match r {
                TrackerRow::Source { enabled, .. } => if *enabled { "運作中" } else { "停用" }.to_string(),
                TrackerRow::Tracker(t) if t.updating => "更新中…".into(),
                TrackerRow::Tracker(t) => t.state.label().into(),
            })}
            {td(row, true, move |r| match r { TrackerRow::Tracker(t) => count(t.num_seeds), _ => String::new() })}
            {td(row, true, move |r| match r { TrackerRow::Tracker(t) => count(t.num_leeches), _ => String::new() })}
            {td(row, true, move |r| match r { TrackerRow::Tracker(t) => count(t.num_downloaded), _ => String::new() })}
            {td(row, true, move |r| tracker(r, |t| match (t.state, t.next_announce_secs) {
                (TrackerState::NotContacted, _) | (_, None) => NO_DATA.into(),
                (_, Some(secs)) => format_duration(secs),
            }))}
            {td(row, false, |r| match r {
                TrackerRow::Source { message, .. } => message.clone(),
                TrackerRow::Tracker(t) => t.message.clone(),
            })}
            {if removable {
                remove_button("移除這個 tracker", move || {
                    store.run("torrents/removeTrackers", vec![("hash", current_hash(store)), ("urls", url.clone())]);
                }).into_any()
            } else {
                view! { <td></td> }.into_any()
            }}
        }
    };
    const HEADS: &[(&str, bool)] = &[
        ("網址", false),
        ("層級", true),
        ("狀態", false),
        ("種子", true),
        ("下載者", true),
        ("已下載次數", true),
        ("下次宣告", true),
        ("訊息", false),
        ("", false),
    ];
    view! {
        <button on:click=move |_| dialogs::add_lines(
            store, "新增 tracker", "網址，一行一個", "空白行分隔層級", "torrents/addTrackers",
            ("hash", current_hash(store), "urls", "\n"),
        )>"新增 tracker…"</button>
        {list(HEADS, "Tracker", rows, "", cells)}
    }
}

#[component]
fn Peers(data: Data) -> impl IntoView {
    let store = expect_context::<Store>();
    let rows = Memo::new(move |_| {
        data.with(|d| {
            let d = d.as_ref()?;
            let peers = d["peers"].as_object().into_iter().flatten();
            let peers =
                peers.filter_map(|(address, fields)| Some((address.clone(), web_api::peer(fields.as_object()?))));
            Some(peers.collect::<Vec<_>>())
        })
    });
    let cells = move |address: String, row: Memo<Option<PeerInfo>>| {
        view! {
            {td(row, false, |p| p.country.clone())}
            {td(row, false, |p| p.address())}
            {td(row, false, |p| p.connection.clone())}
            {td(row, false, |p| p.flags.clone())}
            {td(row, false, |p| p.client.clone())}
            {td(row, true, |p| format_progress(p.progress.unwrap_or(0.0)))}
            {td(row, true, |p| format_speed(Some(p.download_rate), UNITS))}
            {td(row, true, |p| format_speed(Some(p.upload_rate), UNITS))}
            {td(row, true, |p| format_size(Some(p.total_downloaded), UNITS))}
            {td(row, true, |p| format_size(Some(p.total_uploaded), UNITS))}
            {remove_button("永久封鎖這個使用者", move || {
                let address = address.clone();
                let run = Callback::new(move |_| store.run("transfer/banPeers", vec![("peers", address.clone())]));
                store.dialog.set(Some(dialogs::Dialog::Confirm {
                    title: "封鎖使用者", text: "要永久封鎖這個 IP 位址嗎？".into(), button: "封鎖", check: None, run,
                }));
            })}
        }
    };
    const HEADS: &[(&str, bool)] = &[
        ("國家", false),
        ("位址", false),
        ("連線", false),
        ("旗標", false),
        ("用戶端", false),
        ("進度", true),
        ("下載速率", true),
        ("上傳速率", true),
        ("已下載", true),
        ("已上傳", true),
        ("", false),
    ];
    view! {
        <button on:click=move |_| dialogs::add_lines(
            store, "新增使用者", "IP:連接埠，一行一個", "例如 192.0.2.1:6881 或 [2001:db8::1]:6881", "torrents/addPeers",
            ("hashes", current_hash(store), "peers", "|"),
        )>"新增使用者…"</button>
        {list(HEADS, "使用者", rows, "目前沒有連線中的使用者", cells)}
    }
}

#[component]
fn Http(data: Data) -> impl IntoView {
    let store = expect_context::<Store>();
    let rows = Memo::new(move |_| {
        data.with(|d| {
            let urls = d.as_ref()?.as_array()?.iter().filter_map(|s| s["url"].as_str().map(str::to_string));
            Some(urls.map(|u| (u.clone(), u)).collect::<Vec<_>>())
        })
    });
    let cells = move |url: String, row: Memo<Option<String>>| {
        view! {
            {td(row, false, String::clone)}
            {remove_button("移除這個 HTTP 來源", move || {
                // API 用 | 分隔，網址裡的要先編碼。
                let params = vec![("hash", current_hash(store)), ("urls", url.replace('|', "%7C"))];
                store.run("torrents/removeWebSeeds", params);
            })}
        }
    };
    view! {
        <button on:click=move |_| dialogs::add_lines(
            store, "新增 HTTP 來源", "網址，一行一個", "", "torrents/addWebSeeds",
            ("hash", current_hash(store), "urls", "|"),
        )>"新增 HTTP 來源…"</button>
        {list(&[("網址", false), ("", false)], "HTTP 來源", rows, "這個 torrent 沒有 HTTP 來源（web seed）", cells)}
    }
}

#[component]
fn Content(data: Data) -> impl IntoView {
    let store = expect_context::<Store>();
    let sort = RwSignal::new(FileSort::default());
    let rows = Memo::new(move |_| {
        let mut files = data.with(|d| d.as_ref().map(web_api::files))?;
        sort.get().sort(&mut files);
        Some(files.into_iter().map(|f| (f.index.to_string(), f)).collect::<Vec<_>>())
    });
    let cells = move |index: String, row: Memo<Option<FileEntry>>| {
        let priority = Memo::new(move |_| row.with(|f| f.as_ref().map(|f| web_api::priority_code(f.priority))));
        let name = row.with_untracked(|f| f.as_ref().map(|f| f.path.clone()).unwrap_or_default());
        let change = move |e| {
            let params =
                vec![("hash", current_hash(store)), ("id", index.clone()), ("priority", dialogs::selected_value(&e))];
            store.run("torrents/filePrio", params);
        };
        view! {
            {td(row, false, |f| f.path.clone())}
            {td(row, true, |f| format_size(Some(f.size), UNITS))}
            {td(row, true, |f| format_progress(f.progress))}
            <td>
                <select
                    aria-label=format!("{name}的下載優先度") on:change=change
                    prop:value=move || priority.get().unwrap_or(1).to_string()
                >
                    {DownloadPriority::SELECTABLE.map(|p| {
                        let code = web_api::priority_code(p);
                        view! {
                            <option value=code.to_string() selected=move || priority.get() == Some(code)>{p.label()}</option>
                        }
                    })}
                </select>
            </td>
            {td(row, true, |f| format_size(Some(f.remaining), UNITS))}
        }
    };
    let choice = |c: FileColumn| view! { <option value=format!("{c:?}")>{c.title()}</option> };
    view! {
        <label class="inline">"排序"
            <select on:change=move |e| {
                let name = dialogs::selected_value(&e);
                if let Some(column) = FileColumn::ALL.into_iter().find(|c| format!("{c:?}") == name) {
                    sort.set(FileSort { column, ..sort.get_untracked() });
                }
            }>{FileColumn::ALL.into_iter().filter(|c| *c != FileColumn::Availability).map(choice).collect_view()}</select>
            <button
                class="tool" title="反過來排" aria-label="反過來排"
                aria-pressed=move || sort.get().descending.to_string()
                on:click=move |_| sort.update(|s| s.descending = !s.descending)
            >{move || icon(if sort.get().descending { icons::CHEVRON_DOWN } else { icons::CHEVRON_UP })}</button>
        </label>
        {list(
            &[("名稱", false), ("大小", true), ("進度", true), ("下載優先度", false), ("剩餘", true)],
            "檔案", rows, "還沒有檔案清單（正在下載 metadata）", cells,
        )}
    }
}

/// 速度圖：全部 torrent 合計，最近幾分鐘。兩條線除了顏色，線型也不同。
#[component]
fn Speed() -> impl IntoView {
    let store = expect_context::<Store>();
    let most = move || store.history.with(|h| h.iter().map(|(d, u)| *d.max(u)).max().unwrap_or(0)).max(1024);
    let line = move |of: fn(&(u64, u64)) -> u64| {
        let top = most() as f64 * 1.1;
        store.history.with(|h| {
            let from = 200 - h.len().min(200);
            let points = h.iter().skip(h.len().saturating_sub(200)).enumerate();
            points
                .map(|(i, p)| format!("{},{:.2}", from + i, 100.0 - of(p) as f64 / top * 100.0))
                .collect::<Vec<_>>()
                .join(" ")
        })
    };
    let now = move |of: fn(&(u64, u64)) -> u64| store.history.with(|h| format_speed(h.back().map(of), UNITS));
    let summary = move || format!("速度圖：現在下載 {}，上傳 {}", now(|p| p.0), now(|p| p.1));
    view! {
        <p class="legend">
            <span class="tone downloading">{icon(icons::ARROW_DOWN)}"下載（實線） "<span class="number">{move || now(|p| p.0)}</span></span>
            <span class="tone seeding">{icon(icons::ARROW_UP)}"上傳（虛線） "<span class="number">{move || now(|p| p.1)}</span></span>
            <span>"最高 "<span class="number">{move || format_speed(Some(most()), UNITS)}</span>"，最近 5 分鐘"</span>
        </p>
        <svg class="chart" viewBox="0 0 199 100" preserveAspectRatio="none" role="img" aria-label=summary>
            <polyline class="downloading" points=move || line(|p| p.0)/>
            <polyline class="seeding" stroke-dasharray="4 3" points=move || line(|p| p.1)/>
        </svg>
    }
}
