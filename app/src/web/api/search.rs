// qbt-rs — WebUI API：搜尋
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）src/webui/api/searchcontroller.cpp：
//   Copyright (C) 2024  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2018  Thomas Piccirello <thomas@piccirello.com>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 和 qBittorrent 不同：
//   - 「外掛」是 qbt-rs 的搜尋來源（Torznab 與設定檔）。`installPlugin` 只接受設定檔的網址或上傳的設定檔，不讀
//     這台電腦上的路徑；另外有 `addTorznab`、`testPlugin`。
//   - 網頁開始的搜尋也會出現在桌面的搜尋分頁，反過來也是。
//   - `downloadTorrent` 只能下載搜尋結果裡有的。
//   - `status` 多一個 `message`（失敗的原因）。

use iced::Task;
use serde_json::{json, Value};

use super::{done, split, Answer, ApiError, Call, Reply};
use crate::app::{App, JobStatus, SearchJob};
use crate::backend::{AddRequest, AddSource, Command, MergeTrackers};
use crate::search::{category_name, Fetched, SearchResult, Source};

/// 同時最多幾個還在搜尋的。
const MAX_RUNNING: usize = 5;

/// 我們的編號從 0 開始，但是 API 的 0 是「全部」。
fn public_id(job: &SearchJob) -> u64 {
    job.id + 1
}

fn find(app: &App, id: u64) -> Option<usize> {
    app.search_page.jobs.iter().position(|j| public_id(j) == id)
}

fn running(job: &SearchJob) -> &'static str {
    if job.status == JobStatus::Running {
        "Running"
    } else {
        "Stopped"
    }
}

fn job_id(call: &Call) -> Result<u64, ApiError> {
    call.params.need("id")?;
    call.params.number("id").ok_or_else(|| ApiError::not_found(""))
}

pub fn start(call: &Call) -> Answer {
    let pattern = call.params.need("pattern")?.trim().to_string();
    let category = call.params.need("category")?.trim().to_string();
    let wanted: Vec<String> = split(call.params.need("plugins")?, '|').into_iter().map(str::to_string).collect();
    if pattern.is_empty() {
        return Err(ApiError::bad_params("請先輸入要搜尋的關鍵字"));
    }
    let id = call.on_desktop(move |app| {
        if app.search_page.jobs.iter().filter(|j| j.status == JobStatus::Running).count() >= MAX_RUNNING {
            return (Err(format!("最多同時搜尋 {MAX_RUNNING} 個，請等前面的完成或先停止")), Task::none());
        }
        let only = match wanted.as_slice() {
            [one] => one.to_lowercase(),
            _ => String::new(),
        };
        let chosen = |s: &&Source| match only.as_str() {
            "all" => true,
            "enabled" | "multi" => s.enabled,
            _ => wanted.contains(&s.id),
        };
        let sources: Vec<String> = app.search_engine.sources.iter().filter(chosen).map(|s| s.id.clone()).collect();
        match app.start_search(pattern, category, &sources) {
            Ok((id, task)) => (Ok(id + 1), task),
            Err(why) => (Err(why), Task::none()),
        }
    })?;
    Ok(Reply::Json(json!({ "id": id.map_err(ApiError::conflict)? })))
}

pub fn stop(call: &Call) -> Answer {
    let id = job_id(call)?;
    let found = call.on_desktop(move |app| {
        let index = find(app, id);
        if let Some(index) = index {
            app.search_page.jobs[index].stop();
        }
        (index.is_some(), Task::none())
    })?;
    if found {
        done()
    } else {
        Err(ApiError::not_found(""))
    }
}

pub fn delete(call: &Call) -> Answer {
    let id = job_id(call)?;
    let found = call.on_desktop(move |app| {
        let index = find(app, id);
        if let Some(index) = index {
            app.close_search(index);
        }
        (index.is_some(), Task::none())
    })?;
    if found {
        done()
    } else {
        Err(ApiError::not_found(""))
    }
}

