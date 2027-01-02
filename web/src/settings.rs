// qbt-rs 網頁 — 程式的設定
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 欄位的名稱是 `app/preferences` 的名稱；只送出改過的。「執行外部程式」、網頁介面自己的設定與桌面視窗的外觀只能在
// 桌面程式改。

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{json, Value};

use qbt_core::model::share_limits::{ShareLimitAction, ShareLimitsMode};
use qbt_core::model::speed_schedule::ScheduleDays;
use qbt_core::web_api::{limits_mode, Object};

use crate::api;
use crate::forms::{heading, hint, path_input, send_all, tab_key, Fields, Sheet, Work};
use crate::icons::{self, icon};
use crate::store::Store;

const KIB: i64 = 1024;
const MIB: i64 = 1024 * 1024;

type Section = (&'static str, fn(Fields) -> AnyView);

const SECTIONS: [Section; 7] = [
    ("下載", downloads),
    ("連線", connection),
    ("速度", speed),
    ("BitTorrent", bittorrent),
    ("RSS", rss),
    ("搜尋", search),
    ("進階", advanced),
];

fn options<const N: usize>(list: [(Value, &str); N]) -> Vec<(Value, String)> {
    list.into_iter().map(|(value, label)| (value, label.to_string())).collect()
}

/// `name` 開著才能改的欄位。
fn when(f: Fields, name: &'static str, inside: impl IntoView + 'static) -> impl IntoView {
    view! { <fieldset disabled=move || !f.on(name)>{inside}</fieldset> }
}

fn downloads(f: Fields) -> AnyView {
    view! {
        {heading("新增 torrent 時")}
        {f.select("torrent_content_layout", "內容配置", options([
            (json!("Original"), "照原本的"), (json!("Subfolder"), "建立子資料夾"), (json!("NoSubfolder"), "不建立子資料夾"),
        ]))}
        {f.check("add_stopped_enabled", "不要自動開始")}
        {f.select("torrent_stop_condition", "停止條件", options([
            (json!("None"), "無"), (json!("MetadataReceived"), "收到 metadata 時"), (json!("FilesChecked"), "檔案檢查完成時"),
        ]))}
        {f.check("merge_trackers", "重複時合併 tracker 到已存在的 torrent")}
        {f.select("auto_delete_mode", "之後刪除 .torrent 檔", options([
            (json!(0), "不刪除"), (json!(1), "新增成功時刪除"), (json!(2), "不論有沒有成功都刪除"),
        ]))}
        {heading("磁碟上的檔案")}
        {f.check("preallocate_all", "預先配置所有檔案的磁碟空間")}
        {f.check("incomplete_files_ext", "未完成的檔案加上 .!qB 副檔名")}
        {f.check("use_unwanted_folder", "不下載的檔案放在 .unwanted 資料夾")}
        {heading("儲存管理")}
        {f.select("auto_tmm_enabled", "預設的 torrent 管理模式", options([(json!(false), "手動"), (json!(true), "自動")]))}
        {f.check("torrent_changed_tmm_enabled", "換分類時搬移 torrent（不勾選時改成手動管理）")}
        {f.check("save_path_changed_tmm_enabled", "預設路徑改變時搬移 torrent（不勾選時改成手動管理）")}
        {f.check("category_changed_tmm_enabled", "分類的路徑改變時搬移 torrent（不勾選時改成手動管理）")}
        {f.check("use_category_paths_in_manual_mode", "手動模式也使用分類的路徑")}
        {hint("只有自動管理的 torrent 會因為這些設定搬移；手動管理的檔案永遠留在原處。")}
        {heading("儲存位置")}
        {f.path("save_path", "預設儲存路徑")}
        {f.check("temp_path_enabled", "未完成的 torrent 放在另一個路徑")}
        {when(f, "temp_path_enabled", f.path("temp_path", "未完成的路徑"))}
        {heading("自動從這些資料夾加入 torrent")}
        {watched(f)}
        {heading("排除的檔名")}
        {f.check("excluded_file_names_enabled", "不下載符合這些名稱的檔案")}
        {when(f, "excluded_file_names_enabled", view! {
            {f.lines("excluded_file_names", "一行一個，可以用萬用字元 * ? [ ]")}
            {f.check("exclude_files_without_extension", "沒有副檔名的檔案也不下載")}
        })}
        {heading("電子郵件通知")}
        {f.check("mail_notification_enabled", "下載完成時寄信")}
        {when(f, "mail_notification_enabled", view! {
            {f.line("mail_notification_sender", "寄件人")}
            {f.line("mail_notification_email", "收件人（用「;」分開的各收到一封，用「,」分開的收到同一封）")}
            {f.line("mail_notification_smtp", "SMTP 伺服器")}
            {f.select("mail_notification_encryption_type", "加密", options([
                (json!("SMTPS"), "SMTPS"), (json!("STARTTLS"), "STARTTLS"), (json!("None"), "不加密"),
            ]))}
            {f.check("mail_notification_auth_enabled", "伺服器需要登入")}
            {when(f, "mail_notification_auth_enabled", view! {
                <div class="pair">
                    {f.line("mail_notification_username", "使用者名稱")}
                    {password(f, "mail_notification_password", "mail_notification_password_set")}
                </div>
            })}
            {hint("換了伺服器或改成不加密之後，要重新輸入密碼。")}
        })}
    }
    .into_any()
}

/// 密碼只能換新的，看不到現在的。
fn password(f: Fields, name: &'static str, is_set: &'static str) -> impl IntoView {
    let placeholder = if untrack(|| f.on(is_set)) { "已經設定，留空不變" } else { "" };
    view! {
        <label>"密碼"
            <input
                type="password" autocomplete="new-password" placeholder=placeholder
                on:input=move |e| match event_target_value(&e) {
                    empty if empty.is_empty() => f.0.update(|o| drop(o.remove(name))),
                    text => f.set(name, text),
                }
            />
        </label>
    }
}

/// 監視的資料夾：一列一個。
fn watched(f: Fields) -> impl IntoView {
    const NAME: &str = "watched_folders";
    #[derive(Clone, Copy)]
    struct Folder {
        id: usize,
        path: RwSignal<String>,
        recursive: RwSignal<bool>,
        save_path: RwSignal<String>,
        category: RwSignal<String>,
    }
    let store = expect_context::<Store>();
    let next = StoredValue::new(0);
    let make = move |v: &Value| {
        let text = |key: &str| RwSignal::new(v[key].as_str().unwrap_or_default().to_string());
        next.update_value(|n| *n += 1);
        Folder {
            id: next.get_value(),
            path: text("path"),
            recursive: RwSignal::new(v["recursive"].as_bool().unwrap_or(false)),
            save_path: text("save_path"),
            category: text("category"),
        }
    };
    let old = f.0.with_untracked(|o| o.get(NAME).and_then(Value::as_array).cloned().unwrap_or_default());
    let folders = RwSignal::new(old.iter().map(make).collect::<Vec<_>>());
    Effect::new(move |_| {
        let list: Vec<Value> = folders
            .get()
            .iter()
            .filter(|w| !w.path.get().trim().is_empty())
            .map(|w| {
                json!({
                    "path": w.path.get(), "recursive": w.recursive.get(),
                    "save_path": w.save_path.get(), "category": w.category.get(),
                })
            })
            .collect();
        if f.0.with_untracked(|o| o.get(NAME) != Some(&Value::from(list.clone()))) {
            f.set(NAME, list);
        }
    });
    let categories = store.labels.with_untracked(|l| l.categories.clone());
    let one = move |w: Folder| {
        let categories = categories.clone();
        view! {
            <div class="watched">
                <label>"資料夾"{path_input(w.path, "dirs")}</label>
                <label>"存到（留空用預設的）"{path_input(w.save_path, "dirs")}</label>
                <label>"分類"
                    <select on:change=move |e| w.category.set(event_target_value(&e))>
                        <option value="">"不分類"</option>
                        {categories.into_iter().map(|c| {
                            let (chosen, label) = (w.category.get_untracked() == c, c.clone());
                            view! { <option value=c selected=chosen>{label}</option> }
                        }).collect_view()}
                    </select>
                </label>
                <label class="check">
                    <input
                        type="checkbox" prop:checked=w.recursive
                        on:change=move |e| w.recursive.set(event_target_checked(&e))
                    />"包含子資料夾"
                </label>
                <button type="button" on:click=move |_| folders.update(|l| l.retain(|x| x.id != w.id))>
                    {icon(icons::CLOSE)}"不再監視"
                </button>
            </div>
        }
    };
    view! {
        <For each=move || folders.get() key=|w| w.id let:w>{one(w)}</For>
        <button type="button" class="start" on:click=move |_| folders.update(|l| l.push(make(&Value::Null)))>
            {icon(icons::PLUS)}"監視另一個資料夾"
        </button>
    }
}

fn connection(f: Fields) -> AnyView {
    view! {
        {f.select("bittorrent_protocol", "和使用者連線的協定", options([(json!(0), "TCP 和 μTP"), (json!(1), "只用 TCP")]))}
        {heading("監聽埠")}
        {f.number("listen_port", "連接埠（0 是每次隨機）", 0, 1)}
        {f.check("upnp", "使用 UPnP／NAT-PMP 在路由器上轉發連接埠")}
        {hint("協定與連接埠要重新啟動 qbt-rs 才會生效。")}
        {heading("連線限制（-1 是不限制）")}
        <div class="pair">
            {f.number("max_connec", "全部最多幾條連線", -1, 1)}
            {f.number("max_connec_per_torrent", "每個 torrent 最多幾條連線", -1, 1)}
        </div>
        <div class="pair">
            {f.number("max_uploads", "全部最多同時上傳給", -1, 1)}
            {f.number("max_uploads_per_torrent", "每個 torrent 最多同時上傳給", -1, 1)}
        </div>
        {heading("Proxy 伺服器")}
        {f.select("proxy_type", "類型", options([
            (json!("None"), "不使用"), (json!("SOCKS5"), "SOCKS5"), (json!("HTTP"), "HTTP"),
        ]))}
        <fieldset disabled=move || f.text("proxy_type") == "None">
            <div class="pair">{f.line("proxy_ip", "主機")}{f.number("proxy_port", "連接埠", 1, 1)}</div>
            {f.check("proxy_hostname_lookup", "透過 proxy 查詢主機名稱")}
            {f.check("proxy_auth_enabled", "需要登入")}
            {when(f, "proxy_auth_enabled", view! {
                <div class="pair">
                    {f.line("proxy_username", "使用者名稱")}{password(f, "proxy_password", "proxy_password_set")}
                </div>
            })}
            {f.check("proxy_bittorrent", "用於 BitTorrent")}
            {when(f, "proxy_bittorrent", f.check("proxy_peer_connections", "和使用者的連線也用"))}
            {f.check("proxy_rss", "用於 RSS")}
            {f.check("proxy_misc", "用於一般用途（搜尋、下載清單）")}
        </fieldset>
        {hint("換了主機或連接埠之後，要重新輸入密碼。用於 BitTorrent 的部分要重新啟動 qbt-rs 才會生效。")}
        {heading("IP 過濾")}
        {f.check("ip_filter_enabled", "使用過濾檔")}
        {when(f, "ip_filter_enabled", f.line("ip_filter_path", "過濾檔的路徑（.dat、.p2p、.p2b）"))}
        {f.lines("banned_IPs", "手動封鎖的 IP 位址，一行一個")}
    }
    .into_any()
}

/// 時間分成小時與分鐘兩個設定。
fn time(f: Fields, label: &'static str, hour: &'static str, minute: &'static str) -> impl IntoView {
    let part = |name: &str| f.0.with_untracked(|o| o.get(name).and_then(Value::as_i64).unwrap_or(0));
    let shown = format!("{:02}:{:02}", part(hour), part(minute));
    let change = move |e| {
        let text = event_target_value(&e);
        let mut parts = text.split(':').map(|p| p.parse::<i64>().ok());
        if let (Some(Some(h)), Some(Some(m))) = (parts.next(), parts.next()) {
            f.set(hour, h);
            f.set(minute, m);
        }
    };
    view! { <label>{label}<input type="time" required value=shown on:input=change/></label> }
}

fn speed(f: Fields) -> AnyView {
    let days = ScheduleDays::ALL.into_iter().map(|d| (json!(d.to_code()), d.label().to_string())).collect();
    view! {
        {heading("全域速率限制（KiB/s，0 是不限制）")}
        <div class="pair">{f.number("dl_limit", "下載", 0, KIB)}{f.number("up_limit", "上傳", 0, KIB)}</div>
        {heading("替代速率限制（KiB/s，0 是不限制）")}
        <div class="pair">{f.number("alt_dl_limit", "下載", 0, KIB)}{f.number("alt_up_limit", "上傳", 0, KIB)}</div>
        {f.check("scheduler_enabled", "排程使用替代速率限制")}
        {when(f, "scheduler_enabled", view! {
            <div class="pair">
                {time(f, "從", "schedule_from_hour", "schedule_from_min")}
                {time(f, "到", "schedule_to_hour", "schedule_to_min")}
            </div>
            {f.select("scheduler_days", "哪幾天", days)}
            {hint("依執行 qbt-rs 的電腦的時間；結束早於開始時表示跨過午夜。")}
        })}
        {heading("套用範圍")}
        {f.check("limit_utp_rate", "μTP 的連線也限制")}
        {f.check("limit_lan_peers", "區域網路裡的使用者也限制")}
    }
    .into_any()
}

fn bittorrent(f: Fields) -> AnyView {
    let modes = [ShareLimitsMode::MatchAny, ShareLimitsMode::MatchAll].map(|m| (json!(limits_mode(m)), m.label()));
    let actions = ShareLimitAction::CHOICES.map(|a| (json!(a.to_code()), a.label()));
    view! {
        {heading("隱私")}
        {f.check("dht", "啟用 DHT 尋找更多使用者")}
        {f.check("pex", "啟用 PeX 和使用者交換名單")}
        {f.check("lsd", "啟用 LSD 尋找區域網路裡的使用者")}
        {f.select("encryption", "加密", options([(json!(0), "允許加密"), (json!(1), "要求加密"), (json!(2), "停用加密")]))}
        {f.check("anonymous_mode", "匿名模式")}
        {hint("這一區要重新啟動 qbt-rs 才會生效。")}
        {heading("佇列")}
        {f.check("queueing_enabled", "啟用 torrent 佇列")}
        {when(f, "queueing_enabled", view! {
            {f.number("max_active_downloads", "最多同時下載", -1, 1)}
            {f.number("max_active_uploads", "最多同時上傳", -1, 1)}
            {f.number("max_active_torrents", "最多同時執行", -1, 1)}
            {hint("-1 是不限制。「強制開始」的不受佇列限制。")}
        })}
        {heading("做種限制")}
        {limit(f, "max_ratio_enabled", "max_ratio", "分享率達到", "0.01", 1.0)}
        {limit(f, "max_seeding_time_enabled", "max_seeding_time", "做種時間達到（分鐘）", "1", 1440.0)}
        {limit(f, "max_inactive_seeding_time_enabled", "max_inactive_seeding_time", "不活動做種時間達到（分鐘）", "1", 1440.0)}
        {f.select("share_limits_mode", "條件", options(modes))}
        {f.select("max_ratio_act", "達到時", options(actions))}
        {heading("自動新增 tracker")}
        {f.check("add_trackers_enabled", "把這些 tracker 加到之後新增的 torrent")}
        {when(f, "add_trackers_enabled", f.lines("add_trackers", "一行一個網址，空白行分隔層級"))}
        {f.check("add_trackers_from_url_enabled", "從網址下載清單")}
        {when(f, "add_trackers_from_url_enabled", f.line("add_trackers_url", "清單的網址"))}
    }
    .into_any()
}

/// 開關加上數值。
fn limit(
    f: Fields,
    switch: &'static str,
    name: &'static str,
    label: &'static str,
    step: &'static str,
    usual: f64,
) -> impl IntoView {
    f.has(name).then(|| {
        let now = f.0.with_untracked(|o| o.get(name).and_then(Value::as_f64)).filter(|v| *v >= 0.0).unwrap_or(usual);
        let value = RwSignal::new(now);
        let number = move || match step {
            "1" => json!(value.get_untracked() as i64),
            _ => json!(value.get_untracked()),
        };
        let typed = move |e| {
            if let Ok(new) = event_target_value(&e).parse::<f64>() {
                value.set(new);
                f.set(name, number());
            }
        };
        view! {
            <div class="pair">
                <label class="check">
                    <input
                        type="checkbox" prop:checked=move || f.on(switch)
                        on:change=move |e| {
                            f.set(switch, event_target_checked(&e));
                            f.set(name, number());
                        }
                    />{label}
                </label>
                <input
                    type="number" inputmode="decimal" aria-label=label min="0" step=step required value=now
                    disabled=move || !f.on(switch)
                    on:input=typed
                />
            </div>
        }
    })
}

fn rss(f: Fields) -> AnyView {
    view! {
        {f.check("rss_processing_enabled", "啟用 RSS feed 抓取")}
        {f.number("rss_refresh_interval", "更新間隔（分鐘）", 1, 1)}
        {f.number("rss_fetch_delay", "同一個網站隔幾秒才抓下一個", 0, 1)}
        {f.number("rss_max_articles_per_feed", "每個 feed 最多保留幾篇文章（0 是不限制）", 0, 1)}
        {heading("自動下載")}
        {f.check("rss_auto_downloading_enabled", "啟用 RSS torrent 自動下載")}
        {f.check("rss_download_repack_proper_episodes", "也下載 REPACK／PROPER 的集數")}
        {f.lines("rss_smart_episode_filters", "聰明集數篩選的正規表示式，一行一個")}
    }
    .into_any()
}

fn search(f: Fields) -> AnyView {
    view! {
        {f.number("search_history_length", "保留幾筆搜尋紀錄（0 到 99）", 0, 1)}
        {f.check("search_store_tabs", "記住開著的搜尋，下次啟動時恢復")}
        {when(f, "search_store_tabs", f.check("search_store_results", "連同搜尋結果一起記住"))}
    }
    .into_any()
}

fn advanced(f: Fields) -> AnyView {
    view! {
        {f.check("recheck_completed_torrents", "完成時重新檢查 torrent")}
        {f.number("torrent_file_size_limit", ".torrent 檔大小上限（MiB）", 1, MIB)}
        {f.number("max_active_checking_torrents", "最多同時檢查幾個 torrent", 1, 1)}
        {f.check("announce_to_all_tiers", "向所有層級宣告")}
        {f.check("announce_to_all_trackers", "向同一層的所有 tracker 宣告")}
        {f.check("resolve_peer_countries", "解析使用者的國家／地區")}
        {hint("「執行外部程式」、網頁介面與桌面視窗的設定，為了安全只能在桌面程式的「設定」修改。")}
    }
    .into_any()
}

#[component]
pub fn Settings() -> impl IntoView {
    let store = expect_context::<Store>();
    let loaded = RwSignal::new(None::<Object>);
    spawn_local(async move {
        match api::get("app/preferences", &[]).await {
            Ok(Value::Object(all)) => drop(loaded.try_set(Some(all))),
            Ok(_) => {}
            Err(failure) => {
                store.dialog.set(None);
                store.fail(failure);
            }
        }
    });
    move || {
        loaded.get().map(|all| {
            let before = StoredValue::new(all.clone());
            let fields = Fields(RwSignal::new(all));
            let at = RwSignal::new(0);
            let submit = Callback::new(move |()| -> Work {
                let changed: Object = before.with_value(|old| {
                    fields.0.with_untracked(|now| {
                        let new = now.iter().filter(|(name, value)| old.get(*name) != Some(value));
                        new.map(|(name, value)| (name.clone(), value.clone())).collect()
                    })
                });
                if changed.is_empty() {
                    return Box::pin(async { Ok(()) });
                }
                let json = Value::Object(changed).to_string();
                Box::pin(send_all(store, vec![("app/setPreferences", vec![("json", json)])]))
            });
            let keys = move |e: web_sys::KeyboardEvent| {
                if let Some(next) = tab_key(&e, at.get_untracked(), SECTIONS.len(), "settings") {
                    at.set(next);
                }
            };
            view! {
                <Sheet title="設定" button="完成" wide=true submit>
                    <div class="settings">
                        <div role="tablist" aria-label="設定的分類" on:keydown=keys>
                            {SECTIONS.iter().enumerate().map(|(i, (label, _))| view! {
                                <button
                                    type="button" id=format!("settings-{i}") role="tab" aria-controls="settings-panel"
                                    aria-selected=move || (at.get() == i).to_string()
                                    tabindex=move || if at.get() == i { "0" } else { "-1" }
                                    on:click=move |_| at.set(i)
                                >{*label}</button>
                            }).collect_view()}
                        </div>
                        <div id="settings-panel" role="tabpanel" class="scroll">
                            {move || SECTIONS[at.get()].1(fields)}
                        </div>
                    </div>
                </Sheet>
            }
        })
    }
}
