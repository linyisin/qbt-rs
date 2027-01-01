// qbt-rs — librqbit 後端：新增 torrent 與新增前的預覽
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::backend::category_paths::Location;

/// 新增來源 → librqbit 的 `AddTorrent`（連結格式不對或讀不到檔案時回報）。`limit` 是 .torrent 檔
/// 大小上限（位元組，qBittorrent「進階 → .torrent 檔大小上限」）：本機檔案與讀進來的內容在這裡檢查，
/// 網址下載的由 fork 在下載時檢查（`AddTorrentOptions::torrent_file_size_limit`）。
pub(super) fn add_torrent_source(source: &AddSource, limit: u64) -> Result<AddTorrent<'static>, BackendError> {
    match source {
        AddSource::Url(url) => {
            let url = url.trim();
            let lower = url.to_lowercase();
            let valid = lower.starts_with("magnet:") || lower.starts_with("http://") || lower.starts_with("https://");
            if !valid {
                return Err(BackendError::new("這不是有效的磁力連結或網址", "請確認連結以 magnet: 或 http(s):// 開頭"));
            }
            Ok(AddTorrent::from_url(url.to_string()))
        }
        AddSource::File(path) => {
            let path = path.trim();
            if let Some(len) = std::fs::metadata(path).ok().map(|m| m.len()).filter(|&len| len > limit) {
                return Err(torrent_too_large(Some(len), limit));
            }
            AddTorrent::from_local_filename(path).map_err(|e| {
                BackendError::new(format!("讀不到檔案「{path}」"), "請確認路徑正確，而且是 .torrent 檔")
                    .with_detail(format!("{e:#}"))
            })
        }
        AddSource::Bytes { data, .. } if data.len() as u64 > limit => {
            Err(torrent_too_large(Some(data.len() as u64), limit))
        }
        AddSource::Bytes { data, .. } => Ok(AddTorrent::from_bytes(data.clone())),
    }
}

/// 預覽最多等多久（磁力連結要先從 DHT／tracker 找到 peer 才拿得到 metadata）。
pub(super) const PREVIEW_TIMEOUT: Duration = Duration::from_secs(90);

/// 副檔名是 .torrent（加入後刪除檔案前檢查，避免刪到別的檔案）。
pub(super) fn is_torrent_file(path: &str) -> bool {
    std::path::Path::new(path).extension().is_some_and(|e| e.eq_ignore_ascii_case("torrent"))
}

/// 一個還沒完成的新增要求；完成（不管成功或失敗）時自動扣掉。
struct Adding(Arc<Shared>);

impl Adding {
    fn start(shared: &Arc<Shared>) -> Adding {
        shared.lock().adding += 1;
        Adding(Arc::clone(shared))
    }
}

impl Drop for Adding {
    fn drop(&mut self) {
        self.0.lock().adding -= 1;
    }
}

/// 一個還沒做完的移除；做完（不管成功或失敗）時自動扣掉。
///
/// torrent 一開始移除就從清單消失，但續傳檔、資料檔與資料庫的內容之後才刪。這段時間重新加入同一個
/// torrent 的話，新的那份會被一起刪掉，所以新增都要先等移除做完。
pub(super) struct Removing(Arc<Shared>);

impl Removing {
    /// 要在送出移除的當下呼叫（不是等背景工作開始），接著送出的新增才看得到。
    pub(super) fn start(shared: &Arc<Shared>) -> Removing {
        shared.removing.send_modify(|n| *n += 1);
        Removing(Arc::clone(shared))
    }
}

impl Drop for Removing {
    fn drop(&mut self) {
        self.0.removing.send_modify(|n| *n -= 1);
    }
}

