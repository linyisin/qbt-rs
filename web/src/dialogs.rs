// qbt-rs 網頁 — 對話框
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 外框與共用的欄位在 forms.rs；比較大的對話框各自一個檔案。

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use wasm_bindgen::JsCast;

use qbt_core::format::{format_micros, format_ratio, format_size};
use qbt_core::model::Column;

use crate::api;
use crate::forms::{heading, hint, show_modal, Modal};
use crate::icons::{self, icon};
use crate::store::{Row, Store, UNITS};
use crate::{creator, options, rss, search, settings};

#[derive(Clone)]
pub enum Dialog {
    Add,
    Columns,
    Settings,
    Statistics,
    Creator,
    SearchSources,
    RssRules,
    ShareLimits,
    TorrentOptions,
    /// 編輯分類。
    Category(String),
    /// 給使用者自己複製的文字。
    Text {
        title: &'static str,
        text: String,
    },
    /// 輸入一段文字。
    Input(Input),
    /// 確認；`check` 是附帶的核取方塊，結果傳給 `run`。
    Confirm {
        title: &'static str,
        text: String,
        button: &'static str,
        check: Option<&'static str>,
        run: Callback<bool>,
    },
}

#[derive(Clone)]
pub struct Input {
    title: &'static str,
    label: &'static str,
    value: String,
    hint: &'static str,
    kind: Kind,
    /// 可以挑的（仍然可以自己打）。
    choices: Vec<String>,
    run: Callback<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Line,
    Lines,
    Number,
}

fn ask(title: &'static str, label: &'static str, value: String, run: impl Fn(String) + Send + Sync + 'static) -> Input {
    Input { title, label, value, hint: "", kind: Kind::Line, choices: Vec::new(), run: Callback::new(run) }
}

fn open(store: Store, input: Input) {
    store.dialog.set(Some(Dialog::Input(input)));
}

/// 選取的都一樣就顯示那個值，不然是空的。
fn common(rows: &[Row], value: impl Fn(&Row) -> String) -> String {
    let first = rows.first().map(&value).unwrap_or_default();
    if rows.iter().all(|r| value(r) == first) {
        first
    } else {
        String::new()
    }
}

/// 輸入一段文字；空白的不送出。
pub fn ask_text(
    store: Store,
    title: &'static str,
    label: &'static str,
    value: String,
    hint: &'static str,
    run: impl Fn(String) + Send + Sync + 'static,
) {
    let run = move |text: String| {
        if !text.trim().is_empty() {
            run(text);
        }
    };
    open(store, Input { hint, ..ask(title, label, value, run) });
}

/// 輸入或從 `choices` 挑一個；可以是空的。
pub fn ask_choice(
    store: Store,
    title: &'static str,
    label: &'static str,
    value: String,
    hint: &'static str,
    choices: Vec<String>,
    run: impl Fn(String) + Send + Sync + 'static,
) {
    open(store, Input { hint, choices, ..ask(title, label, value, run) });
}

pub fn ask_number(
    store: Store,
    title: &'static str,
    label: &'static str,
    value: String,
    hint: &'static str,
    run: impl Fn(String) + Send + Sync + 'static,
) {
    open(store, Input { hint, kind: Kind::Number, ..ask(title, label, value, run) });
}

