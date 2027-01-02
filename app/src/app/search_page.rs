// qbt-rs — 搜尋分頁的狀態與更新邏輯
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 行為對照 qBittorrent src/gui/search（searchwidget.cpp、searchjobwidget.cpp、searchsortmodel.cpp、
// searchpluginselectdialog.cpp，2026-11-17 版）：
// - 每次搜尋開一個結果分頁；分頁可以關閉（Ctrl+W），關閉時停止搜尋。
// - 來源選擇：只用啟用的來源、全部來源、或指定一個；分類清單是選到的來源支援的分類聯集。
// - 結果的篩選：「只看名稱符合的」（預設開啟，名稱要包含查詢的每個詞；整個查詢用雙引號包起來時
//   當成一個詞）、種子數下限、大小範圍（`SearchSortModel::filterAcceptsRow`）。
// - 雙擊結果（或按 Enter）下載：磁力連結直接開啟新增對話框；其他網址先下載 .torrent 檔，再開啟新增
//   對話框（`SearchJobWidget::downloadTorrent`）。
// 和原版的差異：沒有 Python 外掛，改成「搜尋來源」（見 search/mod.rs）；結果沒有「已開啟過」的顏色。

use iced::Task;

use super::{App, Dialog, Message};
use crate::backend::BackendError;
use crate::search::storage::{self, SearchSettings, StoredTab, MAX_HISTORY_LENGTH};
use crate::search::{Fetched, SearchEvent, SearchOutcome, SearchResult, Torznab};

/// 搜尋用哪些來源（qBittorrent 的 selectPlugin 下拉選單）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SourceChoice {
    #[default]
    Enabled,
    All,
    One(String, String),
}

impl std::fmt::Display for SourceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SourceChoice::Enabled => f.write_str("只用啟用的來源"),
            SourceChoice::All => f.write_str("全部來源"),
            SourceChoice::One(_, full) => f.write_str(full),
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
    /// 有些來源失敗，其他的有搜到。
    Partial(String),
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
    /// 停止搜尋；已經找到的留著。
    pub fn stop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
        if self.status == JobStatus::Running {
            self.status = JobStatus::Aborted;
        }
    }

    /// 篩選與排序後要顯示的結果（索引）。
    pub fn visible(&self) -> Vec<usize> {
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
                SearchColumn::Engine => x.engine.cmp(&y.engine),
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
            JobStatus::Partial(error) => format!("搜尋完成，但有來源失敗：{error}"),
            JobStatus::Failed(error) => format!("搜尋失敗：{error}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SearchPageState {
    pub query: String,
    pub category: String,
    pub sources: SourceChoice,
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

/// 「搜尋來源」對話框的狀態。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceDialog {
    /// 新增 Torznab 伺服器的欄位。
    pub name: String,
    pub url: String,
    pub api_key: String,
    pub show_key: bool,
    /// 要匯入的設定檔：網址或本機檔案的路徑。
    pub import: String,
    /// 正在做的事；做完之前不能再按。
    pub busy: Option<SourceTask>,
    pub message: Option<Result<String, String>>,
    /// 鍵盤游標所在的來源（清單裡的第幾個）。
    pub cursor: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceTask {
    Adding,
    Importing,
    Testing,
}

#[derive(Clone, Debug)]
pub enum SearchMessage {
    QueryChanged(String),
    Category(CategoryChoice),
    Sources(SourceChoice),
    Start,
    Stop,
    Event(u64, SearchEvent),
    SelectTab(usize),
    CloseTab(usize),
    SelectResult(usize),
    Download(usize),
    Downloaded(Result<Fetched, String>),
    OpenDescription(usize),
    SortBy(SearchColumn),
    NamesOnly(bool),
    MinSeeds(String),
    MinSize(String),
    MaxSize(String),
    ToggleWidget,
    /// 「搜尋來源」對話框。
    OpenSources,
    ToggleSource(String, bool),
    RemoveSource(String),
    SourceName(String),
    SourceUrl(String),
    SourceKey(String),
    ShowKey(bool),
    AddTorznab,
    TorznabChecked(Result<(Torznab, String), String>),
    ImportPath(String),
    Import,
    ImportFetched(Result<String, String>),
    TestSource(String),
    SourceTested(Result<String, String>),
    /// 從搜尋紀錄選一筆。
    History(String),
    /// 鍵盤（Ctrl+↑↓／Ctrl+Shift+↑↓）：換分類／換來源。
    CycleCategory(bool),
    CycleSources(bool),
    /// 設定對話框的搜尋欄位。
    Setting(SearchSettingChange),
}

/// 設定對話框的「搜尋」區塊。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchForm {
    pub history_length: String,
    pub store_tabs: bool,
    pub store_results: bool,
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
        })
    }
}

