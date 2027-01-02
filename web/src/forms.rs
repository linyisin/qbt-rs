// qbt-rs 網頁 — 對話框與表單的共用元件
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 用瀏覽器的 <dialog>：焦點留在裡面、Esc 關閉、螢幕閱讀器知道後面的不能用，都是內建的。

use std::sync::atomic::{AtomicUsize, Ordering};

use futures::future::LocalBoxFuture;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Number, Value};
use wasm_bindgen::JsCast;

use qbt_core::web_api::Object;

use crate::api::{self, Failure};
use crate::icons::{self, icon};
use crate::menu::focus_table;
use crate::store::Store;

/// 對話框關閉後，焦點回到開啟前的地方；那裡已經不見了就回到列表。
fn return_focus() {
    let before = document().active_element().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    let before = StoredValue::new_local(before);
    on_cleanup(move || {
        let Some(before) = before.try_update_value(Option::take) else { return };
        // 現在對話框還在，後面的都不能取得焦點：等它拿掉。
        let focus = move || match before.filter(|e| e.is_connected() && e.tag_name() != "BODY") {
            _ if document().query_selector("dialog[open]").is_ok_and(|d| d.is_some()) => {}
            Some(element) => drop(element.focus()),
            None => focus_table(),
        };
        set_timeout(focus, std::time::Duration::ZERO);
    });
}

/// 顯示對話框，關閉後把焦點放回去。
pub fn show_modal(dialog: NodeRef<html::Dialog>) {
    return_focus();
    Effect::new(move |_| {
        if let Some(dialog) = dialog.get() {
            let _ = dialog.show_modal();
        }
    });
}

/// 對話框的外框。送出表單時先關閉再執行 `on_submit`。
#[component]
pub fn Modal(
    title: &'static str,
    #[prop(optional)] on_submit: Option<Callback<()>>,
    children: Children,
) -> impl IntoView {
    let store = expect_context::<Store>();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    view! {
        <dialog node_ref=dialog aria-label=title on:close=move |_| store.dialog.set(None)>
            <form on:submit=move |e| {
                e.prevent_default();
                if let Some(run) = on_submit {
                    run.run(());
                }
                store.dialog.set(None);
            }>
                <h2>{title}</h2>
                {children()}
            </form>
        </dialog>
    }
}

/// 送出後要做的事；錯誤是給使用者看的說明。
pub type Work = LocalBoxFuture<'static, Result<(), String>>;

/// 送出後等結果的對話框：成功才關閉，失敗時留著輸入的內容並說明原因。
#[component]
pub fn Sheet(
    title: &'static str,
    #[prop(default = "確定")] button: &'static str,
    #[prop(optional)] wide: bool,
    submit: Callback<(), Work>,
    children: Children,
) -> impl IntoView {
    let store = expect_context::<Store>();
    let dialog = NodeRef::<html::Dialog>::new();
    show_modal(dialog);
    let (error, busy) = (RwSignal::new(String::new()), RwSignal::new(false));
    let on_submit = move |e: web_sys::SubmitEvent| {
        e.prevent_default();
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let work = submit.run(());
        spawn_local(async move {
            let result = work.await;
            // 等的時候對話框可能已經關掉了。
            if busy.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(()) => store.dialog.set(None),
                Err(why) => error.set(why),
            }
            store.refresh();
        });
    };
    view! {
        <dialog node_ref=dialog class:wide=wide aria-label=title on:close=move |_| store.dialog.set(None)>
            <form on:submit=on_submit>
                <h2>{title}</h2>
                {children()}
                <Problem error/>
                <footer>
                    <button type="button" on:click=move |_| store.dialog.set(None)>"取消"</button>
                    <button class="primary" type="submit" aria-busy=move || busy.get().to_string()>{button}</button>
                </footer>
            </form>
        </dialog>
    }
}

/// 錯誤訊息；空的就不顯示。
#[component]
pub fn Problem(error: RwSignal<String>) -> impl IntoView {
    view! {
        <div role="alert">
            {move || Some(error.get()).filter(|e| !e.is_empty()).map(|text| view! {
                <p class="alert">{icon(icons::WARNING)}<span>{text}</span></p>
            })}
        </div>
    }
}

/// 依序送出；有一個失敗就停，回傳說明。
pub async fn send_all(store: Store, calls: Vec<(&'static str, Vec<(&'static str, String)>)>) -> Result<(), String> {
    for (path, params) in calls {
        let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
        api::post(path, &params).await.map_err(|failure| explain(store, failure))?;
    }
    Ok(())
}

/// 給使用者看的說明；登入過期時回到登入畫面。
pub fn explain(store: Store, failure: Failure) -> String {
    if matches!(failure, Failure::LoggedOut) {
        store.logged_out();
    }
    failure.message()
}

