// qbt-rs 網頁 — RSS 閱讀器與自動下載規則
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 版面同傳輸頁：左邊是訂閱，右上是文章，右下是文章的內容。同桌面：換到別篇時把前一篇標成已讀。文章的 HTML 只取文字。

use gloo_timers::future::TimeoutFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{json, Value};

use qbt_core::format::format_timestamp;
use qbt_core::html::to_text;
use qbt_core::web_api::Object;

use crate::api;
use crate::dialogs::{self, Dialog};
use crate::forms::{explain, hint, is_web_link, path_input, show_modal, Fields, Problem};
use crate::icons::{self, icon};
use crate::store::Store;

const SEPARATOR: char = '\\';
/// 多久重讀一次（毫秒）。
const INTERVAL: u32 = 5000;

#[derive(Clone, Debug, PartialEq)]
struct Article {
    /// 所在 feed 的路徑。
    feed: String,
    id: String,
    title: String,
    author: String,
    description: String,
    link: String,
    torrent: String,
    /// Unix 秒。
    date: Option<i64>,
    read: bool,
}

/// 樹的一列。
#[derive(Clone, Debug, PartialEq)]
struct Node {
    path: String,
    name: String,
    depth: usize,
    /// 資料夾沒有網址。
    url: Option<String>,
    interval: u64,
    loading: bool,
    error: String,
}

fn text(value: &Value, name: &str) -> String {
    value[name].as_str().unwrap_or_default().to_string()
}

