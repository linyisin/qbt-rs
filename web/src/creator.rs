// qbt-rs 網頁 — 製作 torrent
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 檔案在執行 qbt-rs 的那台電腦上；做好的 .torrent 可以下載到瀏覽器，也可以存在那台電腦。

use gloo_timers::future::TimeoutFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use crate::api;
use crate::forms::{explain, heading, hint, path_input, show_modal, Problem};
use crate::icons::{self, icon};
use crate::store::Store;

/// 每一行各自編碼，用 `|` 接起來；空白行留著（下一層 tracker）。
fn encoded_lines(text: &str) -> String {
    let encode = |line: &str| String::from(js_sys::encode_uri_component(line.trim()));
    text.trim().lines().map(encode).collect::<Vec<_>>().join("|")
}

fn status(task: &Value) -> String {
    match task["status"].as_str().unwrap_or_default() {
        "Queued" => "等待中".into(),
        "Running" => format!("製作中，{}%", task["progress"].as_u64().unwrap_or(0)),
        "Finished" => "完成".into(),
        _ => format!("失敗：{}", task["errorMessage"].as_str().unwrap_or_default()),
    }
}

#[component]
pub fn Creator() -> impl IntoView {
    let store = expect_context::<Store>();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    let (source, output) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let (format, size) = (RwSignal::new("hybrid".to_string()), RwSignal::new("0".to_string()));
    let (trackers, seeds) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let (comment, origin) = (RwSignal::new(String::new()), RwSignal::new(String::new()));
    let (private, dotfiles, start) = (RwSignal::new(false), RwSignal::new(false), RwSignal::new(true));
    let (error, busy) = (RwSignal::new(String::new()), RwSignal::new(false));
    let tasks = RwSignal::new(Vec::<Value>::new());

    // 對話框開著時每秒更新進度。
    spawn_local(async move {
        loop {
            if let Ok(Value::Array(list)) = api::get("torrentcreator/status", &[]).await {
                if tasks
                    .try_update(|t| {
                        if *t != list {
                            *t = list
                        }
                    })
                    .is_none()
                {
                    return;
                }
            }
            TimeoutFuture::new(1000).await;
            if tasks.is_disposed() {
                return;
            }
        }
    });
    let submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        spawn_local(async move {
            let text = |signal: RwSignal<String>| signal.get_untracked();
            let params = [
                ("sourcePath", text(source)),
                ("torrentFilePath", text(output)),
                ("format", text(format)),
                ("pieceSize", text(size)),
                ("trackers", encoded_lines(&text(trackers))),
                ("urlSeeds", encoded_lines(&text(seeds))),
                ("comment", text(comment)),
                ("source", text(origin)),
                ("private", private.get_untracked().to_string()),
                ("ignoreDotfiles", dotfiles.get_untracked().to_string()),
                ("startSeeding", start.get_untracked().to_string()),
            ];
            let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
            let result = api::post("torrentcreator/addTask", &params).await;
            busy.try_set(false);
            match result {
                Ok(_) => store.notice.set("開始製作 torrent".into()),
                Err(failure) => drop(error.try_set(explain(store, failure))),
            }
        });
    };
    let check = |label: &'static str, value: RwSignal<bool>| {
        view! {
            <label class="check">
                <input type="checkbox" prop:checked=value on:change=move |e| value.set(event_target_checked(&e))/>{label}
            </label>
        }
    };
    let lines = |label: &'static str, value: RwSignal<String>| {
        view! {
            <label>{label}
                <textarea rows="3" spellcheck="false" on:input=move |e| value.set(event_target_value(&e))></textarea>
            </label>
        }
    };
    let line = |label: &'static str, value: RwSignal<String>| {
        view! { <label>{label}<input prop:value=value on:input=move |e| value.set(event_target_value(&e))/></label> }
    };
    // 16 KiB 到 128 MiB。
    let sizes = (4..=17).map(|power| {
        let kib = 1u64 << power;
        let label = if kib >= 1024 { format!("{} MiB", kib / 1024) } else { format!("{kib} KiB") };
        view! { <option value=kib * 1024>{label}</option> }
    });
    let task_row = move |task: Value| {
        let id = task["taskID"].as_str().unwrap_or_default().to_string();
        let path = task["sourcePath"].as_str().unwrap_or_default().to_string();
        let link = (task["status"] == "Finished").then(|| format!("api/v2/torrentcreator/torrentFile?taskID={id}"));
        view! {
            <tr>
                <td title=path.clone()>{path.clone()}</td>
                <td>{status(&task)}</td>
                <td>{link.map(|href| view! { <a href=href download="">"下載 .torrent"</a> })}</td>
                <td><button
                    type="button" class="plain" title="從清單移除（還在做的會取消）" aria-label=format!("從清單移除「{path}」")
                    on:click=move |_| store.run("torrentcreator/deleteTask", vec![("taskID", id.clone())])
                >{icon(icons::CLOSE)}</button></td>
            </tr>
        }
    };
    view! {
        <dialog node_ref=dialog class="wide" aria-label="製作 torrent" on:close=move |_| store.dialog.set(None)>
            <form on:submit=submit>
                <h2>"製作 torrent"</h2>
                <div class="scroll">
                    <label>"要分享的檔案或資料夾（執行 qbt-rs 的電腦上的完整路徑）"{path_input(source, "all")}</label>
                    <label>"存成（留空時不存檔，做好後在下面下載）"{path_input(output, "dirs")}</label>
                    <div class="pair">
                        <label>"格式"
                            <select on:change=move |e| format.set(event_target_value(&e))>
                                <option value="hybrid">"混合（v1＋v2）"</option>
                                <option value="v2">"v2"</option>
                                <option value="v1">"v1"</option>
                            </select>
                        </label>
                        <label>"Piece 大小"
                            <select on:change=move |e| size.set(event_target_value(&e))>
                                <option value="0">"自動"</option>{sizes.collect_view()}
                            </select>
                        </label>
                    </div>
                    {check("忽略點（.）開頭的檔案與資料夾", dotfiles)}
                    {check("私人 torrent（不會透過 DHT、PeX、LSD 尋找使用者）", private)}
                    {check("做好後馬上開始做種", start)}
                    {lines("Tracker 網址，一行一個，空白行分隔層級", trackers)}
                    {lines("HTTP 來源（web seed），一行一個", seeds)}
                    {line("註解", comment)}
                    {line("來源（source）", origin)}
                    {hint("混合格式新舊用戶端都能下載；只有 v2 的，不支援 BitTorrent v2 的用戶端不能用。")}
                    <Show when=move || !tasks.with(Vec::is_empty)>
                        {heading("製作中與做好的")}
                        <div class="table-box"><table>
                            <caption class="hidden">"製作中與做好的 torrent"</caption>
                            <thead><tr>
                                <th scope="col">"內容"</th><th scope="col">"狀態"</th>
                                <th scope="col">"檔案"</th><th scope="col"><span class="hidden">"移除"</span></th>
                            </tr></thead>
                            <tbody>{move || tasks.get().into_iter().map(task_row).collect_view()}</tbody>
                        </table></div>
                    </Show>
                </div>
                <Problem error/>
                <footer>
                    <button type="button" on:click=move |_| store.dialog.set(None)>"關閉"</button>
                    <button class="primary" type="submit" aria-busy=move || busy.get().to_string()>"製作"</button>
                </footer>
            </form>
        </dialog>
    }
}