#[derive(Clone, Debug)]
pub enum SearchSettingChange {
    HistoryLength(String),
    StoreTabs(bool),
    StoreResults(bool),
}

impl App {
    /// 選到的來源的代碼。
    fn selected_sources(&self) -> Vec<String> {
        let sources = self.search_engine.sources.iter();
        match &self.search_page.sources {
            SourceChoice::Enabled => sources.filter(|s| s.enabled).map(|s| s.id.clone()).collect(),
            SourceChoice::All => sources.map(|s| s.id.clone()).collect(),
            SourceChoice::One(id, _) => vec![id.clone()],
        }
    }

    /// 分類清單：「所有分類」加上選到的來源支援的分類（`fillCatCombobox`）。
    pub fn search_categories(&self) -> Vec<CategoryChoice> {
        let selected = self.selected_sources();
        let mut categories: Vec<String> = self
            .search_engine
            .sources
            .iter()
            .filter(|s| selected.contains(&s.id))
            .flat_map(crate::search::Source::categories)
            .collect();
        categories.sort_by_key(|c| crate::search::category_name(c).to_string());
        categories.dedup();
        std::iter::once("all".to_string()).chain(categories).map(CategoryChoice).collect()
    }

    pub fn search_source_choices(&self) -> Vec<SourceChoice> {
        let mut list = vec![SourceChoice::Enabled, SourceChoice::All];
        list.extend(self.search_engine.sources.iter().map(|s| SourceChoice::One(s.id.clone(), s.name.clone())));
        list
    }

    /// 第一次用到搜尋時（搜尋分頁、來源對話框）：說明以前的 Python 外掛不能再用。
    pub(super) fn show_search_notice(&mut self) {
        if let Some(text) = self.search_engine.take_notice() {
            self.notice = Some(text);
        }
    }

    fn source_dialog(&mut self) -> Option<&mut SourceDialog> {
        match &mut self.dialog {
            Some(Dialog::SearchSources(d)) => Some(d),
            _ => None,
        }
    }

    /// 對話框裡開始做一件要等的事。
    fn start_source_task(&mut self, task: SourceTask) {
        if let Some(d) = self.source_dialog() {
            d.busy = Some(task);
            d.message = None;
        }
    }

    /// 做完了：顯示結果。
    fn finish_source_task(&mut self, result: Result<String, String>) {
        // 選到的來源可能已經移除。
        if let SourceChoice::One(id, _) = &self.search_page.sources {
            if self.search_engine.get(id).is_none() {
                self.search_page.sources = SourceChoice::Enabled;
            }
        }
        if let Some(d) = self.source_dialog() {
            d.busy = None;
            d.message = Some(result);
        }
    }

    fn open_search_result(&mut self, job: usize, index: usize) -> Task<Message> {
        let Some(result) = self.search_page.jobs.get(job).and_then(|j| j.results.get(index)).cloned() else {
            return Task::none();
        };
        if result.file_url.to_ascii_lowercase().starts_with("magnet:") {
            return self.open_fetched(Fetched::Magnet(result.file_url));
        }
        self.notice = Some(format!("正在從「{}」下載 torrent 檔…", result.engine));
        Task::perform(self.search_engine.download_task(&result), |r| Message::Search(SearchMessage::Downloaded(r)))
    }

