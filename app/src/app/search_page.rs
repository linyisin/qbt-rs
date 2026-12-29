// qbt-rs — 搜尋分頁的狀態與更新邏輯
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent src/gui/search（searchwidget.cpp、searchjobwidget.cpp、searchsortmodel.cpp、
// searchpluginselectdialog.cpp，2026-11-17 版）：
// - 每次搜尋開一個結果分頁；分頁可以關閉（Ctrl+W），關閉時停止搜尋。
// - 外掛選擇：只用啟用的外掛、全部外掛、或指定一個；分類清單是選到的外掛支援的分類聯集。
// - 結果的篩選：「只看名稱符合的」（預設開啟，名稱要包含查詢的每個詞；整個查詢用雙引號包起來時
//   當成一個詞）、種子數下限、大小範圍（`SearchSortModel::filterAcceptsRow`）。
// - 雙擊結果（或按 Enter）下載：磁力連結直接開啟新增對話框；其他網址先交給外掛的 nova2dl 下載
//   .torrent 檔，再開啟新增對話框（`SearchJobWidget::downloadTorrent`）。
// - 外掛對話框（「搜尋外掛…」）：啟用／停用、移除、從網址或本機檔案安裝（`SearchPluginSelectDialog`）。
// 和原版的差異：還沒有搜尋紀錄、不保存分頁、沒有檢查外掛更新；結果沒有「已開啟過」的顏色。

use iced::Task;

use super::{App, Dialog, Message};
use crate::backend::BackendError;
use crate::search::storage::{self, SearchSettings, StoredTab, MAX_HISTORY_LENGTH};
use crate::search::{PluginInfo, SearchEvent, SearchResult};

/// 搜尋用哪些外掛（qBittorrent 的 selectPlugin 下拉選單）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PluginChoice {
    #[default]
    Enabled,
    All,
    One(String, String),
}

impl std::fmt::Display for PluginChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginChoice::Enabled => f.write_str("只用啟用的外掛"),
            PluginChoice::All => f.write_str("全部外掛"),
            PluginChoice::One(_, full) => f.write_str(full),
        }
    }
}

/// 分類（顯示中文名稱，比較用代碼）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryChoice(pub String);

