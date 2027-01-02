// qbt-rs — WebUI API：製作 torrent
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent（commit d9aae7f）src/webui/api/torrentcreatorcontroller.cpp：
//   Copyright (C) 2024  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2024  Radu Carpa <radu.carpa@cern.ch>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）
//
// 和 qBittorrent 不同：沒有指定存檔位置時不寫檔，內容留在記憶體等人下載；有指定時不會蓋掉已經有的檔案，檔名一定是
// .torrent 結尾。一次做一個，其他的排隊。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use librqbit::torrent_creator::{TorrentCreatorOptions, TorrentFormat};
use serde_json::{json, Value};

use super::super::serialize;
use super::{done, Answer, ApiError, Call, Params, Reply};
use crate::app::creator::{check_output, check_source, hash_blocking, tracker_tiers, write_torrent, CreatorJob};
use crate::backend::{AddRequest, AddSource, Command, MergeTrackers, TorrentBackend};

/// 還沒做完的、全部的最多幾個；超過時丟掉最舊的已完成的。
const MAX_ACTIVE: usize = 10;
const MAX_TASKS: usize = 50;

#[derive(Clone)]
enum State {
    Queued,
    Running,
    Finished(Bytes),
    Failed(String),
}

struct Task {
    id: String,
    source: PathBuf,
    output: Option<PathBuf>,
    options: TorrentCreatorOptions,
    job: CreatorJob,
    state: State,
    added: i64,
    started: Option<i64>,
    finished: Option<i64>,
}

impl Task {
    fn is_active(&self) -> bool {
        matches!(self.state, State::Queued | State::Running)
    }
}