pub fn status(call: &Call) -> Answer {
    let id = call.params.number::<u64>("id").unwrap_or(0);
    let jobs: Vec<Value> = call.on_desktop(move |app| {
        let jobs = app.search_page.jobs.iter().filter(|j| id == 0 || public_id(j) == id);
        let one = |j: &SearchJob| {
            json!({
                "id": public_id(j), "status": running(j), "pattern": j.pattern,
                "total": j.results.len(), "message": j.status_text(),
            })
        };
        (jobs.map(one).collect(), Task::none())
    })?;
    if jobs.is_empty() && id != 0 {
        return Err(ApiError::not_found(""));
    }
    Ok(Reply::Json(jobs.into()))
}

fn result_json(r: &SearchResult) -> Value {
    json!({
        "fileName": r.name, "fileUrl": r.file_url, "fileSize": r.size,
        "nbSeeders": r.seeders, "nbLeechers": r.leechers,
        "engineName": r.source, "engineFullName": r.engine,
        "siteUrl": r.site_url, "descrLink": r.desc_link, "pubDate": r.pub_date.unwrap_or(-1),
    })
}

pub fn results(call: &Call) -> Answer {
    let id = job_id(call)?;
    let limit = call.params.number::<i64>("limit").filter(|l| *l > 0).map_or(usize::MAX, |l| l as usize);
    let offset = call.params.number::<i64>("offset").unwrap_or(0);
    let found = call.on_desktop(move |app| {
        let Some(index) = find(app, id) else { return (Err(ApiError::not_found("")), Task::none()) };
        let job = &app.search_page.jobs[index];
        let total = job.results.len();
        // 負的是從後面數。
        let from = if offset < 0 { total as i64 + offset } else { offset };
        let Some(from) = usize::try_from(from).ok().filter(|f| *f <= total) else {
            return (Err(ApiError::conflict("offset 超出範圍")), Task::none());
        };
        let list: Vec<SearchResult> = job.results.iter().skip(from).take(limit).cloned().collect();
        (Ok((running(job), total, list)), Task::none())
    })?;
    let (status, total, list) = found?;
    let results: Vec<Value> = list.iter().map(result_json).collect();
    Ok(Reply::Json(json!({ "status": status, "results": results, "total": total })))
}

fn add(source: AddSource, stopped: bool) -> Command {
    Command::Add(AddRequest {
        source,
        save_path: String::new(),
        auto_managed: None,
        category: String::new(),
        tags: Vec::new(),
        stopped,
        only_files: None,
        share_limits: Default::default(),
        content_layout: None,
        stop_condition: None,
        merge_trackers: MergeTrackers::Auto,
    })
}

/// 等一件要連網路的事；這裡是可以等的執行緒。
fn wait<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Handle::current().block_on(work)
}

pub fn download(call: &Call) -> Answer {
    let (url, source) = (call.params.need("torrentUrl")?.to_string(), call.params.need("pluginName")?.to_string());
    // 只有搜尋結果裡有的：有些連結帶著來源的金鑰，也不讓人拿這個功能去抓任意的位址。
    let task = call.on_desktop(move |app| {
        let mut results = app.search_page.jobs.iter().flat_map(|j| &j.results);
        let found = results.find(|r| r.file_url == url && r.source == source).cloned();
        (found.map(|r| app.search_engine.download_task(&r)), Task::none())
    })?;
    let task = task.ok_or_else(|| ApiError::not_found("這筆結果已經不在了，請重新搜尋"))?;
    let backend = &call.context.backend;
    let stopped = backend.download_settings().is_some_and(|d| d.add_stopped);
    match wait(task).map_err(ApiError::conflict)? {
        Fetched::Magnet(link) => backend.execute(add(AddSource::Url(link), stopped))?,
        Fetched::File(path) => {
            let data = std::fs::read(&path);
            let _ = std::fs::remove_file(&path);
            let data = data.map_err(|_| ApiError::conflict("讀不到剛下載的 torrent 檔，請再試一次"))?;
            backend.execute(add(AddSource::Bytes { name: "search.torrent".into(), data }, stopped))?;
        }
    }
    done()
}

