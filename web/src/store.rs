// qbt-rs 網頁 — 手上的資料與畫面的狀態
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;

use futures::channel::mpsc::{unbounded, UnboundedSender};
use futures::future::select;
use futures::StreamExt;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use qbt_core::format::UnitSystem;
use qbt_core::model::{tracker_host_of, Column, SortSpec, StatusFilter, TorrentFilter, TorrentId, TorrentSnapshot};
use qbt_core::size;
use qbt_core::web_api::{Mirror, Object, Server, Statistics};

use crate::api::{self, Failure};
use crate::dialogs::Dialog;
use crate::menu::MenuKind;

/// 多久同步一次（毫秒），同伺服器建議的 `refresh_interval`。
const INTERVAL: u32 = 1500;
/// 隔幾次重算和現在時間有關的欄位（最後活動）。
const REFRESH_EVERY: u32 = 20;
pub const UNITS: UnitSystem = UnitSystem::Binary;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Unknown,
    LoggedOut,
    LoggedIn,
}

/// 主要的分頁，同桌面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Transfers,
    Search,
    Rss,
}

/// 側欄的清單。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Labels {
    pub categories: Vec<String>,
    pub tags: Vec<String>,
    /// tracker 的主機 → torrent 編號。
    pub trackers: BTreeMap<String, HashSet<TorrentId>>,
}

pub type Row = Arc<TorrentSnapshot>;

/// 顯示的欄位與寬度。
#[derive(Clone, Debug, PartialEq)]
pub struct Columns(pub Vec<(Column, f32)>);

impl Columns {
    fn load() -> Self {
        let saved = storage().and_then(|s| s.get_item("columns").ok().flatten()).unwrap_or_default();
        let one = |part: &str| {
            let (index, width) = part.split_once(':')?;
            let width: f32 = width.parse().ok()?;
            Some((*Column::ALL.get(index.parse::<usize>().ok()?)?, width.clamp(size::COLUMN_MIN_WIDTH, 2000.0)))
        };
        let list: Vec<_> = saved.split(',').filter_map(one).collect();
        if list.iter().any(|(c, _)| *c == Column::Name) {
            return Columns(list);
        }
        let all = Column::ALL.into_iter().filter(|c| c.default_visible());
        Columns(all.map(|c| (c, size::column_width(c))).collect())
    }

    fn save(&self) {
        let text: Vec<_> = self.0.iter().map(|(c, width)| format!("{}:{width}", c.index())).collect();
        save("columns", &text.join(","));
    }

    /// 加回來的放在原本的順序。
    pub fn toggle(&mut self, column: Column) {
        match self.0.iter().position(|(c, _)| *c == column) {
            Some(i) if column.can_hide() => drop(self.0.remove(i)),
            Some(_) => {}
            None => {
                let at = self.0.iter().position(|(c, _)| *c > column).unwrap_or(self.0.len());
                self.0.insert(at, (column, size::column_width(column)));
            }
        }
    }
}

fn storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

pub fn load(name: &str) -> String {
    storage().and_then(|s| s.get_item(name).ok().flatten()).unwrap_or_default()
}

/// 只是這個瀏覽器的顯示偏好；存不了（例如無痕模式）就算了。
pub fn save(name: &str, value: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(name, value);
    }
}

pub fn now() -> i64 {
    (js_sys::Date::now() / 1000.0) as i64
}

#[derive(Clone, Copy)]
pub struct Store {
    pub session: RwSignal<Session>,
    pub offline: RwSignal<bool>,
    pub torrents: RwSignal<HashMap<String, Row>>,
    pub labels: RwSignal<Labels>,
    pub server: RwSignal<Server>,
    /// 最近的（下載, 上傳）速率，速度圖用。
    pub history: RwSignal<VecDeque<(u64, u64)>>,
    /// 每次同步加一：詳細面板跟著更新。
    pub tick: RwSignal<u32>,

