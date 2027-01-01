// qbt-rs 網頁 — 登入
// SPDX-License-Identifier: GPL-3.0-or-later

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::store::{Session, Store};
use crate::{api, icons};

#[component]
pub fn Login() -> impl IntoView {
    let store = expect_context::<Store>();
    let (name, password) = (NodeRef::<html::Input>::new(), NodeRef::<html::Input>::new());
    let (busy, error) = (RwSignal::new(false), RwSignal::new(String::new()));
    Effect::new(move |_| {
        if let Some(input) = name.get() {
            let _ = input.focus();
        }
    });
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let (Some(name), Some(field)) = (name.get(), password.get()) else {
            return;
        };
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        spawn_local(async move {
            match api::login(&name.value(), &field.value()).await {
                Ok(()) => {
                    store.session.set(Session::Unknown);
                    store.refresh();
                }
                Err(text) => {
                    busy.set(false);
                    error.set(text);
                    field.set_value("");
                    let _ = field.focus();
                }
            }
        });
    };
    view! {
        <main class="center">
            <form class="card" on:submit=submit>
                <h1>"qbt-rs"</h1>
                <label>"帳號"<input node_ref=name name="username" autocomplete="username" required/></label>
                <label>"密碼"
                    <input node_ref=password name="password" type="password" autocomplete="current-password" required/>
                </label>
                <div role="alert">
                    {move || Some(error.get()).filter(|e| !e.is_empty()).map(|text| view! {
                        <p class="alert">{icons::icon(icons::WARNING)}<span>{text}</span></p>
                    })}
                </div>
                <button class="primary" type="submit" aria-busy=move || busy.get().to_string()>
                    {move || if busy.get() { "登入中…" } else { "登入" }}
                </button>
            </form>
        </main>
    }
}