// ───────────────────────────── 來源 ─────────────────────────────

pub fn plugins(call: &Call) -> Answer {
    let sources = call.on_desktop(|app| (app.search_engine.sources.clone(), Task::none()))?;
    let category = |id: &str| json!({ "id": id, "name": category_name(id) });
    let one = |s: &Source| {
        let mut categories = s.categories();
        categories.sort();
        json!({
            "name": s.id, "fullName": s.name, "version": "", "url": s.url(), "enabled": s.enabled,
            "supportedCategories":
                std::iter::once("all").chain(categories.iter().map(String::as_str)).map(category).collect::<Vec<_>>(),
            "builtIn": s.built_in, "kind": s.kind_name(),
        })
    };
    Ok(Reply::Json(sources.iter().map(one).collect::<Vec<_>>().into()))
}

/// 改來源；成功時回傳說明。
fn change(call: &Call, work: impl FnOnce(&mut App) -> Result<String, String> + Send + 'static) -> Answer {
    let result = call.on_desktop(move |app| (work(app), Task::none()))?;
    Ok(Reply::Text(result.map_err(ApiError::conflict)?))
}

fn names(call: &Call) -> Result<Vec<String>, ApiError> {
    Ok(split(call.params.need("names")?, '|').into_iter().map(str::to_string).collect())
}

pub fn enable(call: &Call) -> Answer {
    call.params.need("enable")?;
    let (names, on) = (names(call)?, call.params.bool("enable").unwrap_or(false));
    change(call, move |app| names.iter().try_for_each(|n| app.search_engine.set_enabled(n, on)).map(|()| String::new()))
}

pub fn uninstall(call: &Call) -> Answer {
    let names = names(call)?;
    change(call, move |app| {
        if let Some(s) = app.search_engine.sources.iter().find(|s| s.built_in && names.contains(&s.id)) {
            return Err(format!("「{}」是內建的來源，不能移除；不想用的話停用就好", s.name));
        }
        names.iter().try_for_each(|n| app.search_engine.remove(n)).map(|()| String::new())
    })
}

pub fn install(call: &Call) -> Answer {
    let mut definitions = Vec::new();
    for (_, data) in &call.params.files {
        definitions.push(String::from_utf8_lossy(data).into_owned());
    }
    for url in call.params.list("sources") {
        if !crate::search::is_web_url(url) {
            return Err(ApiError::conflict("只能用 http:// 或 https:// 的網址，或上傳設定檔"));
        }
        definitions.push(wait(crate::search::fetch_definition(url.to_string())).map_err(ApiError::conflict)?);
    }
    if definitions.is_empty() {
        return Err(ApiError::bad_params("請輸入設定檔的網址，或上傳設定檔"));
    }
    change(call, move |app| {
        let results: Result<Vec<String>, String> = definitions.iter().map(|d| app.search_engine.import(d)).collect();
        results.map(|r| r.join("\n"))
    })
}

pub fn add_torznab(call: &Call) -> Answer {
    let p = call.params;
    let (name, url, key) = (p.text("name").to_string(), p.need("url")?.to_string(), p.text("apiKey").to_string());
    if !crate::search::is_web_url(url.trim()) {
        return Err(ApiError::conflict("Torznab 的網址要用 http:// 或 https:// 開頭"));
    }
    let (torznab, title) = wait(crate::search::check_torznab(url, key)).map_err(ApiError::conflict)?;
    change(call, move |app| app.search_engine.add_torznab(&name, &title, torznab))
}

pub fn test(call: &Call) -> Answer {
    let name = call.params.need("name")?.to_string();
    let task = call.on_desktop(move |app| (app.search_engine.test_task(&name), Task::none()))?;
    Ok(Reply::Text(wait(task).map_err(ApiError::conflict)?))
}