thread_local! {
    /// 拖進來的檔案、要加入的連結：交給新增對話框。
    static DROPPED: std::cell::RefCell<Vec<web_sys::File>> = const { std::cell::RefCell::new(Vec::new()) };
    static LINK: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// 開啟新增對話框，填好連結。
pub fn add_link(store: Store, link: String) {
    LINK.set(link);
    add(store, None);
}

fn file_list(files: &web_sys::FileList) -> Vec<web_sys::File> {
    (0..files.length()).filter_map(|i| files.get(i)).collect()
}

pub fn add(store: Store, files: Option<web_sys::FileList>) {
    DROPPED.set(files.as_ref().map(file_list).unwrap_or_default());
    store.dialog.set(Some(Dialog::Add));
}

pub fn remove(store: Store) {
    let rows = store.selected_rows();
    let text = match rows.as_slice() {
        [] => return,
        [one] => format!("要移除「{}」嗎？", one.name),
        many => format!("要移除選取的 {} 個 torrent 嗎？", many.len()),
    };
    let hashes = store.hashes();
    let run = Callback::new(move |files: bool| {
        store.run("torrents/delete", vec![("hashes", hashes.clone()), ("deleteFiles", files.to_string())]);
    });
    let check = Some("同時刪除已下載的檔案（無法復原）");
    store.dialog.set(Some(Dialog::Confirm { title: "移除 torrent", text, button: "移除", check, run }));
}

pub fn rename(store: Store, row: &Row) {
    let hash = row.id.0.clone();
    open(
        store,
        ask("重新命名", "名稱", row.name.clone(), move |name| {
            store.run("torrents/rename", vec![("hash", hash.clone()), ("name", name)]);
        }),
    );
}

pub fn location(store: Store) {
    let value = common(&store.selected_rows(), |t| t.save_path.clone());
    let input = ask("設定位置", "資料夾", value, move |path| {
        store.run_selected("torrents/setLocation", vec![("location", path)]);
    });
    let hint = "執行 qbt-rs 的那台電腦上的完整路徑，已下載的檔案會搬過去";
    open(store, Input { hint, ..input });
}

pub fn category(store: Store) {
    let value = common(&store.selected_rows(), |t| t.category.clone());
    let choices = store.labels.with_untracked(|l| l.categories.clone());
    let input = ask("分類", "分類名稱", value, move |name| {
        let name = name.trim().to_string();
        let known = name.is_empty() || store.labels.with_untracked(|l| l.categories.contains(&name));
        spawn_local(async move {
            // 新的要先建立。
            if !known {
                if let Err(failure) = api::post("torrents/createCategory", &[("category", &name)]).await {
                    return store.fail(failure);
                }
            }
            store.run_selected("torrents/setCategory", vec![("category", name)]);
        });
    });
    open(store, Input { hint: "留空是不分類；沒有的名稱會自動建立", choices, ..input });
}

pub fn tags(store: Store) {
    let value = common(&store.selected_rows(), |t| t.tags.iter().cloned().collect::<Vec<_>>().join(", "));
    let input = ask("標籤", "標籤", value, move |tags| {
        store.run_selected("torrents/setTags", vec![("tags", tags)]);
    });
    open(store, Input { hint: "用逗號分開；會取代選取的 torrent 原本的標籤", ..input });
}

pub fn new_category(store: Store) {
    open(
        store,
        ask("新增分類", "分類名稱", String::new(), move |name| {
            store.run("torrents/createCategory", vec![("category", name)]);
        }),
    );
}

pub fn new_tag(store: Store) {
    open(
        store,
        ask("新增標籤", "標籤名稱", String::new(), move |tags| {
            store.run("torrents/createTags", vec![("tags", tags)]);
        }),
    );
}

pub fn remove_category(store: Store, name: String) {
    let text = format!("要移除分類「{name}」嗎？子分類會一起移除，torrent 不會被移除");
    let run = Callback::new(move |_| {
        store.filter.update(|f| f.category = None);
        store.run("torrents/removeCategories", vec![("categories", name.clone())]);
    });
    store.dialog.set(Some(Dialog::Confirm { title: "移除分類", text, button: "移除", check: None, run }));
}

pub fn remove_tag(store: Store, name: String) {
    let text = format!("要移除標籤「{name}」嗎？torrent 不會被移除");
    let run = Callback::new(move |_| {
        store.filter.update(|f| f.tag = None);
        store.run("torrents/deleteTags", vec![("tags", name.clone())]);
    });
    store.dialog.set(Some(Dialog::Confirm { title: "移除標籤", text, button: "移除", check: None, run }));
}

fn limit(store: Store, title: &'static str, value: u64, run: impl Fn(String) + Send + Sync + 'static) {
    let kib = if value > 0 { value.div_ceil(1024) } else { 0 };
    let input = ask(title, "KiB/s", kib.to_string(), move |text| {
        let kib: u64 = text.trim().parse().unwrap_or(0);
        run(kib.saturating_mul(1024).to_string());
    });
    open(store, Input { hint: "0 是不限制", kind: Kind::Number, ..input });
}

pub fn torrent_limit(store: Store, upload: bool) {
    let (title, path) = match upload {
        true => ("限制上傳速率", "torrents/setUploadLimit"),
        false => ("限制下載速率", "torrents/setDownloadLimit"),
    };
    let value = common(&store.selected_rows(), |t| if upload { t.upload_limit } else { t.download_limit }.to_string());
    limit(store, title, value.parse().unwrap_or(0), move |bytes| store.run_selected(path, vec![("limit", bytes)]));
}

pub fn global_limit(store: Store, upload: bool) {
    let (title, path) = match upload {
        true => ("全域上傳速率限制", "transfer/setUploadLimit"),
        false => ("全域下載速率限制", "transfer/setDownloadLimit"),
    };
    let value = store.server.with_untracked(|s| if upload { s.upload_limit } else { s.download_limit });
    limit(store, title, value, move |bytes| store.run(path, vec![("limit", bytes)]));
}

/// 詳細面板的「新增…」：一行一個。`separator` 是 API 用的分隔。
pub fn add_lines(
    store: Store,
    title: &'static str,
    label: &'static str,
    hint: &'static str,
    path: &'static str,
    params: (&'static str, String, &'static str, &'static str),
) {
    let (hash_name, hash, name, separator) = params;
    let input = ask(title, label, String::new(), move |text| {
        let text = match separator {
            "\n" => text,
            _ => text.split_whitespace().collect::<Vec<_>>().join(separator),
        };
        store.run(path, vec![(hash_name, hash.clone()), (name, text)]);
    });
    open(store, Input { hint, kind: Kind::Lines, ..input });
}

#[component]
pub fn Dialogs() -> impl IntoView {
    let store = expect_context::<Store>();
    move || {
        store.dialog.get().map(|dialog| match dialog {
            Dialog::Add => view! { <Add/> }.into_any(),
            Dialog::Columns => view! { <ColumnList/> }.into_any(),
            Dialog::Settings => view! { <settings::Settings/> }.into_any(),
            Dialog::Statistics => view! { <Statistics/> }.into_any(),
            Dialog::Creator => view! { <creator::Creator/> }.into_any(),
            Dialog::SearchSources => view! { <search::Sources/> }.into_any(),
            Dialog::RssRules => view! { <rss::Rules/> }.into_any(),
            Dialog::ShareLimits => view! { <options::ShareLimitsDialog/> }.into_any(),
            Dialog::TorrentOptions => view! { <options::TorrentOptions/> }.into_any(),
            Dialog::Category(name) => view! { <options::CategoryOptions name/> }.into_any(),
            Dialog::Text { title, text } => view! {
                <Modal title>
                    <textarea readonly rows="6" aria-label=title autofocus>{text}</textarea>
                    <p class="hint">"瀏覽器不讓這個網頁使用剪貼簿，請自己選取後複製"</p>
                    <footer><button type="submit">"關閉"</button></footer>
                </Modal>
            }
            .into_any(),
            Dialog::Input(input) => view! { <Ask input/> }.into_any(),
            Dialog::Confirm { title, text, button, check, run } => {
                let checked = NodeRef::<html::Input>::new();
                let submit = move || run.run(checked.get_untracked().is_some_and(|c| c.checked()));
                view! {
                    <Modal title on_submit=Callback::new(move |()| submit())>
                        <p>{text}</p>
                        {check.map(|label| view! {
                            <label class="check"><input type="checkbox" node_ref=checked/>{label}</label>
                        })}
                        <footer>
                            <button type="button" autofocus on:click=move |_| store.dialog.set(None)>"取消"</button>
                            <button class="danger" type="submit">{button}</button>
                        </footer>
                    </Modal>
                }
                .into_any()
            }
        })
    }
}

#[component]
fn Ask(input: Input) -> impl IntoView {
    let store = expect_context::<Store>();
    let Input { title, label, value, hint, kind, choices, run } = input;
    let text = RwSignal::new(value);
    let changed = move |e| text.set(event_target_value(&e));
    let field = match kind {
        Kind::Lines => view! {
            <textarea rows="6" autofocus aria-describedby="hint" on:input=changed></textarea>
        }
        .into_any(),
        _ => view! {
            <input
                type=if kind == Kind::Number { "number" } else { "text" } min="0" autofocus
                aria-describedby="hint" list="choices" prop:value=text on:input=changed
            />
        }
        .into_any(),
    };
    view! {
        <Modal title on_submit=Callback::new(move |()| run.run(text.get_untracked()))>
            <label>{label}{field}</label>
            <datalist id="choices">{choices.into_iter().map(|c| view! { <option value=c></option> }).collect_view()}</datalist>
            <p class="hint" id="hint">{hint}</p>
            <footer>
                <button type="button" on:click=move |_| store.dialog.set(None)>"取消"</button>
                <button class="primary" type="submit">"確定"</button>
            </footer>
        </Modal>
    }
}

/// 桌面「檢視 → 統計」的內容，跟著同步更新。
#[component]
fn Statistics() -> impl IntoView {
    let store = expect_context::<Store>();
    let now = Memo::new(move |_| {
        store.tick.track();
        store.statistics()
    });
    let row = move |label: &'static str, value: fn(&qbt_core::web_api::Statistics) -> String| {
        view! { <div><dt>{label}</dt><dd class="number">{move || now.with(value)}</dd></div> }
    };
    view! {
        <Modal title="統計">
            {heading("使用者統計")}
            <dl class="figures">
                {row("歷來上傳量", |s| format_size(Some(s.all_time_upload), UNITS))}
                {row("歷來下載量", |s| format_size(Some(s.all_time_download), UNITS))}
                {row("歷來分享率", |s| {
                    let both = s.all_time_download > 0 && s.all_time_upload > 0;
                    format_ratio(both.then_some(s.all_time_upload as f64 / s.all_time_download as f64))
                })}
                {row("這次浪費的量", |s| format_size(Some(s.session_waste), UNITS))}
                {row("連線中的使用者", |s| s.connected_peers.to_string())}
            </dl>
            {heading("效能統計")}
            <dl class="figures">
                {row("寫入超載", |s| format!("{:.1}%", s.write_overload))}
                {row("讀取超載", |s| format!("{:.1}%", s.read_overload))}
                {row("緩衝區大小", |s| format_size(Some(s.buffered), UNITS))}
                {row("等待寫入的資料", |s| format_size(Some(s.queued), UNITS))}
                {row("佇列中的磁碟工作", |s| s.queued_jobs.to_string())}
                {row("每個工作的平均時間", |s| format_micros(s.average_job_micros))}
                {row("要求的延遲", |s| format_micros(s.request_latency_micros))}
                {row("正在宣告的 tracker", |s| s.queued_announces.to_string())}
            </dl>
            {hint("「超載」是連線中的使用者有幾成在等磁碟；經常不是 0%，表示磁碟跟不上。")}
            <footer><button class="primary" type="submit" autofocus>"關閉"</button></footer>
        </Modal>
    }
}

#[component]
fn ColumnList() -> impl IntoView {
    let store = expect_context::<Store>();
    let item = move |column: Column| {
        let shown = move || store.columns.with(|c| c.0.iter().any(|(c, _)| *c == column));
        view! {
            <label class="check">
                <input
                    type="checkbox" prop:checked=shown disabled=!column.can_hide()
                    on:change=move |_| store.columns.update(|c| c.toggle(column))
                />{column.title()}
            </label>
        }
    };
    view! {
        <Modal title="顯示的欄位">
            <div class="columns">{Column::ALL.map(item)}</div>
            <footer><button class="primary" type="submit" autofocus>"完成"</button></footer>
        </Modal>
    }
}

#[component]
fn Add() -> impl IntoView {
    let store = expect_context::<Store>();
    let files = StoredValue::new_local(DROPPED.take());
    let names = RwSignal::new(names(&files.get_value()));
    let (error, busy) = (RwSignal::new(String::new()), RwSignal::new(false));
    let form = NodeRef::<html::Form>::new();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    let link = LINK.take();
    let chosen = move |e| {
        let input = event_target::<web_sys::HtmlInputElement>(&e);
        files.set_value(input.files().as_ref().map(file_list).unwrap_or_default());
        names.set(self::names(&files.get_value()));
    };
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        let Some(data) = form.get_untracked().and_then(|f| web_sys::FormData::new_with_form(&f).ok()) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        let no_links = data.get("urls").as_string().unwrap_or_default().trim().is_empty();
        if no_links && files.with_value(Vec::is_empty) {
            return error.set("請選擇 .torrent 檔，或貼上連結".into());
        }
        files.with_value(|files| {
            for file in files {
                let _ = data.append_with_blob_and_filename("torrents", file, &file.name());
            }
        });
        // 沒有選「自動」時不送，照程式的預設。
        for name in ["savepath", "category", "autoTMM"] {
            if data.get(name).as_string().is_some_and(|v| v.is_empty()) {
                data.delete(name);
            }
        }
        busy.set(true);
        error.set(String::new());
        spawn_local(async move {
            let result = api::post_form("torrents/add", data).await;
            busy.set(false);
            match result {
                Ok(_) => {
                    store.dialog.set(None);
                    store.notice.set("已新增".into());
                }
                Err(api::Failure::LoggedOut) => store.logged_out(),
                Err(api::Failure::Refused(text)) if text.is_empty() || text == "Conflict" => {
                    error.set("沒有新增：可能已經在清單裡，或連結不正確".into())
                }
                Err(failure) => error.set(failure.message()),
            }
            store.refresh();
        });
    };
    let categories = store.labels.with_untracked(|l| l.categories.clone());
    view! {
        <dialog node_ref=dialog aria-label="新增 torrent" on:close=move |_| store.dialog.set(None)>
            <form node_ref=form on:submit=submit>
                <h2>"新增 torrent"</h2>
                <label>".torrent 檔"
                    <input type="file" accept=".torrent,application/x-bittorrent" multiple on:change=chosen/>
                </label>
                <p class="hint">{names}</p>
                <label>"連結（磁力或網址，一行一個）"<textarea name="urls" rows="4" autofocus>{link}</textarea></label>
                <label>"儲存路徑"<input name="savepath" placeholder="使用預設的資料夾"/></label>
                <label>"分類"
                    <select name="category">
                        <option value="">"不分類"</option>
                        {categories.into_iter().map(|c| {
                            let name = c.clone();
                            view! { <option value=c>{name}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <label class="check"><input type="checkbox" name="stopped" value="true"/>"新增後先不要開始"</label>
                <label class="check"><input type="checkbox" name="sequentialDownload" value="true"/>"依順序下載"</label>
                <div role="alert">
                    {move || Some(error.get()).filter(|e| !e.is_empty()).map(|text| view! {
                        <p class="alert">{icon(icons::WARNING)}<span>{text}</span></p>
                    })}
                </div>
                <footer>
                    <button type="button" on:click=move |_| store.dialog.set(None)>"取消"</button>
                    <button class="primary" type="submit" aria-busy=move || busy.get().to_string()>
                        {move || if busy.get() { "新增中…" } else { "新增" }}
                    </button>
                </footer>
            </form>
        </dialog>
    }
}

fn names(files: &[web_sys::File]) -> String {
    files.iter().map(web_sys::File::name).collect::<Vec<_>>().join("、")
}

/// 詳細面板裡選擇框的值。
pub fn selected_value(event: &web_sys::Event) -> String {
    event.target().and_then(|t| t.dyn_into::<web_sys::HtmlSelectElement>().ok()).map(|s| s.value()).unwrap_or_default()
}