    /// 用拿到的磁力連結或 .torrent 檔開啟新增對話框。
    fn open_fetched(&mut self, fetched: Fetched) -> Task<Message> {
        let link = matches!(fetched, Fetched::Magnet(_));
        let mut dialog = self.new_add_dialog(link);
        if let Dialog::AddLink(form) | Dialog::AddFile(form) = &mut dialog {
            form.source = match fetched {
                Fetched::Magnet(link) => link,
                Fetched::File(path) => path.display().to_string(),
            };
        }
        self.open_dialog(dialog)
    }

    /// 開一個新的搜尋，回傳它的編號。桌面與網頁共用，所以不切換分頁。
    pub(crate) fn start_search(
        &mut self,
        pattern: String,
        category: String,
        sources: &[String],
    ) -> Result<(u64, Task<Message>), String> {
        self.search_engine.readiness()?;
        if sources.is_empty() {
            return Err("沒有啟用的搜尋來源，請按「搜尋來源…」加入或啟用".into());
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
        let category = if category.is_empty() { "all".into() } else { category };
        let id = self.search_page.next_id;
        self.search_page.next_id += 1;
        let (task, handle) = Task::run(self.search_engine.search(sources, category, pattern.clone()), move |e| {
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
        self.save_search_session();
        Ok((id, task))
    }

    /// 關掉第 `index` 個搜尋（還在搜的會停止）。
    pub(crate) fn close_search(&mut self, index: usize) {
        if index >= self.search_page.jobs.len() {
            return;
        }
        self.search_page.jobs.remove(index); // 丟掉 handle 就會停止搜尋
                                             // 關掉的在前面：還是看同一個。
        if index < self.search_page.active {
            self.search_page.active -= 1;
        }
        self.search_page.active = self.search_page.active.min(self.search_page.jobs.len().saturating_sub(1));
        self.save_search_session();
    }

    pub(super) fn update_search(&mut self, message: SearchMessage) -> Task<Message> {
        match message {
            SearchMessage::QueryChanged(text) => self.search_page.query = text,
            SearchMessage::Category(c) => self.search_page.category = c.0,
            SearchMessage::Sources(choice) => {
                self.search_page.sources = choice;
                // 新的來源不支援目前的分類時，回到「所有分類」。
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
                let category = self.search_page.category.clone();
                let sources = self.selected_sources();
                match self.start_search(pattern, category, &sources) {
                    Ok((_, task)) => {
                        self.search_page.active = self.search_page.jobs.len() - 1;
                        self.save_search_session();
                        return task;
                    }
                    Err(reason) => self.notice = Some(reason),
                }
            }
            SearchMessage::Stop => {
                if let Some(job) = self.search_page.current_mut() {
                    job.stop();
                }
            }
            SearchMessage::Event(id, event) => {
                if let Some(job) = self.search_page.jobs.iter_mut().find(|j| j.id == id) {
                    match event {
                        SearchEvent::Results(results) => job.results.extend(results),
                        SearchEvent::Finished(outcome) => {
                            job.handle = None;
                            if job.status == JobStatus::Running {
                                job.status = match outcome {
                                    SearchOutcome::Done => JobStatus::Finished,
                                    SearchOutcome::Partial(error) => JobStatus::Partial(error),
                                    SearchOutcome::Failed(error) => JobStatus::Failed(error),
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
            SearchMessage::CloseTab(index) => self.close_search(index),
            SearchMessage::History(pattern) => self.search_page.query = pattern,
            SearchMessage::CycleCategory(forward) => {
                let list = self.search_categories();
                if !list.is_empty() {
                    let at = list.iter().position(|c| c.0 == self.search_page.category).unwrap_or(0);
                    let next = if forward { (at + 1) % list.len() } else { (at + list.len() - 1) % list.len() };
                    self.search_page.category = list[next].0.clone();
                }
            }
            SearchMessage::CycleSources(forward) => {
                let list = self.search_source_choices();
                if !list.is_empty() {
                    let at = list.iter().position(|c| *c == self.search_page.sources).unwrap_or(0);
                    let next = if forward { (at + 1) % list.len() } else { (at + list.len() - 1) % list.len() };
                    return self.update_search(SearchMessage::Sources(list[next].clone()));
                }
            }
            SearchMessage::Setting(change) => {
                if let Some(Dialog::Settings(form)) = &mut self.dialog {
                    match change {
                        SearchSettingChange::HistoryLength(v) => form.search.history_length = v,
                        SearchSettingChange::StoreTabs(v) => form.search.store_tabs = v,
                        SearchSettingChange::StoreResults(v) => form.search.store_results = v,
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
                Ok(fetched) => {
                    self.notice = None;
                    return self.open_fetched(fetched);
                }
                Err(error) => {
                    self.notice = Some(format!("沒辦法下載這個 torrent：{error}；可以改開說明頁手動下載"));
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
            SearchMessage::ToggleWidget => {
                self.search_widget = !self.search_widget;
                if !self.search_widget && self.page == super::Page::Search {
                    self.page = super::Page::Transfers;
                }
                self.save_search_widget();
            }
            SearchMessage::OpenSources => return self.open_dialog(Dialog::SearchSources(SourceDialog::default())),
            SearchMessage::ToggleSource(id, enabled) => {
                if let Err(error) = self.search_engine.set_enabled(&id, enabled) {
                    self.finish_source_task(Err(error));
                }
            }
            SearchMessage::RemoveSource(id) => {
                let Some(source) = self.search_engine.get(&id) else { return Task::none() };
                let name = source.name.clone();
                let result = if source.built_in {
                    Err(format!("「{name}」是內建的來源，不能移除；不想用的話取消勾選就好"))
                } else {
                    self.search_engine.remove(&id).map(|()| format!("已經移除「{name}」"))
                };
                self.finish_source_task(result);
            }
            SearchMessage::SourceName(v) => self.source_dialog().into_iter().for_each(|d| d.name.clone_from(&v)),
            SearchMessage::SourceUrl(v) => self.source_dialog().into_iter().for_each(|d| d.url.clone_from(&v)),
            SearchMessage::SourceKey(v) => self.source_dialog().into_iter().for_each(|d| d.api_key.clone_from(&v)),
            SearchMessage::ShowKey(v) => self.source_dialog().into_iter().for_each(|d| d.show_key = v),
            SearchMessage::ImportPath(v) => self.source_dialog().into_iter().for_each(|d| d.import.clone_from(&v)),
            SearchMessage::AddTorznab => {
                let Some(d) = self.source_dialog() else { return Task::none() };
                if d.busy.is_some() || d.url.trim().is_empty() {
                    return Task::none();
                }
                let (url, key) = (d.url.clone(), d.api_key.clone());
                if let Err(reason) = self.search_engine.readiness() {
                    self.finish_source_task(Err(reason));
                    return Task::none();
                }
                self.start_source_task(SourceTask::Adding);
                return Task::perform(crate::search::check_torznab(url, key), |r| {
                    Message::Search(SearchMessage::TorznabChecked(r))
                });
            }
            SearchMessage::TorznabChecked(result) => {
                let name = self.source_dialog().map(|d| d.name.clone()).unwrap_or_default();
                let result = result.and_then(|(torznab, title)| self.search_engine.add_torznab(&name, &title, torznab));
                if result.is_ok() {
                    if let Some(d) = self.source_dialog() {
                        (d.name, d.url, d.api_key) = Default::default();
                    }
                }
                self.finish_source_task(result);
            }
            SearchMessage::Import => {
                let Some(d) = self.source_dialog() else { return Task::none() };
                let source = d.import.trim().to_string();
                if d.busy.is_some() || source.is_empty() {
                    return Task::none();
                }
                if crate::search::is_web_url(&source) {
                    if let Err(reason) = self.search_engine.readiness() {
                        self.finish_source_task(Err(reason));
                        return Task::none();
                    }
                    self.start_source_task(SourceTask::Importing);
                    return Task::perform(crate::search::fetch_definition(source), |r| {
                        Message::Search(SearchMessage::ImportFetched(r))
                    });
                }
                let read = crate::search::read_definition(std::path::Path::new(&crate::local_source(&source)));
                return self.update_search(SearchMessage::ImportFetched(read));
            }
            SearchMessage::ImportFetched(result) => {
                let result = result.and_then(|text| self.search_engine.import(&text));
                if result.is_ok() {
                    self.source_dialog().into_iter().for_each(|d| d.import.clear());
                }
                self.finish_source_task(result);
            }
            SearchMessage::TestSource(id) => {
                self.start_source_task(SourceTask::Testing);
                return Task::perform(self.search_engine.test_task(&id), |r| {
                    Message::Search(SearchMessage::SourceTested(r))
                });
            }
            SearchMessage::SourceTested(result) => self.finish_source_task(result),
        }
        Task::none()
    }

    /// 來源對話框的按鍵（輸入框以外）：↑↓ 移動、空白鍵啟用／停用、Delete 移除。
    pub(super) fn source_dialog_key(&mut self, key: &iced::keyboard::Key) -> Option<Task<Message>> {
        use iced::keyboard::key::Named;
        use iced::keyboard::Key;
        let count = self.search_engine.sources.len();
        let cursor = self.source_dialog()?.cursor.min(count.saturating_sub(1));
        let source = self.search_engine.sources.get(cursor).map(|s| (s.id.clone(), s.enabled));
        match key.as_ref() {
            Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                let down = matches!(key.as_ref(), Key::Named(Named::ArrowDown));
                if let Some(d) = self.source_dialog() {
                    d.cursor = if down { (cursor + 1).min(count.saturating_sub(1)) } else { cursor.saturating_sub(1) };
                }
                Some(Task::none())
            }
            Key::Named(Named::Space) => {
                let (id, enabled) = source?;
                Some(self.update_search(SearchMessage::ToggleSource(id, !enabled)))
            }
            Key::Named(Named::Delete) => {
                let (id, _) = source?;
                Some(self.update_search(SearchMessage::RemoveSource(id)))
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
                // 不用先移到下拉選單：Ctrl+↑↓ 換分類、Ctrl+Shift+↑↓ 換來源。
                Key::Named(Named::ArrowDown | Named::ArrowUp) => {
                    let forward = matches!(key.as_ref(), Key::Named(Named::ArrowDown));
                    Some(self.update_search(if shift {
                        SearchMessage::CycleSources(forward)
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
        let visible = job.visible();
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
        if let Err(e) = storage::save_session(dir, &tabs, current.as_deref(), self.search_settings.store_results) {
            eprintln!("無法儲存搜尋分頁：{e}");
        }
    }

    /// 設定對話框按下完成：套用搜尋設定。
    pub(crate) fn apply_search_settings(&mut self, settings: SearchSettings) -> Result<(), BackendError> {
        let changed_tabs = settings.store_tabs != self.search_settings.store_tabs;
        self.search_settings = settings;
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

    /// mock 模式的範例結果（截圖與介面測試用，不連網路）。
    pub(super) fn search_demo(&mut self) {
        let site = "https://demo.example".to_string();
        let torznab = |id: &str, name: &str, enabled| crate::search::Source {
            id: id.into(),
            name: name.into(),
            enabled,
            built_in: false,
            kind: crate::search::SourceKind::Torznab(Torznab {
                url: format!("{site}/{id}"),
                api_key: String::new(),
                categories: vec!["movies".into(), "software".into()],
            }),
        };
        self.search_engine.sources.push(torznab("demo", "範例搜尋引擎", true));
        self.search_engine.sources.push(torznab("off", "停用的來源", false));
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
                engine: "範例搜尋引擎".into(),
                source: "demo".into(),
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
        SearchResult { name: name.into(), size, seeders, ..SearchResult::default() }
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
        assert_eq!(job.visible(), vec![0, 1], "名稱要包含每個詞（不分大小寫、不管順序）");
        job.pattern = "\"big bunny\"".into();
        assert!(job.visible().is_empty(), "雙引號：整個詞組");
        job.filter.names_only = false;
        assert_eq!(job.visible(), vec![2, 0, 1], "種子多的在前");
        job.filter.min_seeds = "10".into();
        job.filter.max_size = "1500".into();
        assert_eq!(job.visible(), vec![2]);
        job.filter = JobFilter { names_only: false, ..JobFilter::default() };
        job.sort = (SearchColumn::Size, false);
        assert_eq!(job.visible(), vec![1, 2, 0]);
    }
}