/// 伺服器停止時全部取消。
#[derive(Default)]
pub struct Creator {
    tasks: Arc<Mutex<Vec<Task>>>,
    /// 一次做一個：雜湊會用滿磁碟與 CPU。
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for Creator {
    fn drop(&mut self) {
        for task in lock(&self.tasks).iter() {
            task.job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn lock(tasks: &Mutex<Vec<Task>>) -> std::sync::MutexGuard<'_, Vec<Task>> {
    tasks.lock().unwrap_or_else(|e| e.into_inner())
}

fn set(tasks: &Mutex<Vec<Task>>, id: &str, change: impl FnOnce(&mut Task)) {
    if let Some(task) = lock(tasks).iter_mut().find(|t| t.id == id) {
        change(task);
    }
}

fn format_name(format: TorrentFormat) -> &'static str {
    match format {
        TorrentFormat::V1 => "v1",
        TorrentFormat::V2 => "v2",
        TorrentFormat::Hybrid => "hybrid",
    }
}

/// 用 `|` 分開、各自編碼過的網址。
fn urls(text: &str) -> Vec<String> {
    let decode = |part: &str| percent_encoding::percent_decode_str(part).decode_utf8_lossy().trim().to_string();
    text.split('|').map(decode).collect()
}

fn options(p: &Params) -> Result<TorrentCreatorOptions, ApiError> {
    let text = |name| Some(p.text(name).trim().to_string()).filter(|t| !t.is_empty());
    let piece = p.number::<u32>("pieceSize").filter(|s| *s > 0);
    if piece.is_some_and(|size| !size.is_power_of_two() || !(16 * 1024..=128 * 1024 * 1024).contains(&size)) {
        return Err(ApiError::bad_params("pieceSize 要是 16 KiB 到 128 MiB 之間的 2 的次方"));
    }
    Ok(TorrentCreatorOptions {
        format: match p.text("format").to_ascii_lowercase().as_str() {
            "v1" => TorrentFormat::V1,
            "v2" => TorrentFormat::V2,
            _ => TorrentFormat::Hybrid,
        },
        piece_length: piece,
        private: p.bool("private").unwrap_or(false),
        // 空的一行是下一層。
        trackers: tracker_tiers(&urls(p.text("trackers")).join("\n")),
        web_seeds: urls(p.text("urlSeeds")).into_iter().filter(|u| !u.is_empty()).collect(),
        comment: text("comment"),
        source: text("source"),
        created_by: Some(format!("qbt-rs {}", env!("CARGO_PKG_VERSION"))),
        creation_date: Some(serialize::now()),
        ignore_dotfiles: p.bool("ignoreDotfiles").unwrap_or(true),
    })
}

/// 做種：資料就在來源的資料夾裡。
fn seed(backend: &dyn TorrentBackend, source: &std::path::Path, data: Bytes) {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let request = AddRequest {
        source: AddSource::Bytes { name: format!("{name}.torrent"), data: data.to_vec() },
        save_path: source.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        auto_managed: None,
        category: String::new(),
        tags: Vec::new(),
        stopped: false,
        only_files: None,
        share_limits: Default::default(),
        content_layout: None,
        stop_condition: None,
        merge_trackers: MergeTrackers::Auto,
    };
    if let Err(error) = backend.execute(Command::Add(request)) {
        crate::log::log_msg(format!("製作完成，但不能開始做種：{}", error.message()), crate::log::MsgType::Warning);
    }
}

pub fn add(call: &Call) -> Answer {
    let p = call.params;
    let source = check_source(p.need("sourcePath")?).map_err(ApiError::conflict)?;
    if !source.is_absolute() {
        return Err(ApiError::conflict("來源要是完整的路徑"));
    }
    let output = match p.text("torrentFilePath").trim() {
        "" => None,
        path => {
            let path =
                if path.to_ascii_lowercase().ends_with(".torrent") { path.into() } else { format!("{path}.torrent") };
            Some(check_output(&path).map_err(ApiError::conflict)?)
        }
    };
    let options = options(p)?;
    let start_seeding = p.bool("startSeeding").unwrap_or(output.is_none());
    let id = uuid::Uuid::new_v4().to_string();
    let job = CreatorJob::default();
    let creator = &call.context.creator;
    {
        let mut tasks = lock(&creator.tasks);
        if tasks.iter().filter(|t| t.is_active()).count() >= MAX_ACTIVE {
            return Err(ApiError::conflict("還有太多沒做完的，請等前面的完成"));
        }
        if tasks.len() >= MAX_TASKS {
            if let Some(old) = tasks.iter().position(|t| !t.is_active()) {
                tasks.remove(old);
            }
        }
        tasks.push(Task {
            id: id.clone(),
            source: source.clone(),
            output: output.clone(),
            options: options.clone(),
            job: job.clone(),
            state: State::Queued,
            added: serialize::now(),
            started: None,
            finished: None,
        });
    }
    let (tasks, turn, backend) = (creator.tasks.clone(), creator.turn.clone(), call.context.backend.clone());
    let task_id = id.clone();
    tokio::runtime::Handle::current().spawn(async move {
        let _turn = turn.lock().await;
        let _ = tokio::task::spawn_blocking(move || {
            set(&tasks, &task_id, |t| (t.state, t.started) = (State::Running, Some(serialize::now())));
            let result = hash_blocking(&source, &options, &job)
                .and_then(|(data, _)| output.as_ref().map_or(Ok(()), |path| write_torrent(path, &data)).map(|()| data));
            if let (Ok(data), true) = (&result, start_seeding) {
                seed(backend.as_ref(), &source, data.clone());
            }
            set(&tasks, &task_id, |t| {
                t.finished = Some(serialize::now());
                t.state = match result {
                    Ok(data) => State::Finished(data),
                    Err(why) => State::Failed(why),
                };
            });
        })
        .await;
    });
    Ok(Reply::Json(json!({ "taskID": id })))
}

fn task_json(t: &Task) -> Value {
    let o = &t.options;
    let mut all = serialize::object(json!({
        "taskID": t.id, "sourcePath": t.source.display().to_string(), "pieceSize": o.piece_length.unwrap_or(0),
        "ignoreDotfiles": o.ignore_dotfiles, "private": o.private, "timeAdded": t.added,
        "format": format_name(o.format),
        "status": match t.state {
            State::Queued => "Queued",
            State::Running => "Running",
            State::Finished(_) => "Finished",
            State::Failed(_) => "Failed",
        },
    }));
    let mut put = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            all.insert(name.into(), value);
        }
    };
    put("comment", o.comment.clone().map(Value::from));
    put("source", o.source.clone().map(Value::from));
    put("torrentFilePath", t.output.as_ref().map(|p| p.display().to_string().into()));
    put("trackers", (!o.trackers.is_empty()).then(|| o.trackers.join(&String::new()).into()));
    put("urlSeeds", (!o.web_seeds.is_empty()).then(|| o.web_seeds.clone().into()));
    put("timeStarted", t.started.map(Value::from));
    put("timeFinished", t.finished.map(Value::from));
    match &t.state {
        State::Running => put("progress", Some(((t.job.progress() * 100.0) as u32).into())),
        State::Failed(why) => put("errorMessage", Some(why.as_str().into())),
        _ => {}
    }
    Value::Object(all)
}

pub fn status(call: &Call) -> Answer {
    let id = call.params.text("taskID");
    let tasks = lock(&call.context.creator.tasks);
    let list: Vec<Value> = tasks.iter().filter(|t| id.is_empty() || t.id == id).map(task_json).collect();
    if list.is_empty() && !id.is_empty() {
        return Err(ApiError::not_found(""));
    }
    Ok(Reply::Json(list.into()))
}

pub fn file(call: &Call) -> Answer {
    let id = call.params.need("taskID")?;
    let tasks = lock(&call.context.creator.tasks);
    let task = tasks.iter().find(|t| t.id == id).ok_or_else(|| ApiError::not_found(""))?;
    match &task.state {
        State::Finished(data) => {
            let name = task.source.file_name().map_or(id.into(), |n| n.to_string_lossy().into_owned());
            Ok(Reply::File { name: format!("{name}.torrent"), kind: "application/x-bittorrent", data: data.to_vec() })
        }
        State::Failed(_) => Err(ApiError::conflict("製作失敗，沒有檔案可以下載")),
        _ => Err(ApiError::conflict("還沒做完")),
    }
}

pub fn delete(call: &Call) -> Answer {
    let id = call.params.need("taskID")?;
    let mut tasks = lock(&call.context.creator.tasks);
    let index = tasks.iter().position(|t| t.id == id).ok_or_else(|| ApiError::not_found(""))?;
    tasks.remove(index).job.cancel.store(true, Ordering::Relaxed);
    done()
}