fn walk(folder: &Object, path: &str, depth: usize, nodes: &mut Vec<Node>, articles: &mut Vec<Article>) {
    for (name, value) in folder {
        let path = if path.is_empty() { name.clone() } else { format!("{path}{SEPARATOR}{name}") };
        let url = value["url"].as_str().map(str::to_string);
        let is_feed = url.is_some();
        nodes.push(Node {
            path: path.clone(),
            name: name.clone(),
            depth,
            url,
            interval: value["refreshInterval"].as_u64().unwrap_or(0),
            loading: is_feed && value["isLoading"] == true,
            error: if is_feed { text(value, "error") } else { String::new() },
        });
        if !is_feed {
            if let Some(inside) = value.as_object() {
                walk(inside, &path, depth + 1, nodes, articles);
            }
            continue;
        }
        for a in value["articles"].as_array().into_iter().flatten() {
            let date = js_sys::Date::parse(a["date"].as_str().unwrap_or_default());
            articles.push(Article {
                feed: path.clone(),
                id: text(a, "id"),
                title: text(a, "title"),
                author: text(a, "author"),
                description: text(a, "description"),
                link: text(a, "link"),
                torrent: text(a, "torrentURL"),
                date: date.is_finite().then_some((date / 1000.0) as i64),
                read: a["isRead"] == true,
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Chosen {
    All,
    Unread,
    Item(String),
}

fn inside(path: &str, folder: &str) -> bool {
    path == folder || path.strip_prefix(folder).is_some_and(|rest| rest.starts_with(SEPARATOR))
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}{SEPARATOR}{name}")
    }
}

fn parent(path: &str) -> &str {
    path.rsplit_once(SEPARATOR).map_or("", |(folder, _)| folder)
}

#[component]
pub fn Rss() -> impl IntoView {
    let store = expect_context::<Store>();
    let nodes = RwSignal::new(Vec::<Node>::new());
    let articles = RwSignal::new(Vec::<Article>::new());
    let loaded = RwSignal::new(false);
    let chosen = RwSignal::new(Chosen::Unread);
    let filter = RwSignal::new(String::new());
    // 正在看的：（feed 的路徑, 文章的識別碼）。
    let current = RwSignal::new(None::<(String, String)>);

    let load = move || async move {
        match api::get("rss/items", &[("withData", "true")]).await {
            Ok(Value::Object(all)) => {
                let (mut new_nodes, mut new_articles) = (Vec::new(), Vec::new());
                walk(&all, "", 0, &mut new_nodes, &mut new_articles);
                new_articles.sort_by_key(|a| std::cmp::Reverse(a.date));
                if nodes.try_with_untracked(|old| *old != new_nodes) == Some(true) {
                    nodes.set(new_nodes);
                }
                if articles.try_with_untracked(|old| *old != new_articles) == Some(true) {
                    articles.set(new_articles);
                }
                loaded.try_set(true);
            }
            Ok(_) => {}
            Err(api::Failure::LoggedOut) => store.logged_out(),
            // 暫時連不上：訊息列已經說了。
            Err(_) => {}
        }
    };
    spawn_local(async move {
        while !nodes.is_disposed() {
            if !document().hidden() {
                load().await;
            }
            TimeoutFuture::new(INTERVAL).await;
        }
    });
    let run = move |path: &'static str, params: Vec<(&'static str, String)>| {
        spawn_local(async move {
            let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
            match api::post(path, &params).await {
                Ok(_) => store.error.set(None),
                Err(failure) => store.fail(failure),
            }
            load().await;
        });
    };
    let leave = move || {
        if let Some((feed, id)) = current.get_untracked() {
            let unread = articles.with_untracked(|l| l.iter().any(|a| a.feed == feed && a.id == id && !a.read));
            if unread {
                articles.update(|l| {
                    for a in l.iter_mut().filter(|a| a.feed == feed && a.id == id) {
                        a.read = true;
                    }
                });
                run("rss/markAsRead", vec![("itemPath", feed), ("articleId", id)]);
            }
        }
    };
    let open = move |feed: String, id: String| {
        let wanted = Some((feed, id));
        if current.get_untracked() != wanted {
            leave();
            current.set(wanted);
        }
    };
    let choose = move |what: Chosen| {
        if chosen.get_untracked() != what {
            leave();
            current.set(None);
            chosen.set(what);
        }
        if store.narrow.get_untracked() {
            store.sidebar_open.set(false);
        }
    };
    let shown = Memo::new(move |_| {
        let (chosen, words) = (chosen.get(), filter.get().to_lowercase());
        let reading = current.get();
        articles.with(|list| {
            let wanted = |a: &&Article| {
                // 正在看的留著，不要看到一半消失。
                let open = reading.as_ref().is_some_and(|(feed, id)| *feed == a.feed && *id == a.id);
                let here = match &chosen {
                    Chosen::All => true,
                    Chosen::Unread => !a.read || open,
                    Chosen::Item(path) => inside(&a.feed, path),
                };
                here && (words.is_empty() || a.title.to_lowercase().contains(&words))
            };
            list.iter().filter(wanted).cloned().collect::<Vec<_>>()
        })
    });
    let unread = move |path: Option<String>| {
        articles
            .with(|l| l.iter().filter(|a| !a.read && path.as_ref().is_none_or(|path| inside(&a.feed, path))).count())
    };
    let article = Memo::new(move |_| {
        let (feed, id) = current.get()?;
        articles.with(|l| l.iter().find(|a| a.feed == feed && a.id == id).cloned())
    });
    let selected = move || match chosen.get() {
        Chosen::Item(path) => nodes.with(|n| n.iter().find(|n| n.path == path).cloned()),
        _ => None,
    };
    // 新的放在選到的資料夾裡；選到 feed 就放在同一層。
    let folder = move || {
        untrack(selected)
            .map(|n| if n.url.is_some() { parent(&n.path).to_string() } else { n.path })
            .unwrap_or_default()
    };
    let path_now = move || match chosen.get_untracked() {
        Chosen::Item(path) => path,
        _ => String::new(),
    };

    let add_feed = move |_| {
        let folder = folder();
        dialogs::ask_text(store, "新增訂閱", "RSS feed 的網址", String::new(), "", move |url| {
            let url = url.trim().to_string();
            run("rss/addFeed", vec![("path", join(&folder, &url)), ("url", url)]);
        });
    };
    let add_folder = move |_| {
        let folder = folder();
        dialogs::ask_text(store, "新增資料夾", "名稱", String::new(), "", move |name| {
            run("rss/addFolder", vec![("path", join(&folder, name.trim()))]);
        });
    };
    let move_to = move |from: String, to: String| {
        if from != to {
            chosen.set(Chosen::Item(to.clone()));
            run("rss/moveItem", vec![("itemPath", from), ("destPath", to)]);
        }
    };
    let rename = move |node: Node| {
        let path = node.path.clone();
        dialogs::ask_text(store, "重新命名", "名稱", node.name, "", move |name| {
            move_to(path.clone(), join(parent(&path), name.trim()));
        });
    };
    let relocate = move |node: Node| {
        let folders: Vec<String> = nodes.with_untracked(|n| {
            let other = |f: &&Node| f.url.is_none() && !inside(&f.path, &node.path);
            n.iter().filter(other).map(|f| f.path.clone()).collect()
        });
        let hint = "留空是最上層；子資料夾用反斜線（\\）分隔";
        let now = parent(&node.path).to_string();
        dialogs::ask_choice(store, "移到資料夾", "資料夾", now, hint, folders, move |to| {
            move_to(node.path.clone(), join(to.trim(), &node.name));
        });
    };
    let set_url = move |node: Node| {
        dialogs::ask_text(store, "Feed 的網址", "網址", node.url.unwrap_or_default(), "", move |url| {
            run("rss/setFeedURL", vec![("path", node.path.clone()), ("url", url)]);
        });
    };
    let set_interval = move |node: Node| {
        let now = (node.interval / 60).to_string();
        dialogs::ask_number(store, "更新間隔", "分鐘", now, "0 是用設定裡的間隔", move |minutes| {
            let seconds = minutes.trim().parse::<u64>().unwrap_or(0).saturating_mul(60);
            let params = vec![("path", node.path.clone()), ("refreshInterval", seconds.to_string())];
            run("rss/setFeedRefreshInterval", params);
        });
    };
    let remove = move |node: Node| {
        let text = format!("要刪除「{}」嗎？裡面的文章會一起刪除，已經下載的 torrent 不受影響", node.name);
        let confirmed = Callback::new(move |_| {
            current.set(None);
            chosen.set(Chosen::Unread);
            run("rss/removeItem", vec![("path", node.path.clone())]);
        });
        store
            .dialog
            .set(Some(Dialog::Confirm { title: "刪除", text, button: "刪除", check: None, run: confirmed }));
    };

    let entry =
        move |label: String, svg: &'static str, what: Chosen, depth: usize, count: Memo<usize>, note: String| {
            let (here, title) = (what.clone(), if note.is_empty() { label.clone() } else { note.clone() });
            view! {
                <button
                    class="side-item" title=title style:padding-left=format!("{}px", 8 + depth * 12)
                    aria-pressed=move || (chosen.get() == here).to_string()
                    on:click=move |_| choose(what.clone())
                >
                    {icon(svg)}<span class="label">{label}</span>
                    {(!note.is_empty()).then(|| view! { <span class="hidden">"（"{note}"）"</span> })}
                    <span class="number">{count}</span>
                </button>
            }
        };
    let node_entry = move |n: Node| {
        let path = n.path.clone();
        let count = Memo::new(move |_| unread(Some(path.clone())));
        let (svg, note) = match (&n.url, n.loading, n.error.is_empty()) {
            (None, ..) => (icons::FOLDER, String::new()),
            (_, true, _) => (icons::REFRESH, "更新中".to_string()),
            (_, _, false) => (icons::WARNING, format!("更新失敗：{}", n.error)),
            _ => (icons::RSS, String::new()),
        };
        entry(n.name, svg, Chosen::Item(n.path), n.depth, count, note)
    };
    let all_unread = Memo::new(move |_| unread(None));
    let on_key = move |e: web_sys::KeyboardEvent| {
        let list = shown.get_untracked();
        let now = current.get_untracked();
        let at = list.iter().position(|a| now.as_ref().is_some_and(|(f, id)| *f == a.feed && *id == a.id));
        let last = list.len().saturating_sub(1);
        let next = match e.key().as_str() {
            "ArrowDown" => at.map_or(0, |i| (i + 1).min(last)),
            "ArrowUp" => at.map_or(0, |i| i.saturating_sub(1)),
            "Home" => 0,
            "End" => last,
            "Enter" => {
                if let Some(a) = at.and_then(|i| list.get(i)).filter(|a| !a.torrent.is_empty()) {
                    e.prevent_default();
                    dialogs::add_link(store, a.torrent.clone());
                }
                return;
            }
            _ => return,
        };
        e.prevent_default();
        if let Some(a) = list.get(next) {
            open(a.feed.clone(), a.id.clone());
            if let Some(row) = document().get_element_by_id(&article_id(a)) {
                row.scroll_into_view_with_bool(next < at.unwrap_or(0));
            }
        }
    };
    let node_actions = move |n: Node| {
        let (a, b, c, d, e) = (n.clone(), n.clone(), n.clone(), n.clone(), n.clone());
        view! {
            <button on:click=move |_| rename(a.clone())>"重新命名…"</button>
            <button on:click=move |_| relocate(b.clone())>"移到資料夾…"</button>
            {n.url.is_some().then(|| view! {
                <button on:click=move |_| set_url(c.clone())>"網址…"</button>
                <button on:click=move |_| set_interval(d.clone())>"更新間隔…"</button>
            })}
            <button on:click=move |_| remove(e.clone())>{icon(icons::TRASH)}"刪除…"</button>
        }
    };
    view! {
        <div class="body">
            <Show when=move || store.sidebar_open.get()>
                <nav class="sidebar" aria-label="RSS 訂閱">
                    {entry("全部".into(), icons::LAYERS, Chosen::All, 0, all_unread, String::new())}
                    {entry("未讀".into(), icons::RSS, Chosen::Unread, 0, all_unread, String::new())}
                    {move || nodes.get().into_iter().map(node_entry).collect_view()}
                </nav>
            </Show>
            <main>
                <div class="actions">
                    <button on:click=add_feed>{icon(icons::PLUS)}"新增訂閱…"</button>
                    <button on:click=add_folder>{icon(icons::FOLDER)}"新增資料夾…"</button>
                    <button on:click=move |_| run("rss/refreshItem", vec![("itemPath", path_now())])>
                        {icon(icons::REFRESH)}"更新"
                    </button>
                    <button on:click=move |_| run("rss/markAsRead", vec![("itemPath", path_now())])>
                        {icon(icons::CHECK)}"全部標成已讀"
                    </button>
                    {move || selected().map(node_actions)}
                    <button on:click=move |_| store.dialog.set(Some(Dialog::RssRules))>"自動下載規則…"</button>
                    <label class="grow"><span class="hidden">"篩選文章標題"</span>
                        <input
                            type="search" placeholder="篩選文章標題…"
                            on:input=move |e| filter.set(event_target_value(&e))
                        />
                    </label>
                </div>
                <div
                    class="articles" role="listbox" tabindex="0" aria-label="文章" on:keydown=on_key
                    aria-activedescendant=move || article.with(|a| a.as_ref().map(article_id))
                >
                    <For each=move || shown.get() key=|a| (a.feed.clone(), a.id.clone(), a.read) let:a>
                        {
                            let (feed, id) = (a.feed.clone(), a.id.clone());
                            let (f, i) = (feed.clone(), id.clone());
                            let here = move || current.with(|c| c.as_ref().is_some_and(|c| c.0 == f && c.1 == i));
                            let link = a.torrent.clone();
                            view! {
                                <div
                                    id=article_id(&a) role="option" class="article" class:unread=!a.read
                                    aria-selected=move || here().to_string()
                                    on:click=move |_| open(feed.clone(), id.clone())
                                    on:dblclick=move |_| if !link.is_empty() { dialogs::add_link(store, link.clone()) }
                                >
                                    <span class="title" title=a.title.clone()>
                                        {(!a.read).then(|| view! { <span class="hidden">"未讀："</span> })}{a.title.clone()}
                                    </span>
                                    <span class="number">{format_timestamp(a.date)}</span>
                                </div>
                            }
                        }
                    </For>
                    {move || shown.with(Vec::is_empty).then(|| view! {
                        <p class="empty">{move || if !loaded.get() {
                            "讀取中…"
                        } else if nodes.with(Vec::is_empty) {
                            "還沒有訂閱。按「新增訂閱…」加入 RSS feed"
                        } else {
                            "沒有文章"
                        }}</p>
                    })}
                </div>
                {move || article.get().map(|a| view! {
                    <section class="details" aria-label="文章內容">
                        <div class="tab-panel">
                            <h2>{a.title.clone()}</h2>
                            <p class="hint">
                                {format_timestamp(a.date)}"　"{a.feed.clone()}
                                {(!a.author.is_empty()).then(|| format!("　作者：{}", a.author))}
                            </p>
                            <div class="actions">
                                {(!a.torrent.is_empty()).then(|| {
                                    let link = a.torrent.clone();
                                    view! {
                                        <button class="primary" on:click=move |_| dialogs::add_link(store, link.clone())>
                                            "下載 torrent…"
                                        </button>
                                    }
                                })}
                                {is_web_link(&a.link).then(|| view! {
                                    <a href=a.link.clone() target="_blank" rel="noopener noreferrer">"開啟新聞網址"</a>
                                })}
                            </div>
                            <p class="content">{to_text(&a.description)}</p>
                        </div>
                    </section>
                })}
            </main>
        </div>
    }
}

/// 元素的 id 不能有空白。
fn article_id(a: &Article) -> String {
    let safe = |text: &str| String::from(js_sys::encode_uri_component(text));
    format!("article-{}-{}", safe(&a.feed), safe(&a.id))
}

/// 自動下載規則的編輯器。欄位的名稱是 qBittorrent 規則檔的名稱。
#[component]
pub fn Rules() -> impl IntoView {
    let store = expect_context::<Store>();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    let rules = RwSignal::new(Object::new());
    let feeds = RwSignal::new(Vec::<(String, String)>::new());
    let name = RwSignal::new(None::<String>);
    let matches = RwSignal::new(None::<Object>);
    let (error, done) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let fields = Fields(RwSignal::new(Object::new()));
    let new_name = RwSignal::new(String::new());
    let changed = move || {
        let now = name.get();
        now.is_some_and(|n| rules.with(|r| fields.0.with(|f| r.get(&n).and_then(Value::as_object) != Some(f))))
    };

    let preview = move |rule: String| {
        matches.set(None);
        spawn_local(async move {
            if let Ok(Value::Object(found)) = api::get("rss/matchingArticles", &[("ruleName", &rule)]).await {
                if name.try_get_untracked().flatten() == Some(rule) {
                    matches.set(Some(found));
                }
            }
        });
    };
    let select = move |wanted: Option<String>| {
        let rule = wanted.as_ref().and_then(|n| rules.with_untracked(|r| r.get(n).and_then(Value::as_object).cloned()));
        fields.0.set(rule.unwrap_or_default());
        name.set(wanted.clone());
        match wanted {
            Some(wanted) => preview(wanted),
            None => matches.set(None),
        }
    };
    // 重讀之後選 `wanted`；沒有就選第一個。
    let load = move |wanted: Option<String>| async move {
        match api::get("rss/rules", &[]).await {
            Ok(Value::Object(mut all)) => {
                for rule in all.values_mut().filter_map(Value::as_object_mut) {
                    // 新增參數改用下面這三個欄位編輯。
                    rule.remove("torrentParams");
                }
                if rules.is_disposed() {
                    return;
                }
                let first = all.keys().next().cloned();
                let wanted = wanted.filter(|w| all.contains_key(w)).or(first);
                rules.set(all);
                select(wanted);
            }
            Ok(_) => {}
            Err(failure) => drop(error.try_set(explain(store, failure))),
        }
    };
    spawn_local(async move {
        if let Ok(Value::Object(all)) = api::get("rss/items", &[]).await {
            let (mut nodes, mut none) = (Vec::new(), Vec::new());
            walk(&all, "", 0, &mut nodes, &mut none);
            feeds.try_set(nodes.into_iter().filter_map(|n| Some((n.path, n.url?))).collect());
        }
        load(None).await;
    });
    // 做完後重讀，選 `then`。
    let run =
        move |path: &'static str, params: Vec<(&'static str, String)>, then: Option<String>, say: &'static str| {
            error.set(String::new());
            done.set(String::new());
            spawn_local(async move {
                let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
                match api::post(path, &params).await {
                    Ok(_) => {
                        done.try_set(say.into());
                        load(then).await;
                    }
                    Err(failure) => drop(error.try_set(explain(store, failure))),
                }
            });
        };
    // 儲存後選 `then`。
    let save = move |then: Option<String>| {
        if let Some(rule) = name.get_untracked() {
            let text = Value::Object(fields.0.get_untracked()).to_string();
            run("rss/setRule", vec![("ruleName", rule.clone()), ("ruleDef", text)], then.or(Some(rule)), "已經儲存");
        }
    };
    let take_name = move || {
        let text = new_name.get_untracked().trim().to_string();
        if text.is_empty() {
            error.set("請先輸入名稱".into());
            return None;
        }
        new_name.set(String::new());
        Some(text)
    };
    let add = move |_| {
        if let Some(new) = take_name() {
            if rules.with_untracked(|r| r.contains_key(&new)) {
                return error.set(format!("已經有「{new}」這條規則，請換一個名稱"));
            }
            run("rss/setRule", vec![("ruleName", new.clone()), ("ruleDef", "{}".into())], Some(new), "已經新增");
        }
    };
    let rename = move |_| {
        if let (Some(old), Some(new)) = (name.get_untracked(), take_name()) {
            run("rss/renameRule", vec![("ruleName", old), ("newRuleName", new.clone())], Some(new), "已經改名");
        }
    };
    let copy = move |_| {
        if let (Some(old), Some(new)) = (name.get_untracked(), take_name()) {
            run("rss/cloneRule", vec![("sourceName", old), ("cloneName", new.clone())], Some(new), "已經複製");
        }
    };
    let remove = move |_| {
        if let Some(old) = name.get_untracked() {
            run("rss/removeRule", vec![("ruleName", old)], None, "已經刪除");
        }
    };
    let import = move |e: web_sys::Event| {
        let input = event_target::<web_sys::HtmlInputElement>(&e);
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        let Ok(form) = web_sys::FormData::new() else { return };
        let _ = form.append_with_blob_and_filename("rules", &file, &file.name());
        input.set_value("");
        error.set(String::new());
        spawn_local(async move {
            match api::post_form("rss/importRules", form).await {
                Ok(_) => {
                    done.try_set("已經匯入".into());
                    load(None).await;
                }
                Err(failure) => drop(error.try_set(explain(store, failure))),
            }
        });
    };
    let feed_box = move |(path, url): (String, String)| {
        const NAME: &str = "affectedFeeds";
        let (a, b) = (url.clone(), url);
        let used = move || {
            fields.0.with(|f| f.get(NAME).and_then(Value::as_array).is_some_and(|l| l.iter().any(|u| *u == a.as_str())))
        };
        view! {
            <label class="check">
                <input
                    type="checkbox" prop:checked=used on:change=move |e| {
                        let on = event_target_checked(&e);
                        let now = fields.0.with_untracked(|f| f.get(NAME).and_then(Value::as_array).cloned());
                        let mut list = now.unwrap_or_default();
                        list.retain(|u| *u != b.as_str());
                        if on {
                            list.push(b.as_str().into());
                        }
                        fields.set(NAME, list);
                    }
                />{path}
            </label>
        }
    };
    let editor = move || {
        let chosen = name.get()?;
        let categories = store.labels.with_untracked(|l| l.categories.clone());
        let categories = std::iter::once((json!(""), "不分類".to_string()))
            .chain(categories.into_iter().map(|c| (json!(c), c)))
            .collect();
        let save_path = RwSignal::new(untrack(|| fields.text("savePath")));
        Effect::new(move |_| {
            let path = save_path.get();
            if untrack(|| fields.text("savePath")) != path {
                fields.set("savePath", path);
            }
        });
        Some(view! {
            <h3>"規則「"{chosen}"」"</h3>
            {fields.check("enabled", "啟用")}
            {fields.line("mustContain", "標題要包含")}
            {fields.line("mustNotContain", "標題不能包含")}
            {fields.check("useRegex", "使用正規表示式（不勾選時用萬用字元 * 和 ?，| 是或）")}
            {fields.line("episodeFilter", "集數，例如 1x2;8-15;5;30-;")}
            {fields.check("smartFilter", "聰明集數篩選（同一集只下載一次）")}
            {fields.number("ignoreDays", "符合之後幾天內不再下載（0 是不限）", 0, 1)}
            {fields.number("priority", "優先順序（小的先）", 0, 1)}
            {fields.select("assignedCategory", "分類", categories)}
            <label>"存到（留空用預設的）"{path_input(save_path, "dirs")}</label>
            {fields.select("addPaused", "加入後先停止", vec![
                (Value::Null, "照全域設定".into()), (json!(true), "一定停止".into()), (json!(false), "一定開始".into()),
            ])}
            <fieldset class="group"><legend>"套用到這些 feed"</legend>
                {move || feeds.get().into_iter().map(feed_box).collect_view()}
            </fieldset>
            <h3>"符合的文章"</h3>
            {move || matches.get().map(|found| {
                let none = found.is_empty().then(|| hint("目前沒有符合的文章（改了之後先儲存才會更新）"));
                let feeds = found.into_iter().map(|(feed, titles)| {
                    let titles: Vec<String> = serde_json::from_value(titles).unwrap_or_default();
                    view! {
                        <p><strong>{feed}</strong></p>
                        <ul>{titles.into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}</ul>
                    }
                });
                view! { {none}{feeds.collect_view()} }
            })}
        })
    };
    view! {
        <dialog node_ref=dialog class="wide" aria-label="RSS 自動下載規則" on:close=move |_| store.dialog.set(None)>
            <form on:submit=move |e| { e.prevent_default(); save(None); }>
                <h2>"RSS 自動下載規則"</h2>
                <div class="scroll">
                    {hint("要在「設定 → RSS」開啟「啟用 RSS torrent 自動下載」才會下載。")}
                    <label>"規則"
                        <select
                            disabled=move || rules.with(Object::is_empty)
                            on:change=move |e| {
                                // 沒儲存的不要默默丟掉。
                                let wanted = Some(event_target_value(&e));
                                if untrack(changed) {
                                    save(wanted);
                                } else {
                                    select(wanted);
                                }
                            }
                        >
                            {move || rules.with(|r| r.keys().cloned().collect::<Vec<_>>()).into_iter().map(|n| {
                                let (here, label) = (n.clone(), n.clone());
                                view! {
                                    <option value=n selected=move || name.get().as_ref() == Some(&here)>{label}</option>
                                }
                            }).collect_view()}
                        </select>
                    </label>
                    <div class="actions">
                        <label class="grow"><span class="hidden">"新的名稱"</span>
                            <input
                                placeholder="新的名稱" prop:value=new_name
                                on:input=move |e| new_name.set(event_target_value(&e))
                            />
                        </label>
                        <button type="button" on:click=add>"新增"</button>
                        <button type="button" disabled=move || name.with(Option::is_none) on:click=rename>"改名"</button>
                        <button type="button" disabled=move || name.with(Option::is_none) on:click=copy>"複製"</button>
                        <button type="button" disabled=move || name.with(Option::is_none) on:click=remove>"刪除"</button>
                    </div>
                    <div class="actions">
                        <label class="inline">"匯入 JSON 檔"<input type="file" accept=".json,application/json" on:change=import/></label>
                        <a href="api/v2/rss/exportRules" download="">"匯出"</a>
                    </div>
                    {editor}
                </div>
                <p role="status">{move || if changed() { "有還沒儲存的修改".to_string() } else { done.get() }}</p>
                <Problem error/>
                <footer>
                    <button type="button" on:click=move |_| store.dialog.set(None)>"關閉"</button>
                    <button class="primary" type="submit" disabled=move || name.with(Option::is_none)>"儲存"</button>
                </footer>
            </form>
        </dialog>
    }
}