pub fn unique_id(name: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!("{name}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

/// 執行 qbt-rs 的那台電腦上的路徑：打到一個資料夾時，列出裡面有什麼可以選。`mode` 是 `dirs` 或 `all`。
pub fn path_input(value: RwSignal<String>, mode: &'static str) -> impl IntoView {
    let id = unique_id("paths");
    let found = RwSignal::new(Vec::<String>::new());
    let asked = StoredValue::new(String::new());
    let look = move || {
        let text = value.get_untracked();
        let folder = text.rfind(['/', '\\']).map(|end| text[..=end].to_string()).unwrap_or_default();
        if folder.is_empty() || asked.get_value() == folder {
            return;
        }
        asked.set_value(folder.clone());
        spawn_local(async move {
            let answer = api::get("app/getDirectoryContent", &[("dirPath", &folder), ("mode", mode)]).await;
            // 打到一半還不是資料夾：沒有建議，不用說。
            let list = answer.ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            if asked.try_get_value() == Some(folder) {
                found.set(list);
            }
        });
    };
    view! {
        <input
            list=id.clone() autocomplete="off" spellcheck="false" prop:value=value
            on:focus=move |_| look()
            on:input=move |e| { value.set(event_target_value(&e)); look(); }
        />
        <datalist id=id>{move || found.get().into_iter().map(|p| view! { <option value=p></option> }).collect_view()}</datalist>
    }
}

/// 分頁的方向鍵：回傳換到第幾個，焦點也移過去（按鈕的 id 是「名稱-第幾個」）。
pub fn tab_key(e: &web_sys::KeyboardEvent, at: usize, count: usize, name: &str) -> Option<usize> {
    let next = match e.key().as_str() {
        "ArrowRight" | "ArrowDown" => (at + 1) % count,
        "ArrowLeft" | "ArrowUp" => (at + count - 1) % count,
        "Home" => 0,
        "End" => count - 1,
        _ => return None,
    };
    e.prevent_default();
    if let Some(button) = document().get_element_by_id(&format!("{name}-{next}")) {
        let _ = button.unchecked_into::<web_sys::HtmlElement>().focus();
    }
    Some(next)
}

/// 一份 JSON 物件的表單：每個欄位直接改裡面的值。物件裡沒有的欄位不顯示（這個引擎不支援）。
#[derive(Clone, Copy)]
pub struct Fields(pub RwSignal<Object>);

impl Fields {
    pub fn has(self, name: &str) -> bool {
        self.0.with_untracked(|o| o.contains_key(name))
    }

    pub fn on(self, name: &str) -> bool {
        self.0.with(|o| o.get(name).and_then(Value::as_bool).unwrap_or(false))
    }

    pub fn text(self, name: &str) -> String {
        self.0.with(|o| match o.get(name) {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        })
    }

    pub fn set(self, name: &str, value: impl Into<Value>) {
        self.0.update(|o| {
            o.insert(name.into(), value.into());
        });
    }

    pub fn check(self, name: &'static str, label: &'static str) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        view! {
            <label class="check">
                <input
                    type="checkbox" prop:checked=move || self.on(name)
                    on:change=move |e| self.set(name, event_target_checked(&e))
                />{label}
            </label>
        }
        .into_any()
    }

    /// 整數；存的是 `scale` 倍（例如 KiB/s 存成 bytes/s）。打到一半不是數字時不存，送出時瀏覽器會擋。
    pub fn number(self, name: &'static str, label: &'static str, least: i64, scale: i64) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        let shown = self.0.with_untracked(|o| o.get(name).and_then(Value::as_i64).unwrap_or(0));
        let shown = if shown > 0 { (shown + scale - 1) / scale } else { shown.max(least) };
        let change = move |e| {
            if let Some(value) = event_target_value(&e).trim().parse::<i64>().ok().filter(|v| *v >= least) {
                self.set(name, Number::from(if value > 0 { value.saturating_mul(scale) } else { value }));
            }
        };
        view! {
            <label>{label}
                <input type="number" inputmode="numeric" required min=least value=shown on:input=change/>
            </label>
        }
        .into_any()
    }

    pub fn line(self, name: &'static str, label: &'static str) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        view! {
            <label>{label}
                <input prop:value=move || self.text(name) on:input=move |e| self.set(name, event_target_value(&e))/>
            </label>
        }
        .into_any()
    }

    pub fn lines(self, name: &'static str, label: &'static str) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        let text = untrack(|| self.text(name));
        view! {
            <label>{label}
                <textarea rows="4" spellcheck="false" on:input=move |e| self.set(name, event_target_value(&e))>{text}</textarea>
            </label>
        }
        .into_any()
    }

    pub fn path(self, name: &'static str, label: &'static str) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        let value = RwSignal::new(untrack(|| self.text(name)));
        Effect::new(move |_| {
            let text = value.get();
            if untrack(|| self.text(name)) != text {
                self.set(name, text);
            }
        });
        view! { <label>{label}{path_input(value, "dirs")}</label> }.into_any()
    }

    /// 幾個選一個；值是文字、數字或真假，都用 JSON 的寫法比對。
    pub fn select(self, name: &'static str, label: &'static str, options: Vec<(Value, String)>) -> AnyView {
        if !self.has(name) {
            return ().into_any();
        }
        let values: Vec<Value> = options.iter().map(|(v, _)| v.clone()).collect();
        let chosen = self.0.with_untracked(|o| values.iter().position(|v| o.get(name) == Some(v)));
        let change = move |e: web_sys::Event| {
            let index = event_target_value(&e).parse::<usize>().ok();
            if let Some(value) = index.and_then(|i| values.get(i)) {
                self.set(name, value.clone());
            }
        };
        view! {
            <label>{label}
                <select on:change=change>
                    {options.into_iter().enumerate().map(|(i, (_, text))| view! {
                        <option value=i selected=chosen == Some(i)>{text}</option>
                    }).collect_view()}
                </select>
            </label>
        }
        .into_any()
    }
}

pub fn heading(text: &'static str) -> impl IntoView {
    view! { <h3>{text}</h3> }
}

pub fn hint(text: &'static str) -> impl IntoView {
    view! { <p class="hint">{text}</p> }
}

/// 只讓人開啟網頁：別人給的網址可能是 `javascript:`。
pub fn is_web_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}