impl Shared {
    /// 新增 torrent。引擎還在啟動時先排隊，啟動完成後再加入（例如命令列帶進來的 torrent）。
    pub(super) fn add(self: &Arc<Self>, request: AddRequest, extras: AddExtras) -> Result<(), BackendError> {
        let Some(engine) = self.engine.get() else {
            self.lock().pending_adds.push((request, extras));
            return Ok(());
        };
        let size_limit = self.lock().downloads.torrent_file_size_limit();
        let add = add_torrent_source(&request.source, size_limit)?;
        if request.only_files.as_ref().is_some_and(Vec::is_empty) {
            return Err(BackendError::new("沒有勾選任何檔案", "請至少勾選一個要下載的檔案"));
        }
        // 使用者選的「儲存到」是 qBittorrent 的 save path：多檔案的 torrent 仍要放在以 torrent 命名的
        // 子資料夾裡，所以用 fork 的 `save_path` 而不是 `output_folder`（後者會把檔案直接散在資料夾裡）。
        // 沒有填就用設定裡的預設儲存路徑。
        let (extra_trackers, downloads) = {
            let state = self.lock();
            // 同 qBittorrent：自動加到新下載的 tracker（fork 不會加到私人 torrent）。
            (state.auto_trackers.trackers(&state.trackers_from_url), state.downloads.clone())
        };
        let category = request.category.trim().trim_matches('/').to_string();
        let rules = self.lock().path_rules();
        // 沒有指定時：預設自動管理、而且沒有選路徑才自動（`SessionImpl::initLoadTorrentParams`）。
        let chosen = request.save_path.trim();
        let auto_managed = request.auto_managed.unwrap_or(chosen.is_empty() && downloads.auto.by_default);
        let location = if auto_managed {
            rules.location(&category, false)
        } else {
            let base = if downloads.auto.category_paths_in_manual { category.as_str() } else { "" };
            // 完整的路徑會取代前面的；沒有填就是預設（或分類的）儲存路徑。
            let save_path = match chosen {
                "" => rules.save_path(base),
                path => rules.save_path(base).join(path),
            };
            // 未完成的放在另一個路徑（qBittorrent `TempPathEnabled`）：完成後再搬到儲存路徑。
            let own = || rules.download_path(base).or_else(|| rules.download_path(""));
            match downloads.use_download_path.then(own).flatten() {
                Some(now) if now != save_path => Location { now, when_finished: Some(save_path) },
                _ => Location { now: save_path, when_finished: None },
            }
        };
        let move_on_finish = location.when_finished.map(|p| p.display().to_string());
        let engine_path = location.now.display().to_string();
        // 和 session 的資料夾相同時不傳，交給 librqbit 的預設行為。
        let save_path = (!engine_path.is_empty() && std::path::Path::new(&engine_path) != self.config.download_dir)
            .then_some(engine_path);
        // 排除的檔名（qBittorrent 只在沒有指定檔案時套用；磁力連結在拿到 metadata 後由 fork 套用）。
        let excluded_file_names = (downloads.excluded_enabled
            && (downloads.exclude_no_extension || !downloads.excluded_names.is_empty()))
        .then(|| librqbit::ExcludedFileNames {
            patterns: downloads
                .excluded_names
                .iter()
                .map(|w| format!(r"\A(?:{})\z", crate::rss::rule::wildcard_to_regex(w.trim())))
                .collect(),
            without_extension: downloads.exclude_no_extension,
        });
        // 停止條件（qBittorrent `TorrentImpl::setStopCondition`）：「收到 metadata 時」在這裡等於加入後
        // 不要開始（librqbit 新增磁力連結時會先拿到 metadata 才加入）；「檔案檢查完成時」在輪詢時處理。
        let stop_condition = if request.stopped {
            crate::backend::StopCondition::None
        } else {
            request.stop_condition.unwrap_or(downloads.stop_condition)
        };
        let stopped = request.stopped || stop_condition == crate::backend::StopCondition::MetadataReceived;
        let content_layout = match request.content_layout.unwrap_or(downloads.content_layout) {
            crate::backend::ContentLayout::Original => librqbit::ContentLayout::Original,
            crate::backend::ContentLayout::Subfolder => librqbit::ContentLayout::Subfolder,
            crate::backend::ContentLayout::NoSubfolder => librqbit::ContentLayout::NoSubfolder,
        };
        // 已經在清單裡時（qBittorrent `AddTorrentManager::handleDuplicateTorrent`）：照設定合併 tracker，
        // 手動加入而且設定要詢問時先不合併，問過使用者再說（`GUIAddTorrentManager`）。
        let ask_merge = request.merge_trackers == MergeTrackers::Ask
            && downloads.show_add_dialog
            && downloads.confirm_merge_trackers;
        let merge = match request.merge_trackers {
            MergeTrackers::Yes => true,
            MergeTrackers::Ask if ask_merge => false,
            MergeTrackers::Auto | MergeTrackers::Ask => downloads.merge_trackers,
        };
        let duplicate_request = request.clone();
        let options = AddTorrentOptions {
            paused: stopped,
            content_layout,
            merge_trackers_on_duplicate: merge,
            torrent_file_size_limit: Some(size_limit),
            save_path,
            trackers: Some(extra_trackers.urls().map(|u| u.to_string()).collect()),
            tracker_tiers: Some(extra_trackers.iter().map(|t| t.tier).collect()),
            excluded_file_names,
            only_files: request.only_files.clone(),
            // 同 qBittorrent：資料夾裡已經有的檔案先檢查，能用的部分就不必重新下載。
            overwrite: true,
            ..AddTorrentOptions::default()
        };
        let share_limits = request.share_limits;
        let tags: BTreeSet<String> =
            request.tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
        // 加入後刪除 .torrent 檔（qBittorrent `TorrentFileGuard`；只刪副檔名是 .torrent 的檔案）。
        let delete_file = match &request.source {
            AddSource::File(path)
                if downloads.delete_torrent_file != TorrentFileDelete::Never && is_torrent_file(path) =>
            {
                Some(PathBuf::from(path))
            }
            _ => None,
        };

        let session = Arc::clone(&engine.session);
        let shared = Arc::clone(self);
        let adding = Adding::start(self);
        self.spawn(async move {
            let _adding = adding;
            // `shared` 還在，所以不會因為沒有傳送端而失敗。
            let _ = shared.removing.subscribe().wait_for(|n| *n == 0).await;
            let response = session.add_torrent(add, Some(options)).await.map_err(|e| {
                let detail = format!("{e:#}");
                if detail.contains("no known way to resolve peers") {
                    BackendError::new(
                        "找不到這個磁力連結的下載來源",
                        "連結裡沒有 tracker，而且 DHT 已關閉；請開啟 DHT（不要加 --no-dht），或改用含 tracker 的連結",
                    )
                    .with_detail(detail)
                } else if is_torrent_too_large(&detail) {
                    torrent_too_large(None, size_limit).with_detail(detail)
                } else if let Some(e) = v2_add_error(&detail) {
                    e
                } else {
                    BackendError::new("無法新增 torrent", "請確認連結或檔案正確、網路連線正常，再試一次").with_detail(detail)
                }
            })?;
            let (handle, already) = match response {
                AddTorrentResponse::Added(_, handle) => (handle, false),
                AddTorrentResponse::AlreadyManaged(_, handle) => (handle, true),
                AddTorrentResponse::ListOnly(_) => return Ok(()),
            };
            if already {
                let name = handle.name().unwrap_or_else(|| handle.info_hash().as_string());
                let private = handle.with_metadata(|m| m.info.info().private).unwrap_or(false);
                let mut state = shared.lock();
                if ask_merge {
                    state.duplicates.push(crate::backend::DuplicateTorrent {
                        name,
                        private,
                        merge_default: downloads.merge_trackers,
                        request: duplicate_request,
                    });
                    return Ok(());
                }
                // 同 qBittorrent 的執行紀錄：「偵測到重複加入的 torrent……結果：……」。
                let result = if !merge {
                    "合併 tracker 已停用"
                } else if private {
                    "私人 torrent 不能合併 tracker"
                } else {
                    "已合併新來源的 tracker"
                };
                crate::log::log_msg(
                    format!("偵測到重複加入的 torrent「{name}」，結果：{result}"),
                    crate::log::MsgType::Normal,
                );
                if merge && !private {
                    // 合併後的 tracker 清單記進資料庫（重新啟動時照這份設定）。
                    let hash = handle.info_hash().as_string();
                    if let Some(meta) = state.meta.get_mut(&hash) {
                        meta.trackers = Some(handle.trackers());
                        state.save_meta(&hash);
                    }
                    return Ok(());
                }
                let how = if private {
                    "私人 torrent 只能用它自己的 tracker".to_string()
                } else {
                    "不需要再新增一次；要合併新來源的 tracker，請在「設定 → 下載」開啟「合併 tracker 到已存在的 torrent」".to_string()
                };
                return Err(BackendError::new(format!("「{name}」已經在清單裡了"), how));
            }
            if let Some(file) = delete_file {
                if let Err(e) = std::fs::remove_file(&file) {
                    eprintln!("無法刪除已加入的 .torrent 檔 {}：{e}", file.display());
                }
            }
            let hash = handle.info_hash().as_string();
            let mut state = shared.lock();
            state.arriving.remove(&hash);
            state.meta.insert(
                hash.clone(),
                TorrentMeta {
                    category,
                    tags,
                    added_on: Some(now_unix()),
                    user_stopped: Some(stopped),
                    share_limits,
                    move_on_finish,
                    auto_managed,
                    name_override: extras.name.filter(|n| !n.trim().is_empty()),
                    forced: extras.forced && !stopped,
                    sequential: extras.sequential,
                    first_last_piece: extras.first_last_piece,
                    download_limit: extras.download_limit,
                    upload_limit: extras.upload_limit,
                    ..TorrentMeta::default()
                },
            );
            state.save_meta(&hash);
            state.reload_labels();
            crate::log::log_msg(format!("已新增 torrent「{}」", handle.name().unwrap_or_else(|| hash.clone())), crate::log::MsgType::Normal);
            let runtime = Runtime {
                engine_id: Some(handle.id()),
                stop_after_check: stop_condition == crate::backend::StopCondition::FilesChecked,
                ..Runtime::default()
            };
            state.runtime.insert(hash.clone(), runtime);
            if state.downloads.run_on_added_enabled {
                state.run_on_added.push(hash);
            }
            Ok(())
        });
        Ok(())
    }
}