    pub filter: RwSignal<TorrentFilter>,
    /// 側欄選的 tracker 主機；編號清單會變，所以記主機，用到時再查。
    pub tracker: RwSignal<Option<String>>,
    pub search: RwSignal<String>,
    pub sort: RwSignal<SortSpec>,
    pub columns: RwSignal<Columns>,
    /// 篩選、排序之後的清單。
    pub rows: Memo<Vec<Row>>,

    pub selected: RwSignal<BTreeSet<String>>,
    /// 鍵盤游標所在的列，也是詳細面板顯示的 torrent。
    pub cursor: RwSignal<Option<String>>,
    /// 按住 Shift 選取時的起點。
    pub anchor: RwSignal<Option<String>>,

    pub narrow: RwSignal<bool>,
    pub sidebar_open: RwSignal<bool>,
    pub details_open: RwSignal<bool>,
    pub dialog: RwSignal<Option<Dialog>>,
    /// 開著的選單與它的位置。
    pub menu: RwSignal<Option<(MenuKind, f64, f64)>>,
    pub page: RwSignal<Page>,
    pub error: RwSignal<Option<String>>,
    /// 念給螢幕閱讀器聽的通知。
    pub notice: RwSignal<String>,

    mirror: StoredValue<Mirror>,
    wake: StoredValue<Option<UnboundedSender<()>>>,
    /// 登出過幾次：登出之前送的要求，回應不能再用。
    logouts: StoredValue<u32>,
}

fn visible(torrents: &HashMap<String, Row>, filter: &TorrentFilter, search: &str, sort: SortSpec) -> Vec<Row> {
    let words: Vec<String> = search.split_whitespace().map(str::to_lowercase).collect();
    let matches = |t: &TorrentSnapshot| {
        let name = if words.is_empty() { String::new() } else { t.name.to_lowercase() };
        filter.matches(t) && words.iter().all(|w| name.contains(w))
    };
    let mut rows: Vec<Row> = torrents.values().filter(|t| matches(t)).cloned().collect();
    rows.sort_unstable_by(|a, b| sort.ordering(a, b).then_with(|| a.id.cmp(&b.id)));
    rows
}

impl Store {
    pub fn new() -> Self {
        let torrents = RwSignal::new(HashMap::new());
        let filter = RwSignal::new(TorrentFilter::default());
        let labels = RwSignal::new(Labels::default());
        let tracker = RwSignal::new(None::<String>);
        let in_tracker = Memo::new(move |_| {
            let host = tracker.get()?;
            Some(labels.with(|l| l.trackers.get(&host).cloned().unwrap_or_default()))
        });
        let search = RwSignal::new(String::new());
        let sort = RwSignal::new(load_sort());
        let columns = RwSignal::new(Columns::load());
        let narrow = is_narrow();
        Effect::new(move |_| columns.with(Columns::save));
        Effect::new(move |_| save_sort(sort.get()));
        Store {
            session: RwSignal::new(Session::Unknown),
            offline: RwSignal::new(false),
            torrents,
            labels,
            server: RwSignal::default(),
            history: RwSignal::default(),
            tick: RwSignal::new(0),
            filter,
            tracker,
            search,
            sort,
            columns,
            rows: Memo::new(move |_| {
                let filter = TorrentFilter { id_set: in_tracker.get(), ..filter.get() };
                torrents.with(|t| search.with(|text| visible(t, &filter, text, sort.get())))
            }),
            selected: RwSignal::default(),
            cursor: RwSignal::new(None),
            anchor: RwSignal::new(None),
            narrow: RwSignal::new(narrow),
            sidebar_open: RwSignal::new(!narrow),
            details_open: RwSignal::new(!narrow),
            dialog: RwSignal::new(None),
            menu: RwSignal::new(None),
            page: RwSignal::new(Page::Transfers),
            error: RwSignal::new(None),
            notice: RwSignal::default(),
            mirror: StoredValue::new(Mirror::default()),
            wake: StoredValue::new(None),
            logouts: StoredValue::new(0),
        }
    }