impl std::fmt::Display for CategoryChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::search::category_name(&self.0))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Running,
    Finished,
    Aborted,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchColumn {
    Name,
    Size,
    Seeders,
    Leechers,
    Engine,
    Published,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFilter {
    /// 只顯示名稱包含查詢每個詞的結果（qBittorrent 預設「Torrent names only」）。
    pub names_only: bool,
    pub min_seeds: String,
    /// MiB。
    pub min_size: String,
    pub max_size: String,
}

impl Default for JobFilter {
    fn default() -> Self {
        JobFilter { names_only: true, min_seeds: String::new(), min_size: String::new(), max_size: String::new() }
    }
}

#[derive(Clone, Debug)]
pub struct SearchJob {
    pub id: u64,
    pub pattern: String,
    pub results: Vec<SearchResult>,
    pub status: JobStatus,
    /// 選取的結果（`results` 的索引）。
    pub selected: Option<usize>,
    pub filter: JobFilter,
    pub sort: (SearchColumn, bool),
    /// 停止搜尋用；丟掉時也會停止。
    handle: Option<iced::task::Handle>,
}

impl SearchJob {
    /// 篩選與排序後要顯示的結果（索引）。
    pub fn visible(&self, engine_name: impl Fn(&str) -> String) -> Vec<usize> {
        let words: Vec<String> = {
            let p = self.pattern.trim();
            if p.len() > 2 && p.starts_with('"') && p.ends_with('"') {
                vec![p[1..p.len() - 1].to_lowercase()]
            } else {
                p.split(' ').filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
            }
        };
        let min_seeds: i64 = self.filter.min_seeds.trim().parse().unwrap_or(0);
        let mib = |s: &str| s.trim().parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| (v * 1024.0 * 1024.0) as i64);
        let (min_size, max_size) = (mib(&self.filter.min_size), mib(&self.filter.max_size));
        let mut list: Vec<usize> = (0..self.results.len())
            .filter(|&i| {
                let r = &self.results[i];
                let name = r.name.to_lowercase();
                (!self.filter.names_only || words.iter().all(|w| name.contains(w)))
                    && (min_seeds <= 0 || r.seeders >= min_seeds)
                    && min_size.is_none_or(|m| r.size >= m)
                    && max_size.is_none_or(|m| r.size <= m)
            })
            .collect();
        let (column, descending) = self.sort;
        list.sort_by(|&a, &b| {
            let (x, y) = (&self.results[a], &self.results[b]);
            let order = match column {
                SearchColumn::Name => x.name.to_lowercase().cmp(&y.name.to_lowercase()),
                SearchColumn::Size => x.size.cmp(&y.size),
                SearchColumn::Seeders => x.seeders.cmp(&y.seeders),
                SearchColumn::Leechers => x.leechers.cmp(&y.leechers),
                SearchColumn::Engine => engine_name(&x.site_url).cmp(&engine_name(&y.site_url)),
                SearchColumn::Published => x.pub_date.cmp(&y.pub_date),
            };
            if descending {
                order.reverse()
            } else {
                order
            }
        });
        list
    }

    pub fn status_text(&self) -> String {
        match &self.status {
            JobStatus::Running => "搜尋中…".into(),
            JobStatus::Finished if self.results.is_empty() => "搜尋完成，沒有找到結果".into(),
            JobStatus::Finished => "搜尋完成".into(),
            JobStatus::Aborted => "搜尋已停止".into(),
            JobStatus::Failed(error) => format!("搜尋發生錯誤：{error}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SearchPageState {
    pub query: String,
    pub category: String,
    pub plugins: PluginChoice,
    pub jobs: Vec<SearchJob>,
    pub active: usize,
    next_id: u64,
}

impl SearchPageState {
    pub fn current(&self) -> Option<&SearchJob> {
        self.jobs.get(self.active)
    }

    fn current_mut(&mut self) -> Option<&mut SearchJob> {
        self.jobs.get_mut(self.active)
    }
}

/// 外掛對話框的狀態。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginDialog {
    /// 要安裝的外掛：網址或本機 .py 檔的路徑。
    pub source: String,
    pub busy: bool,
    pub message: Option<Result<String, String>>,
    /// 剛安裝、等外掛清單確認的外掛名稱。
    pub pending: Option<String>,
    /// 鍵盤游標所在的外掛（清單裡的第幾個）。
    pub cursor: usize,
}

#[derive(Clone, Debug)]
pub enum SearchMessage {
    QueryChanged(String),
    Category(CategoryChoice),
    Plugins(PluginChoice),
    Start,
    Stop,
    Event(u64, SearchEvent),
    SelectTab(usize),
    CloseTab(usize),
    SelectResult(usize),
    Download(usize),
    Downloaded(Result<String, String>),
    OpenDescription(usize),
    SortBy(SearchColumn),
    NamesOnly(bool),
    MinSeeds(String),
    MinSize(String),
    MaxSize(String),
    PluginsLoaded(Result<Vec<PluginInfo>, String>),
    ToggleWidget,
    OpenPlugins,
    TogglePlugin(String, bool),
    Uninstall(String),
    InstallSource(String),
    Install,
    InstallFetched(Result<(String, String), String>),
    OpenPluginSite,
    /// 從搜尋紀錄選一筆。
    History(String),
    /// 鍵盤（Ctrl+↑↓／Ctrl+Shift+↑↓）：換分類／換外掛。
    CycleCategory(bool),
    CyclePlugins(bool),
    /// 外掛對話框的「檢查更新」與結果（versions.txt）。
    CheckUpdates,
    UpdatesFetched(Result<String, String>),
    /// 設定對話框的搜尋欄位。
    Setting(SearchSettingChange),
}

/// 設定對話框的「搜尋」區塊。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchForm {
    pub history_length: String,
    pub store_tabs: bool,
    pub store_results: bool,
    /// Python 執行檔路徑（顯示在「進階」頁）。
    pub python_path: String,
}

impl Default for SearchForm {
    fn default() -> Self {
        SearchForm::from_settings(&SearchSettings::default())
    }
}

impl SearchForm {
    pub fn from_settings(s: &SearchSettings) -> Self {
        SearchForm {
            history_length: s.history_length.to_string(),
            store_tabs: s.store_tabs,
            store_results: s.store_results,
            python_path: s.python_path.clone(),
        }
    }

    /// 套用；格式不對時回傳「發生什麼事＋怎麼處理」。
    pub fn apply(&self) -> Result<SearchSettings, BackendError> {
        let history_length =
            self.history_length.trim().parse::<usize>().ok().filter(|v| *v <= MAX_HISTORY_LENGTH).ok_or_else(|| {
                BackendError::new("搜尋紀錄的筆數必須是 0 到 99 的整數", "請輸入數字；0 表示不保存搜尋紀錄")
            })?;
        Ok(SearchSettings {
            history_length,
            store_tabs: self.store_tabs,
            store_results: self.store_tabs && self.store_results,
            python_path: self.python_path.trim().to_string(),
        })
    }
}

#[derive(Clone, Debug)]
pub enum SearchSettingChange {
    HistoryLength(String),
    StoreTabs(bool),
    StoreResults(bool),
    PythonPath(String),
}

/// 從網址下載外掛檔：回傳（檔名, 內容）。
async fn fetch_plugin(url: String) -> Result<(String, String), String> {
    let response = crate::search::http_client()
        .get(&url)
        .send()
        .await
        .map_err(|_| "連不上這個網址，請確認網址與網路連線".to_string())?;
    if !response.status().is_success() {
        return Err(format!("網站回應錯誤（HTTP {}），請確認網址", response.status().as_u16()));
    }
    let name = url.rsplit('/').next().unwrap_or("").split(['?', '#']).next().unwrap_or("").to_string();
    let bytes = crate::net::read_limited(response, crate::search::MAX_DOWNLOAD_SIZE).await.map_err(|e| match e {
        crate::net::ReadError::TooLarge => "這個檔案太大了，不像是搜尋外掛，請確認網址".to_string(),
        crate::net::ReadError::Interrupted(_) => "下載到一半中斷了，請再試一次".to_string(),
    })?;
    Ok((name, String::from_utf8_lossy(&bytes).into_owned()))
}

impl App {
    pub fn search_engine_name(&self, site: &str) -> String {
        self.search_engine.plugin_by_site(site).map_or_else(|| site.to_string(), |p| p.full_name.clone())
    }

    /// 選到的外掛的名稱清單（傳給 nova2）。
    fn selected_plugins(&self) -> Vec<String> {
        match &self.search_page.plugins {
            PluginChoice::Enabled => self.search_engine.enabled_plugins().iter().map(|p| p.name.clone()).collect(),
            PluginChoice::All => self.search_engine.plugins.iter().map(|p| p.name.clone()).collect(),
            PluginChoice::One(name, _) => vec![name.clone()],
        }
    }

    /// 分類清單：「所有分類」加上選到的外掛支援的分類（`fillCatCombobox`）。
    pub fn search_categories(&self) -> Vec<CategoryChoice> {
        let names = self.selected_plugins();
        let mut categories: Vec<String> = self
            .search_engine
            .plugins
            .iter()
            .filter(|p| names.contains(&p.name))
            .flat_map(|p| p.categories.iter().cloned())
            .collect();
        categories.sort_by_key(|c| crate::search::category_name(c).to_string());
        categories.dedup();
        std::iter::once("all".to_string()).chain(categories).map(CategoryChoice).collect()
    }

    pub fn search_plugin_choices(&self) -> Vec<PluginChoice> {
        let mut list = vec![PluginChoice::Enabled, PluginChoice::All];
        list.extend(self.search_engine.plugins.iter().map(|p| PluginChoice::One(p.name.clone(), p.full_name.clone())));
        list
    }

    /// 要用到搜尋引擎時（顯示搜尋分頁、外掛或設定對話框）才準備；只做一次。
    pub(super) fn prepare_search(&mut self) {
        if let Err(error) = self.search_engine.prepare(&self.search_settings.python_path) {
            self.notice = Some(error);
        }
    }

    pub(super) fn load_search_plugins(&mut self) -> Task<Message> {
        self.prepare_search();
        if self.search_engine.readiness().is_err() {
            return Task::none();
        }
        Task::perform(self.search_engine.load_plugins_task(), |r| Message::Search(SearchMessage::PluginsLoaded(r)))
    }

    fn plugin_dialog(&mut self) -> Option<&mut PluginDialog> {
        match &mut self.dialog {
            Some(Dialog::SearchPlugins(d)) => Some(d),
            _ => None,
        }
    }

    fn open_search_result(&mut self, job: usize, index: usize) -> Task<Message> {
        let Some(result) = self.search_page.jobs.get(job).and_then(|j| j.results.get(index)).cloned() else {
            return Task::none();
        };
        if result.file_url.to_ascii_lowercase().starts_with("magnet:") {
            let mut dialog = self.new_add_dialog(true);
            if let Dialog::AddLink(form) = &mut dialog {
                form.source = result.file_url;
            }
            return self.open_dialog(dialog);
        }
        let Some(plugin) = self.search_engine.plugin_by_site(&result.site_url).map(|p| p.name.clone()) else {
            self.notice = Some("找不到這筆結果的搜尋外掛，可能已經移除了；請重新搜尋".into());
            return Task::none();
        };
        self.notice = Some(format!("正在透過「{}」下載 torrent 檔…", self.search_engine_name(&result.site_url)));
        Task::perform(self.search_engine.download_task(plugin, result.file_url), |r| {
            Message::Search(SearchMessage::Downloaded(r))
        })
    }

    pub(super) fn update_search(&mut self, message: SearchMessage) -> Task<Message> {
        match message {
            SearchMessage::QueryChanged(text) => self.search_page.query = text,
            SearchMessage::Category(c) => self.search_page.category = c.0,
            SearchMessage::Plugins(choice) => {
                self.search_page.plugins = choice;
                // 新的外掛不支援目前的分類時，回到「所有分類」。
                let category = self.search_page.category.clone();
                if !self.search_categories().iter().any(|c| c.0 == category) {
                    self.search_page.category = "all".into();
                }
            }
            SearchMessage::Start => {
                let pattern = self.search_page.query.trim().to_string();
                if pattern.is_empty() {
                    self.notice = Some("請先輸入要搜尋的關鍵字".into());
                    return Task::none();
                }
                if let Err(reason) = self.search_engine.readiness() {
                    self.notice = Some(reason);
                    return Task::none();
                }
                let plugins = self.selected_plugins();
                if plugins.is_empty() {
                    self.notice = Some("沒有可以用的搜尋外掛，請按「搜尋外掛…」安裝或啟用外掛".into());
                    return Task::none();
                }
                // 同 qBittorrent `updateHistory`：新的關鍵字放到最後，超過長度丟掉最舊的。
                if self.search_settings.history_length > 0 {
                    storage::add_to_history(&mut self.search_history, &pattern, self.search_settings.history_length);
                    if let Some(dir) = &self.search_data_dir {
                        if let Err(e) = storage::save_history(dir, &self.search_history) {
                            eprintln!("無法儲存搜尋紀錄：{e}");
                        }
                    }
                }
                let category =
                    if self.search_page.category.is_empty() { "all".into() } else { self.search_page.category.clone() };
                let id = self.search_page.next_id;
                self.search_page.next_id += 1;
                let (task, handle) =
                    Task::run(self.search_engine.search(plugins, category, pattern.clone()), move |e| {
                        Message::Search(SearchMessage::Event(id, e))
                    })
                    .abortable();
                self.search_page.jobs.push(SearchJob {
                    id,
                    pattern,
                    results: Vec::new(),
                    status: JobStatus::Running,
                    selected: None,
                    filter: JobFilter::default(),
                    sort: (SearchColumn::Seeders, true),
                    handle: Some(handle.abort_on_drop()),
                });
                self.search_page.active = self.search_page.jobs.len() - 1;
                self.save_search_session();
                return task;
            }
            SearchMessage::Stop => {
                if let Some(job) = self.search_page.current_mut() {
                    if let Some(handle) = job.handle.take() {
                        handle.abort();
                    }
                    if job.status == JobStatus::Running {
                        job.status = JobStatus::Aborted;
                    }
                }
            }
            SearchMessage::Event(id, event) => {
                if let Some(job) = self.search_page.jobs.iter_mut().find(|j| j.id == id) {
                    match event {
                        SearchEvent::Results(results) => job.results.extend(results),
                        SearchEvent::Finished(result) => {
                            job.handle = None;
                            if job.status == JobStatus::Running {
                                job.status = match result {
                                    Ok(()) => JobStatus::Finished,
                                    Err(error) => JobStatus::Failed(error),
                                };
                            }
                            self.save_search_session();
                        }
                    }
                }
            }
            SearchMessage::SelectTab(index) => {
                if index < self.search_page.jobs.len() {
                    self.search_page.active = index;
                    self.save_search_session();
                }
            }
            SearchMessage::CloseTab(index) => {
                if index < self.search_page.jobs.len() {
                    self.search_page.jobs.remove(index); // 丟掉 handle 就會停止搜尋
                    let len = self.search_page.jobs.len();
                    if self.search_page.active >= len {
                        self.search_page.active = len.saturating_sub(1);
                    }
                    self.save_search_session();
                }
            }
            SearchMessage::History(pattern) => self.search_page.query = pattern,
            SearchMessage::CycleCategory(forward) => {
                let list = self.search_categories();
                if !list.is_empty() {
                    let at = list.iter().position(|c| c.0 == self.search_page.category).unwrap_or(0);
                    let next = if forward { (at + 1) % list.len() } else { (at + list.len() - 1) % list.len() };
                    self.search_page.category = list[next].0.clone();
                }
            }
            SearchMessage::CyclePlugins(forward) => {
                let list = self.search_plugin_choices();
                if !list.is_empty() {
                    let at = list.iter().position(|c| *c == self.search_page.plugins).unwrap_or(0);
                    let next = if forward { (at + 1) % list.len() } else { (at + list.len() - 1) % list.len() };
                    return self.update_search(SearchMessage::Plugins(list[next].clone()));
                }
            }
            SearchMessage::CheckUpdates => {
                if let Some(Dialog::SearchPlugins(dialog)) = &mut self.dialog {
                    dialog.busy = true;
                    dialog.message = None;
                }
                return Task::perform(crate::search::fetch_versions(), |r| {
                    Message::Search(SearchMessage::UpdatesFetched(r))
                });
            }
            SearchMessage::UpdatesFetched(result) => {
                let outcome =
                    result.map(|text| crate::search::parse_versions(&text, &self.search_engine.installed_versions()));
                let Some(Dialog::SearchPlugins(dialog)) = &mut self.dialog else { return Task::none() };
                dialog.busy = false;
                match outcome {
                    Err(error) => dialog.message = Some(Err(error)),
                    Ok((updates, invalid)) if updates.is_empty() => {
                        dialog.message = Some(if invalid > 0 {
                            Err(format!("更新資訊裡有 {invalid} 個外掛的資料格式不對，其他外掛都已經是最新版"))
                        } else {
                            Ok("所有外掛都已經是最新版".into())
                        });
                    }
                    Ok((updates, _)) => {
                        // 同 qBittorrent 的 PluginSelectDialog：有新版就直接更新（重新安裝）。
                        let names: Vec<String> = updates.iter().map(|(n, v)| format!("{n} {v}")).collect();
                        dialog.message = Some(Ok(format!("正在更新：{}", names.join("、"))));
                        dialog.busy = true;
                        return Task::batch(updates.into_iter().map(|(name, _)| {
                            let url = format!("{}{name}.py", crate::search::UPDATE_URL);
                            Task::perform(fetch_plugin(url), |r| Message::Search(SearchMessage::InstallFetched(r)))
                        }));
                    }
                }
            }
            SearchMessage::Setting(change) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    match change {
                        SearchSettingChange::HistoryLength(v) => form.search.history_length = v,
                        SearchSettingChange::StoreTabs(v) => form.search.store_tabs = v,
                        SearchSettingChange::StoreResults(v) => form.search.store_results = v,
                        SearchSettingChange::PythonPath(v) => form.search.python_path = v,
                    }
                }
            }
            SearchMessage::SelectResult(index) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.selected = Some(index);
                }
            }
            SearchMessage::Download(index) => return self.open_search_result(self.search_page.active, index),
            SearchMessage::Downloaded(result) => match result {
                Ok(path) => {
                    self.notice = None;
                    let mut dialog = self.new_add_dialog(false);
                    if let Dialog::AddFile(form) = &mut dialog {
                        form.source = path;
                    }
                    return self.open_dialog(dialog);
                }
                Err(error) => {
                    self.notice = Some(format!("搜尋外掛沒辦法下載這個 torrent：{error}；可以改開說明頁手動下載"))
                }
            },
            SearchMessage::OpenDescription(index) => {
                let link = self.search_page.current().and_then(|j| j.results.get(index)).map(|r| r.desc_link.clone());
                match link.filter(|l| !l.is_empty()) {
                    Some(link) => return self.update(Message::Rss(super::RssMessage::OpenLink(link))),
                    None => self.notice = Some("這筆結果沒有說明頁".into()),
                }
            }
            SearchMessage::SortBy(column) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.sort = if job.sort.0 == column {
                        (column, !job.sort.1)
                    } else {
                        // 數字欄位預設由大到小（種子多的在前），名稱與網站由小到大。
                        (column, !matches!(column, SearchColumn::Name | SearchColumn::Engine))
                    };
                }
            }
            SearchMessage::NamesOnly(v) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.filter.names_only = v;
                }
            }
            SearchMessage::MinSeeds(v) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.filter.min_seeds = v;
                }
            }
            SearchMessage::MinSize(v) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.filter.min_size = v;
                }
            }
            SearchMessage::MaxSize(v) => {
                if let Some(job) = self.search_page.current_mut() {
                    job.filter.max_size = v;
                }
            }
            SearchMessage::PluginsLoaded(result) => match result {
                Ok(plugins) => {
                    let pending = self.plugin_dialog().and_then(|d| d.pending.take());
                    if let Some(name) = &pending {
                        // 同原版：nova2 認不得的外掛（匯入失敗、格式不對）不保留。
                        let message = match plugins.iter().find(|p| &p.name == name) {
                            Some(p) => Ok(format!("已經安裝「{}」（版本 {}）", p.full_name, p.version)),
                            None => {
                                self.search_engine.remove_failed_install(name);
                                Err("這個外掛不支援或格式有誤，沒有安裝".to_string())
                            }
                        };
                        if let Some(d) = self.plugin_dialog() {
                            d.busy = false;
                            if message.is_ok() {
                                d.source.clear();
                            }
                            d.message = Some(message);
                        }
                    }
                    self.search_engine.plugins = plugins;
                    if let PluginChoice::One(name, _) = &self.search_page.plugins {
                        if !self.search_engine.plugins.iter().any(|p| &p.name == name) {
                            self.search_page.plugins = PluginChoice::Enabled;
                        }
                    }
                }
                Err(error) => self.notice = Some(format!("讀不到搜尋外掛清單：{error}")),
            },
            SearchMessage::ToggleWidget => {
                self.search_widget = !self.search_widget;
                if !self.search_widget && self.page == super::Page::Search {
                    self.page = super::Page::Transfers;
                }
                self.save_search_widget();
                if self.search_widget && self.search_engine.plugins.is_empty() {
                    return self.load_search_plugins();
                }
            }
            SearchMessage::OpenPlugins => return self.open_dialog(Dialog::SearchPlugins(PluginDialog::default())),
            SearchMessage::TogglePlugin(name, enabled) => {
                if let Err(error) = self.search_engine.set_enabled(&name, enabled) {
                    self.notice = Some(error);
                }
            }
            SearchMessage::Uninstall(name) => {
                let full = self
                    .search_engine
                    .plugins
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| p.full_name.clone())
                    .unwrap_or_else(|| name.clone());
                let result = self.search_engine.uninstall(&name).map(|()| format!("已經移除「{full}」"));
                if let Some(d) = self.plugin_dialog() {
                    d.message = Some(result);
                }
            }
            SearchMessage::InstallSource(text) => {
                if let Some(d) = self.plugin_dialog() {
                    d.source = text;
                    d.message = None;
                }
            }
            SearchMessage::Install => {
                let Some(source) = self.plugin_dialog().map(|d| d.source.trim().to_string()) else {
                    return Task::none();
                };
                if source.is_empty() {
                    return Task::none();
                }
                if let Err(reason) = self.search_engine.readiness() {
                    if let Some(d) = self.plugin_dialog() {
                        d.message = Some(Err(reason));
                    }
                    return Task::none();
                }
                if let Some(d) = self.plugin_dialog() {
                    d.busy = true;
                    d.message = None;
                }
                let lower = source.to_ascii_lowercase();
                if lower.starts_with("http://") || lower.starts_with("https://") {
                    return Task::perform(fetch_plugin(source), |r| Message::Search(SearchMessage::InstallFetched(r)));
                }
                let path = std::path::PathBuf::from(source.strip_prefix("file://").unwrap_or(&source));
                let file_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let read = std::fs::read_to_string(&path)
                    .map(|text| (file_name, text))
                    .map_err(|_| "讀不到這個檔案，請確認路徑".to_string());
                return self.update_search(SearchMessage::InstallFetched(read));
            }
            SearchMessage::InstallFetched(result) => {
                let outcome = result.and_then(|(file, text)| self.search_engine.install(&file, &text));
                match outcome {
                    Ok(name) => {
                        // 重新載入外掛清單，確認 nova2 認得這個外掛。
                        if let Some(d) = self.plugin_dialog() {
                            d.pending = Some(name);
                        }
                        return self.load_search_plugins();
                    }
                    Err(error) => {
                        if let Some(d) = self.plugin_dialog() {
                            d.busy = false;
                            d.message = Some(Err(error));
                        }
                    }
                }
            }
            SearchMessage::OpenPluginSite => {
                return self
                    .update(Message::Rss(super::RssMessage::OpenLink("https://plugins.qbittorrent.org".into())));
            }
        }
        Task::none()
    }

    /// 外掛對話框的按鍵（輸入框以外）：↑↓ 移動、空白鍵啟用／停用、Delete 移除。
    pub(super) fn plugin_dialog_key(&mut self, key: &iced::keyboard::Key) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        let count = self.search_engine.plugins.len();
        let cursor = self.plugin_dialog()?.cursor.min(count.saturating_sub(1));
        let plugin = self.search_engine.plugins.get(cursor).map(|p| (p.name.clone(), p.enabled));
        match key.as_ref() {
            Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                let down = matches!(key.as_ref(), Key::Named(Named::ArrowDown));
                if let Some(d) = self.plugin_dialog() {
                    d.cursor = if down { (cursor + 1).min(count.saturating_sub(1)) } else { cursor.saturating_sub(1) };
                }
                Some(Task::none())
            }
            Key::Named(Named::Space) => {
                let (name, enabled) = plugin?;
                Some(self.update_search(SearchMessage::TogglePlugin(name, !enabled)))
            }
            Key::Named(Named::Delete) => {
                let (name, _) = plugin?;
                Some(self.update_search(SearchMessage::Uninstall(name)))
            }
            _ => None,
        }
    }

    /// 搜尋分頁的按鍵；回傳 `None` 表示不歸這裡管。
    pub(super) fn search_key(&mut self, key: &iced::keyboard::Key, ctrl: bool) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        if ctrl {
            let shift = self.modifiers().shift();
            return match key.as_ref() {
                // iced 的下拉選單不能用鍵盤操作：Ctrl+↑↓ 換分類、Ctrl+Shift+↑↓ 換外掛。
                Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                    let forward = matches!(key.as_ref(), Key::Named(Named::ArrowDown));
                    Some(self.update_search(if shift {
                        SearchMessage::CyclePlugins(forward)
                    } else {
                        SearchMessage::CycleCategory(forward)
                    }))
                }
                Key::Character(c) if c.eq_ignore_ascii_case("w") => {
                    Some(self.update_search(SearchMessage::CloseTab(self.search_page.active)))
                }
                Key::Character(c) if c.eq_ignore_ascii_case("f") || c.eq_ignore_ascii_case("e") => {
                    Some(iced::widget::operation::focus(iced::widget::Id::new(super::SEARCH_QUERY_ID)))
                }
                _ => None,
            };
        }
        let job = self.search_page.current()?;
        let visible = job.visible(|s| self.search_engine_name(s));
        let current = job.selected.and_then(|s| visible.iter().position(|&i| i == s));
        let target = match key.as_ref() {
            Key::Named(Named::ArrowDown) => current.map_or(0, |i| (i + 1).min(visible.len().saturating_sub(1))),
            Key::Named(Named::ArrowUp) => current.map_or(0, |i| i.saturating_sub(1)),
            Key::Named(Named::Home) => 0,
            Key::Named(Named::End) => visible.len().saturating_sub(1),
            Key::Named(Named::Enter) => {
                let index = job.selected?;
                return Some(self.update_search(SearchMessage::Download(index)));
            }
            _ => return None,
        };
        let index = *visible.get(target)?;
        Some(self.update_search(SearchMessage::SelectResult(index)))
    }

    /// 啟動時：讀搜尋設定、搜尋紀錄，依設定恢復上次開著的分頁（`SearchWidget::restoreSession`）。
    pub(super) fn load_search_state(&mut self) {
        let Some(dir) = self.search_data_dir.clone() else { return };
        self.search_settings = storage::load_settings(&dir);
        if self.search_settings.history_length > 0 {
            self.search_history = storage::load_history(&dir);
            let excess = self.search_history.len().saturating_sub(self.search_settings.history_length);
            self.search_history.drain(..excess);
        }
        if self.search_settings.store_tabs {
            let (tabs, current) = storage::load_session(&dir, self.search_settings.store_results);
            for tab in tabs {
                let id = tab.id.parse::<u64>().unwrap_or(self.search_page.next_id);
                self.search_page.next_id = self.search_page.next_id.max(id + 1);
                self.search_page.jobs.push(SearchJob {
                    id,
                    pattern: tab.pattern,
                    results: tab.results,
                    status: JobStatus::Finished,
                    selected: None,
                    filter: JobFilter::default(),
                    sort: (SearchColumn::Seeders, true),
                    handle: None,
                });
                if current.as_deref() == Some(tab.id.as_str()) {
                    self.search_page.active = self.search_page.jobs.len() - 1;
                }
            }
        }
    }

    /// 記住開著的分頁（設定開啟時；`SearchWidget::saveSession`）。
    pub(super) fn save_search_session(&self) {
        let Some(dir) = &self.search_data_dir else { return };
        if !self.search_settings.store_tabs {
            return;
        }
        let tabs: Vec<StoredTab> = self
            .search_page
            .jobs
            .iter()
            .map(|j| StoredTab { id: j.id.to_string(), pattern: j.pattern.clone(), results: j.results.clone() })
            .collect();
        let current = self.search_page.current().map(|j| j.id.to_string());
        let names = |site: &str| self.search_engine.plugin_by_site(site).map(|p| p.name.clone()).unwrap_or_default();
        if let Err(e) = storage::save_session(dir, &tabs, current.as_deref(), self.search_settings.store_results, names)
        {
            eprintln!("無法儲存搜尋分頁：{e}");
        }
    }

    /// 設定對話框按下完成：套用搜尋設定。
    pub(super) fn apply_search_settings(&mut self, settings: SearchSettings) -> Result<(), BackendError> {
        let changed_tabs = settings.store_tabs != self.search_settings.store_tabs;
        // 換了 Python 路徑：馬上重新找（mock 模式不執行 Python）。
        let changed_python = settings.python_path != self.search_settings.python_path;
        self.search_settings = settings;
        if changed_python && self.search_data_dir.is_some() {
            self.search_engine.python = crate::search::find_python(&self.search_settings.python_path);
        }
        let excess = self.search_history.len().saturating_sub(self.search_settings.history_length);
        self.search_history.drain(..excess);
        let Some(dir) = self.search_data_dir.clone() else { return Ok(()) };
        storage::save_settings(&dir, &self.search_settings)
            .map_err(|e| BackendError::new("無法儲存搜尋設定", "請確認資料夾可以寫入").with_detail(e))?;
        let _ = storage::save_history(&dir, &self.search_history);
        if changed_tabs && !self.search_settings.store_tabs {
            storage::remove_session(&dir);
        } else {
            self.save_search_session();
        }
        Ok(())
    }

    /// mock 模式的範例結果（截圖與介面測試用，不會執行 Python）。
    pub(super) fn search_demo(&mut self) {
        let site = "https://demo.example".to_string();
        self.search_engine.plugins = vec![PluginInfo {
            name: "demo".into(),
            full_name: "範例搜尋引擎".into(),
            url: site.clone(),
            categories: vec!["movies".into(), "software".into()],
            version: "1.0".into(),
            enabled: true,
        }];
        let rows = [
            ("ubuntu 26.10 desktop amd64", 6_400_000_000i64, 1520, 88, 1_790_000_000),
            ("ubuntu 26.10 server amd64", 3_100_000_000, 610, 21, 1_790_100_000),
            ("ubuntu 26.10 desktop arm64", 6_100_000_000, 230, 12, 1_790_200_000),
            ("Kubuntu 26.10 ubuntu flavour", 5_200_000_000, 95, 4, 1_790_300_000),
        ];
        let results = rows
            .iter()
            .enumerate()
            .map(|(i, (name, size, seeds, leech, date))| SearchResult {
                file_url: format!("magnet:?xt=urn:btih:{:040x}", i + 1),
                name: (*name).to_string(),
                size: *size,
                seeders: *seeds,
                leechers: *leech,
                site_url: site.clone(),
                desc_link: format!("{site}/{i}"),
                pub_date: Some(*date),
            })
            .collect();
        self.search_page.query = "ubuntu 26.10".into();
        self.search_page.jobs.push(SearchJob {
            id: 0,
            pattern: "ubuntu 26.10".into(),
            results,
            status: JobStatus::Finished,
            selected: Some(0),
            filter: JobFilter::default(),
            sort: (SearchColumn::Seeders, true),
            handle: None,
        });
        self.search_page.next_id = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(name: &str, size: i64, seeders: i64) -> SearchResult {
        SearchResult {
            file_url: String::new(),
            name: name.into(),
            size,
            seeders,
            leechers: 0,
            site_url: String::new(),
            desc_link: String::new(),
            pub_date: None,
        }
    }

    #[test]
    fn filtering_and_sorting_like_search_sort_model() {
        let mut job = SearchJob {
            id: 0,
            pattern: "big bunny".into(),
            results: vec![
                result("Big Buck Bunny 1080p", 2 << 30, 50),
                result("bunny big", 100 << 20, 5),
                result("Sintel", 1 << 30, 900),
            ],
            status: JobStatus::Finished,
            selected: None,
            filter: JobFilter::default(),
            sort: (SearchColumn::Seeders, true),
            handle: None,
        };
        let name = |_: &str| String::new();
        assert_eq!(job.visible(name), vec![0, 1], "名稱要包含每個詞（不分大小寫、不管順序）");
        job.pattern = "\"big bunny\"".into();
        assert!(job.visible(name).is_empty(), "雙引號：整個詞組");
        job.filter.names_only = false;
        assert_eq!(job.visible(name), vec![2, 0, 1], "種子多的在前");
        job.filter.min_seeds = "10".into();
        job.filter.max_size = "1500".into();
        assert_eq!(job.visible(name), vec![2]);
        job.filter = JobFilter { names_only: false, ..JobFilter::default() };
        job.sort = (SearchColumn::Size, false);
        assert_eq!(job.visible(name), vec![1, 2, 0]);
    }
}
