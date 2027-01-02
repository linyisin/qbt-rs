// qbt-rs 網頁 — torrent 選項、分享限制、分類的設定
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 規則同桌面：可以一次改好幾個 torrent，只送出改過的欄位；不一致的核取方塊是「不確定」，輸入框是空的。

use leptos::prelude::*;
use serde_json::Value;

use qbt_core::model::share_limits::{Limit, ShareLimitAction, ShareLimits, ShareLimitsMode};
use qbt_core::web_api::{self, limit_action, limits_mode, minutes_limit, ratio_limit};

use crate::dialogs::Dialog;
use crate::forms::{heading, hint, path_input, send_all, Sheet, Work};
use crate::store::{Row, Store};

type Params = Vec<(&'static str, String)>;

/// 一項限制：`choice` 是 -2（預設）、-1（不限制）或 set（用 `value`）。
#[derive(Clone, Copy)]
struct Field {
    label: &'static str,
    param: &'static str,
    step: &'static str,
    choice: RwSignal<String>,
    value: RwSignal<String>,
}

#[derive(Clone, Copy)]
pub struct LimitFields {
    fields: [Field; 3],
    mode: RwSignal<String>,
    action: RwSignal<String>,
}

fn field<T: ToString>(
    label: &'static str,
    param: &'static str,
    step: &'static str,
    limit: Limit<T>,
    code: String,
    usual: &str,
) -> Field {
    let (choice, value) = match limit {
        Limit::Set(value) => ("set".to_string(), value.to_string()),
        _ => (code, usual.to_string()),
    };
    Field { label, param, step, choice: RwSignal::new(choice), value: RwSignal::new(value) }
}

impl LimitFields {
    pub fn new(l: &ShareLimits) -> Self {
        LimitFields {
            fields: [
                field("分享率", "ratioLimit", "0.01", l.ratio, ratio_limit(l.ratio).to_string(), "1"),
                field(
                    "做種時間（分鐘）",
                    "seedingTimeLimit",
                    "1",
                    l.seeding_minutes,
                    minutes_limit(l.seeding_minutes).to_string(),
                    "1440",
                ),
                field(
                    "不活動做種時間（分鐘）",
                    "inactiveSeedingTimeLimit",
                    "1",
                    l.inactive_minutes,
                    minutes_limit(l.inactive_minutes).to_string(),
                    "1440",
                ),
            ],
            mode: RwSignal::new(limits_mode(l.mode).into()),
            action: RwSignal::new(limit_action(l.action).into()),
        }
    }

    pub fn params(self) -> Params {
        let one = |f: &Field| {
            let choice = f.choice.get_untracked();
            (f.param, if choice == "set" { f.value.get_untracked() } else { choice })
        };
        let mut all: Params = self.fields.iter().map(one).collect();
        all.push(("shareLimitsMode", self.mode.get_untracked()));
        all.push(("shareLimitAction", self.action.get_untracked()));
        all
    }

    pub fn view(self) -> impl IntoView {
        let row = |f: Field| {
            let set = move || f.choice.get() == "set";
            view! {
                <div class="pair">
                    <label>{f.label}
                        <select prop:value=f.choice on:change=move |e| f.choice.set(event_target_value(&e))>
                            {[("-2", "預設"), ("-1", "不限制"), ("set", "設定為")].map(|(value, label)| view! {
                                <option value=value selected=f.choice.get_untracked() == value>{label}</option>
                            })}
                        </select>
                    </label>
                    <label><span class="hidden">{f.label}"的數值"</span>
                        <input
                            type="number" inputmode="decimal" min="0" step=f.step required=set disabled=move || !set()
                            prop:value=f.value on:input=move |e| f.value.set(event_target_value(&e))
                        />
                    </label>
                </div>
            }
        };
        let option = |chosen: RwSignal<String>, value: &'static str, label: &'static str| {
            view! { <option value=value selected=chosen.get_untracked() == value>{label}</option> }
        };
        view! {
            {self.fields.map(row)}
            <div class="pair">
                <label>"條件"
                    <select on:change=move |e| self.mode.set(event_target_value(&e))>
                        {[ShareLimitsMode::Default, ShareLimitsMode::MatchAny, ShareLimitsMode::MatchAll]
                            .map(|m| option(self.mode, limits_mode(m), m.label()))}
                    </select>
                </label>
                <label>"達到時"
                    <select on:change=move |e| self.action.set(event_target_value(&e))>
                        {std::iter::once(ShareLimitAction::Default).chain(ShareLimitAction::CHOICES)
                            .map(|a| option(self.action, limit_action(a), a.label())).collect_view()}
                    </select>
                </label>
            </div>
        }
    }
}

fn same<T: PartialEq>(rows: &[Row], value: impl Fn(&Row) -> T) -> Option<T> {
    let first = value(rows.first()?);
    rows.iter().all(|r| value(r) == first).then_some(first)
}

pub fn share_limits(store: Store) {
    if !store.selected_rows().is_empty() {
        store.dialog.set(Some(Dialog::ShareLimits));
    }
}

pub fn torrent(store: Store) {
    if !store.selected_rows().is_empty() {
        store.dialog.set(Some(Dialog::TorrentOptions));
    }
}

#[component]
pub fn ShareLimitsDialog() -> impl IntoView {
    let store = expect_context::<Store>();
    let limits = LimitFields::new(&same(&store.selected_rows(), |t| t.share_limits).unwrap_or_default());
    let hashes = store.hashes();
    let submit = Callback::new(move |()| -> Work {
        let mut params = limits.params();
        params.push(("hashes", hashes.clone()));
        Box::pin(send_all(store, vec![("torrents/setShareLimits", params)]))
    });
    view! {
        <Sheet title="分享限制" submit>
            {limits.view()}
            {hint("「預設」用分類或全域的設定。只檢查已下載完的 torrent；「強制開始」的不受限制。")}
        </Sheet>
    }
}

/// 核取方塊；`None` 是選取的 torrent 不一致。
fn mixed(label: &'static str, value: RwSignal<Option<bool>>) -> impl IntoView {
    view! {
        <label class="check">
            <input
                type="checkbox" prop:checked=move || value.get() == Some(true) prop:indeterminate=move || value.get().is_none()
                on:change=move |e| value.set(Some(event_target_checked(&e)))
            />{label}
        </label>
    }
}

fn kib(bytes: u64) -> String {
    bytes.div_ceil(1024).to_string()
}

#[component]
pub fn TorrentOptions() -> impl IntoView {
    let store = expect_context::<Store>();
    let rows = store.selected_rows();
    let flag = |get: fn(&Row) -> bool| {
        let first = same(&rows, get);
        (first, RwSignal::new(first))
    };
    let line = |get: fn(&Row) -> String| {
        let first = same(&rows, get).unwrap_or_default();
        (first.clone(), RwSignal::new(first))
    };
    let auto = flag(|t| t.auto_managed);
    let save_path = line(|t| t.save_path.clone());
    let use_other = flag(|t| !t.download_path.is_empty());
    let other_path = line(|t| t.download_path.clone());
    let category = line(|t| t.category.clone());
    let category_mixed = same(&rows, |t| t.category.clone()).is_none();
    let down = line(|t| kib(t.download_limit));
    let up = line(|t| kib(t.upload_limit));
    let (sequential, ends) = (flag(|t| t.sequential), flag(|t| t.first_last_piece));
    let ways = [
        ("停用 DHT", "dhtDisabled", flag(|t| t.dht_disabled)),
        ("停用 PeX", "pexDisabled", flag(|t| t.pex_disabled)),
        ("停用 LSD", "lsdDisabled", flag(|t| t.lsd_disabled)),
    ];
    let private = rows.iter().any(|t| t.is_private);
    let limits_before = same(&rows, |t| t.share_limits).unwrap_or_default();
    let limits = LimitFields::new(&limits_before);
    let untouched = StoredValue::new(limits.params());
    let categories = store.labels.with_untracked(|l| l.categories.clone());
    let chosen = category.0.clone();
    let hashes = store.hashes();
    let (down_now, up_now) = (down.1, up.1);
    let submit = Callback::new(move |()| -> Work {
        let hash = |name: &'static str| (name, hashes.clone());
        let mut calls: Vec<(&'static str, Params)> = Vec::new();
        let changed = |(before, now): &(Option<bool>, RwSignal<Option<bool>>)| {
            let now = now.get_untracked();
            now.filter(|_| now != *before)
        };
        if let Some(on) = changed(&auto) {
            calls.push(("torrents/setAutoManagement", vec![hash("hashes"), ("enable", on.to_string())]));
        }
        let new_category = category.1.get_untracked();
        if new_category != category.0 && !(category_mixed && new_category.is_empty()) {
            calls.push(("torrents/setCategory", vec![hash("hashes"), ("category", new_category)]));
        }
        if auto.1.get_untracked() != Some(true) {
            let path = save_path.1.get_untracked();
            if path != save_path.0 && !path.trim().is_empty() {
                calls.push(("torrents/setSavePath", vec![hash("id"), ("path", path)]));
            }
            let path = other_path.1.get_untracked();
            match use_other.1.get_untracked() {
                Some(false) if use_other.0 != Some(false) => {
                    calls.push(("torrents/setDownloadPath", vec![hash("id"), ("path", String::new())]));
                }
                Some(true) if !path.trim().is_empty() && (path != other_path.0 || use_other.0 != Some(true)) => {
                    calls.push(("torrents/setDownloadPath", vec![hash("id"), ("path", path)]));
                }
                _ => {}
            }
        }
        for (api, (before, now)) in [("torrents/setDownloadLimit", &down), ("torrents/setUploadLimit", &up)] {
            let now = now.get_untracked();
            if let Some(kib) = now.trim().parse::<u64>().ok().filter(|_| now != *before) {
                calls.push((api, vec![hash("hashes"), ("limit", kib.saturating_mul(1024).to_string())]));
            }
        }
        // 這兩個功能是切換：只送還不是那個值的。
        let rows = store.selected_rows();
        for (api, field, get) in [
            ("torrents/toggleSequentialDownload", &sequential, (|t| t.sequential) as fn(&Row) -> bool),
            ("torrents/toggleFirstLastPiecePrio", &ends, |t| t.first_last_piece),
        ] {
            if let Some(on) = changed(field) {
                let others: Vec<_> = rows.iter().filter(|t| get(t) != on).map(|t| t.id.0.clone()).collect();
                calls.push((api, vec![("hashes", others.join("|"))]));
            }
        }
        let ways: Params = ways.iter().filter_map(|(_, param, f)| Some((*param, changed(f)?.to_string()))).collect();
        if !ways.is_empty() {
            calls.push(("torrents/setPeerDiscovery", ways.into_iter().chain([hash("hashes")]).collect()));
        }
        let now = limits.params();
        if now != untouched.get_value() {
            calls.push(("torrents/setShareLimits", now.into_iter().chain([hash("hashes")]).collect()));
        }
        Box::pin(send_all(store, calls))
    });
    let managed = move || auto.1.get() == Some(true);
    let other_off = move || managed() || use_other.1.get() != Some(true);
    let rate = |label: &'static str, value: RwSignal<String>| {
        view! {
            <label>{label}
                <input
                    type="number" inputmode="numeric" min="0" prop:value=value
                    on:input=move |e| value.set(event_target_value(&e))
                />
            </label>
        }
    };
    view! {
        <Sheet title="Torrent 選項" wide=true submit>
            <div class="scroll">
                {heading("儲存位置")}
                {mixed("自動 torrent 管理（路徑由分類決定）", auto.1)}
                <label>"分類"
                    <select on:change=move |e| category.1.set(event_target_value(&e))>
                        <option value="">{if category_mixed { "（不一致，不變更）" } else { "不分類" }}</option>
                        {categories.into_iter().map(|c| {
                            let (selected, label) = (c == chosen, c.clone());
                            view! { <option value=c selected=selected>{label}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <fieldset disabled=managed>
                    <label>"儲存路徑"{path_input(save_path.1, "dirs")}</label>
                    {mixed("未完成的放在另一個路徑", use_other.1)}
                    <fieldset disabled=other_off><label>"未完成的路徑"{path_input(other_path.1, "dirs")}</label></fieldset>
                </fieldset>
                {heading("速率限制")}
                <div class="pair">{rate("下載（KiB/s）", down_now)}{rate("上傳（KiB/s）", up_now)}</div>
                {hint("0 是不限制；不會超過全域的限制。")}
                {heading("分享限制")}
                {limits.view()}
                {heading("其他")}
                {mixed("依順序下載", sequential.1)}
                {mixed("先下載第一和最後一塊", ends.1)}
                <fieldset disabled=private>{ways.map(|(label, _, f)| mixed(label, f.1))}</fieldset>
                {private.then(|| hint("選取的有私人 torrent：私人 torrent 本來就不用 DHT、PeX、LSD，不能更改。"))}
            </div>
        </Sheet>
    }
}

/// 分類的路徑與分享限制。
#[component]
pub fn CategoryOptions(name: String) -> impl IntoView {
    let store = expect_context::<Store>();
    let fields = store.category(&name);
    let save_path = RwSignal::new(fields.get("savePath").and_then(Value::as_str).unwrap_or_default().to_string());
    let (other, other_path) = match fields.get("download_path") {
        Some(Value::String(path)) => ("true", path.clone()),
        Some(Value::Bool(false)) => ("false", String::new()),
        _ => ("", String::new()),
    };
    let (other, other_path) = (RwSignal::new(other.to_string()), RwSignal::new(other_path));
    let limits = LimitFields::new(&web_api::share_limits(&fields));
    let title = name.clone();
    let submit = Callback::new(move |()| -> Work {
        let mut params = limits.params();
        params.extend([
            ("category", name.clone()),
            ("savePath", save_path.get_untracked()),
            ("downloadPathEnabled", other.get_untracked()),
            ("downloadPath", other_path.get_untracked()),
        ]);
        Box::pin(send_all(store, vec![("torrents/editCategory", params)]))
    });
    view! {
        <Sheet title="編輯分類" submit>
            <p>"分類："<strong>{title}</strong></p>
            <label>"儲存路徑"{path_input(save_path, "dirs")}</label>
            {hint("留空時用上層分類或預設的路徑，後面接分類名稱。")}
            <label>"未完成的 torrent 放在另一個路徑"
                <select on:change=move |e| other.set(event_target_value(&e))>
                    {[("", "預設"), ("true", "是"), ("false", "否")].map(|(value, label)| view! {
                        <option value=value selected=other.get_untracked() == value>{label}</option>
                    })}
                </select>
            </label>
            <fieldset disabled=move || other.get() != "true">
                <label>"未完成的路徑"{path_input(other_path, "dirs")}</label>
            </fieldset>
            {heading("分享限制")}
            {limits.view()}
        </Sheet>
    }
}