    /// 開始同步。
    pub fn start(self) {
        let (sender, mut wake) = unbounded();
        self.wake.set_value(Some(sender));
        spawn_local(async move {
            loop {
                let wanted = self.session.get_untracked() != Session::LoggedOut;
                // 看不到的分頁不用更新；回來時會馬上同步。
                if wanted && !document().hidden() {
                    self.sync().await;
                }
                while wake.try_recv().is_ok() {}
                select(TimeoutFuture::new(INTERVAL), wake.next()).await;
            }
        });
    }

    /// 馬上同步一次。
    pub fn refresh(self) {
        self.wake.with_value(|wake| {
            if let Some(wake) = wake {
                let _ = wake.unbounded_send(());
            }
        });
    }

    async fn sync(self) {
        let rid = self.mirror.with_value(|m| m.rid).to_string();
        let logouts = self.logouts.get_value();
        let answer = api::get("sync/maindata", &[("rid", &rid)]).await;
        if self.logouts.get_value() != logouts {
            return;
        }
        match answer {
            Ok(Value::Object(answer)) => {
                self.offline.set(false);
                self.apply(&answer);
                if self.session.get_untracked() != Session::LoggedIn {
                    self.session.set(Session::LoggedIn);
                }
            }
            Err(Failure::LoggedOut) => self.logged_out(),
            // 程式關掉或網路斷了：留著原本的畫面，說明連不上。
            _ => self.offline.set(true),
        }
    }

    /// 清掉手上的資料，顯示登入畫面。
    pub fn logged_out(self) {
        self.logouts.update_value(|n| *n += 1);
        self.mirror.set_value(Mirror::default());
        self.torrents.update(HashMap::clear);
        self.select(None);
        self.dialog.set(None);
        self.menu.set(None);
        self.offline.set(false);
        self.session.set(Session::LoggedOut);
    }

    fn apply(self, answer: &qbt_core::web_api::Object) {
        let mut update = Default::default();
        self.mirror.update_value(|m| update = m.apply(answer, now()));
        let refresh = self.tick.get_untracked().is_multiple_of(REFRESH_EVERY)
            && self.columns.with_untracked(|c| c.0.iter().any(|(c, _)| *c == Column::LastActivity));
        if refresh {
            self.mirror.with_value(|m| update.changed = m.all(now()));
        }
        if update.full || !update.changed.is_empty() || !update.removed.is_empty() {
            self.torrents.update(|torrents| {
                if update.full {
                    torrents.clear();
                }
                for gone in &update.removed {
                    torrents.remove(gone);
                }
                torrents.extend(update.changed.into_iter().map(|t| (t.id.0.clone(), Arc::new(t))));
            });
            self.forget_removed();
        }
        if ["categories", "tags", "trackers"]
            .iter()
            .any(|n| update.full || answer.contains_key(*n) || answer.contains_key(&format!("{n}_removed")))
        {
            self.labels.set(self.mirror.with_value(labels));
        }
        let server = self.mirror.with_value(Mirror::server);
        self.history.update(|history| {
            history.push_back((server.download_rate, server.upload_rate));
            if history.len() > size::SPEED_HISTORY_SECS * 1000 / INTERVAL as usize {
                history.pop_front();
            }
        });
        if self.server.with_untracked(|old| *old != server) {
            self.server.set(server);
        }
        self.tick.update(|t| *t = t.wrapping_add(1));
    }

    /// 已經不在的 torrent 不能還選著。
    fn forget_removed(self) {
        let gone = |id: &String| !self.torrents.with_untracked(|t| t.contains_key(id));
        if self.selected.with_untracked(|s| s.iter().any(gone)) {
            self.selected.update(|s| s.retain(|id| !gone(id)));
        }
        for one in [self.cursor, self.anchor] {
            if one.with_untracked(|id| id.as_ref().is_some_and(gone)) {
                one.set(None);
            }
        }
    }

    /// 只選這一個（或都不選）。
    pub fn select(self, id: Option<String>) {
        self.selected.set(id.iter().cloned().collect());
        self.anchor.set(id.clone());
        self.cursor.set(id);
    }