impl LibrqbitBackend {
    pub(super) fn run_preview(&self, source: AddSource) -> PreviewFuture {
        let session = self.shared.engine.get().map(|e| Arc::clone(&e.session));
        let size_limit = self.shared.lock().downloads.torrent_file_size_limit();
        Box::pin(async move {
            let session = session.ok_or_else(not_ready)?;
            let add = add_torrent_source(&source, size_limit)?;
            // list_only：librqbit 只取得 metadata、不加入 torrent。
            let options = AddTorrentOptions {
                list_only: true,
                torrent_file_size_limit: Some(size_limit),
                ..AddTorrentOptions::default()
            };
            let response = tokio::time::timeout(PREVIEW_TIMEOUT, session.add_torrent(add, Some(options)))
                .await
                .map_err(|_| {
                    BackendError::new(
                        "等了很久還是拿不到這個 torrent 的檔案清單",
                        "可能目前沒有人分享，請稍後再試；也可以直接按「新增」下載全部檔案",
                    )
                })?
                .map_err(|e| {
                    let detail = format!("{e:#}");
                    if is_torrent_too_large(&detail) {
                        return torrent_too_large(None, size_limit).with_detail(detail);
                    }
                    v2_add_error(&detail).unwrap_or_else(|| {
                        BackendError::new("無法讀取這個 torrent 的檔案清單", "請確認連結或檔案正確、網路連線正常")
                            .with_detail(detail)
                    })
                })?;
            match response {
                // librqbit 的 list_only 先於「已經在清單裡」的檢查，所以要自己查（同 qBittorrent 在新增
                // 對話框就提示）。
                AddTorrentResponse::ListOnly(list) if session.get(TorrentIdOrHash::Hash(list.info_hash)).is_some() => {
                    Err(BackendError::new("這個 torrent 已經在清單裡了", "不需要再新增一次"))
                }
                AddTorrentResponse::ListOnly(list) => {
                    let name = list
                        .info
                        .name()
                        .map(std::borrow::Cow::into_owned)
                        .unwrap_or_else(|| list.info_hash.as_string());
                    let files = list
                        .info
                        .iter_file_details()
                        .enumerate()
                        .filter(|(_, fd)| !fd.attrs().padding)
                        .map(|(index, fd)| PreviewFile { index, path: fd.filename.to_vec().join("/"), size: fd.len })
                        .collect();
                    Ok(TorrentPreview { name, files })
                }
                AddTorrentResponse::AlreadyManaged(..) => {
                    Err(BackendError::new("這個 torrent 已經在清單裡了", "不需要再新增一次"))
                }
                AddTorrentResponse::Added(..) => {
                    Err(BackendError::new("讀取檔案清單時意外加入了這個 torrent", "請到清單裡確認，需要的話把它移除"))
                }
            }
        })
    }
}