    /// 選取的 torrent，用 `|` 分開。
    pub fn hashes(self) -> String {
        self.selected.with_untracked(|s| s.iter().cloned().collect::<Vec<_>>().join("|"))
    }

    pub fn selected_rows(self) -> Vec<Row> {
        self.torrents.with_untracked(|t| {
            self.selected.with_untracked(|s| s.iter().filter_map(|id| t.get(id).cloned()).collect())
        })
    }

    /// 游標所在的 torrent；資料沒變時不會通知。
    pub fn current(self) -> Option<Row> {
        let id = self.cursor.get()?;
        self.torrents.with(|t| t.get(&id).cloned())
    }

    /// 伺服器給的、共用模型裡沒有的欄位。
    pub fn field(self, hash: &str, name: &str) -> String {
        self.mirror.with_value(|m| m.field(hash, name))
    }

    pub fn statistics(self) -> Statistics {
        self.mirror.with_value(Mirror::statistics)
    }

    pub fn category(self, name: &str) -> Object {
        self.mirror.with_value(|m| m.category(name))
    }

    pub fn fail(self, failure: Failure) {
        if matches!(failure, Failure::LoggedOut) {
            self.logged_out();
        } else {
            self.error.set(Some(failure.message()));
        }
    }

    /// 執行一個操作，做完馬上同步；失敗就顯示原因。
    pub fn run(self, path: &'static str, params: Vec<(&'static str, String)>) {
        spawn_local(async move {
            let params: Vec<(&str, &str)> = params.iter().map(|(name, value)| (*name, value.as_str())).collect();
            match api::post(path, &params).await {
                Ok(_) => self.error.set(None),
                Err(failure) => self.fail(failure),
            }
            self.refresh();
        });
    }

    /// 對選取的 torrent 執行。
    pub fn run_selected(self, path: &'static str, mut params: Vec<(&'static str, String)>) {
        let hashes = self.hashes();
        if !hashes.is_empty() {
            params.push(("hashes", hashes));
            self.run(path, params);
        }
    }

    /// 切換篩選條件：窄螢幕的側欄蓋在清單上，選完就收起來。
    pub fn set_filter(self, change: impl FnOnce(&mut TorrentFilter)) {
        self.filter.update(change);
        if self.narrow.get_untracked() {
            self.sidebar_open.set(false);
        }
    }

    pub fn count(self, filter: StatusFilter) -> usize {
        self.torrents.with(|t| t.values().filter(|t| filter.matches(t)).count())
    }
}

fn labels(mirror: &Mirror) -> Labels {
    let mut trackers: BTreeMap<String, HashSet<TorrentId>> = BTreeMap::new();
    for (url, hashes) in &mirror.trackers {
        trackers.entry(tracker_host_of(url)).or_default().extend(hashes.iter().map(|h| TorrentId::from(h.as_str())));
    }
    Labels { categories: mirror.categories(), tags: mirror.tags.iter().cloned().collect(), trackers }
}

pub fn is_narrow() -> bool {
    window().match_media("(max-width: 767px)").ok().flatten().is_some_and(|m| m.matches())
}

fn load_sort() -> SortSpec {
    let parse = |text: &str| {
        let mut parts = text.split(',').map(|p| p.parse::<usize>().ok());
        let mut next = || parts.next().flatten();
        let (column, descending, sub_column, sub_descending) = (next()?, next()?, next()?, next()?);
        Some(SortSpec {
            column: *Column::ALL.get(column)?,
            descending: descending == 1,
            sub_column: *Column::ALL.get(sub_column)?,
            sub_descending: sub_descending == 1,
        })
    };
    parse(&load("sort")).unwrap_or_default()
}

fn save_sort(s: SortSpec) {
    let flag = u8::from;
    let text =
        format!("{},{},{},{}", s.column.index(), flag(s.descending), s.sub_column.index(), flag(s.sub_descending));
    save("sort", &text);
}
