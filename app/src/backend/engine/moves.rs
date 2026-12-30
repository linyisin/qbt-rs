// qbt-rs — librqbit 後端：搬移檔案，以及自動 torrent 管理
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent `TorrentImpl::adjustStorageLocation`、`setAutoTMMEnabled`、`setCategory` 與
// `SessionImpl::setCategoryOptions`、`setSavePath`。路徑的規則在 backend/category_paths.rs。
//
// 要搬的（使用者指定位置、自動管理、下載完成後搬到儲存路徑）都先記在 `State::moves`，每次輪詢時才開始：
// 正在檢查的等檢查完，正在搬的等搬完（同 qBittorrent 的搬移佇列），不會同時搬同一個 torrent。每個
// torrent 只記最後要去的地方。這份清單不存檔，所以重新啟動不會搬任何檔案。

use super::refresh::Items;
use super::*;
use crate::backend::category_paths::{self, CategoryPaths, Effect, PathRules};

/// 搬去哪裡。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    /// 自動管理：開始搬的時候才照分類與設定算，之前又改了也會用最新的。
    Category,
    /// 下載完成後搬到儲存路徑。
    SavePath(String),
    /// 使用者指定的位置。
    Chosen(PathBuf),
}

/// 搬完要執行的「下載完成時」外部程式。
pub(super) type AfterMove = Option<(String, crate::autorun::RunInfo)>;

/// 一個等著搬、或正在搬的 torrent。
pub(super) struct PendingMove {
    target: Target,
    after: AfterMove,
    running: bool,
    /// 搬的時候目的地又變了：搬完再看一次。
    again: bool,
}

pub(super) type PendingMoves = HashMap<String, PendingMove>;

/// 現在不能搬，之後會好的（正在檢查、正在搬）。
fn is_temporary(detail: &str) -> bool {
    detail.contains("being checked") || detail.contains("already being moved")
}

/// 搬移失敗的說明。
fn move_error(detail: String) -> BackendError {
    if detail.contains("destination file already exists") {
        BackendError::new("目的地已經有同名的檔案，沒有搬移任何檔案", "請換一個資料夾，或先把那些檔案移走")
    } else {
        BackendError::new(
            "無法搬移檔案，已經搬過去的檔案都搬回原處了",
            "請確認目的地資料夾可以寫入、空間足夠，再試一次",
        )
    }
    .with_detail(detail)
}

impl State {
    pub(super) fn path_rules(&self) -> PathRules {
        PathRules::new(&self.downloads, &self.category_paths)
    }

    fn request_move(&mut self, hash: &str, target: Target, after: AfterMove) {
        match self.moves.get_mut(hash) {
            Some(pending) => {
                pending.again = pending.running;
                pending.target = target;
                pending.after = after.or_else(|| pending.after.take());
            }
            None => {
                self.moves.insert(hash.to_string(), PendingMove { target, after, running: false, again: false });
            }
        }
    }

    /// 自動管理的 torrent 搬到分類決定的位置（手動管理的不動）。
    fn relocate(&mut self, hash: &str) {
        if self.meta.get(hash).is_some_and(|m| m.auto_managed) {
            self.request_move(hash, Target::Category, None);
        }
    }

    /// 改成手動管理：檔案留在現在的位置，還沒開始的搬移取消。
    pub(super) fn make_manual(&mut self, hash: &str) {
        let Some(meta) = self.meta.get_mut(hash).filter(|m| m.auto_managed) else { return };
        meta.auto_managed = false;
        self.cancel_move(hash);
        self.save_meta(hash);
    }

    /// 取消還沒開始的搬移。
    fn cancel_move(&mut self, hash: &str) {
        match self.moves.get_mut(hash) {
            Some(pending) if pending.running => pending.again = false,
            Some(pending) if pending.target == Target::Category => {
                self.moves.remove(hash);
            }
            _ => {}
        }
    }

    /// 換分類（`TorrentImpl::setCategory`）。
    pub(super) fn change_category(&mut self, hash: &str, category: &str) {
        let Some(meta) = self.meta.get(hash).filter(|m| m.category != category) else { return };
        let effect = category_paths::effect(meta.auto_managed, true, self.downloads.auto.manual_on_category_change);
        // 要在換分類之前改成手動，才不會用新分類的路徑。
        if effect == Effect::BecomesManual {
            self.make_manual(hash);
        }
        if let Some(meta) = self.meta.get_mut(hash) {
            meta.category = category.to_string();
        }
        self.save_meta(hash);
        if effect == Effect::Relocates {
            self.relocate(hash);
        }
    }

    /// 路徑的設定從 `before` 變成現在這樣：受影響的 torrent 改成手動或搬過去。
    pub(super) fn paths_changed(&mut self, before: &PathRules, manual_instead: bool) {
        let after = self.path_rules();
        let affected: Vec<(String, Effect)> = self
            .meta
            .iter()
            .map(|(hash, m)| {
                (
                    hash.clone(),
                    category_paths::effect(m.auto_managed, before.moves(&after, &m.category), manual_instead),
                )
            })
            .collect();
        let (mut manual, mut moving) = (0, 0);
        for (hash, effect) in affected {
            match effect {
                Effect::Nothing => {}
                Effect::BecomesManual => {
                    self.make_manual(&hash);
                    manual += 1;
                }
                Effect::Relocates => {
                    self.relocate(&hash);
                    moving += 1;
                }
            }
        }
        if manual > 0 {
            crate::log::log_msg(
                format!("路徑改變了：{manual} 個 torrent 改成手動管理，檔案留在原處"),
                crate::log::MsgType::Info,
            );
        }
        if moving > 0 {
            crate::log::log_msg(
                format!("路徑改變了：{moving} 個自動管理的 torrent 要搬到新的位置"),
                crate::log::MsgType::Info,
            );
        }
    }
}

impl LibrqbitBackend {
    /// 開關自動管理（`TorrentImpl::setAutoTMMEnabled`）：開啟時搬到分類的位置，關閉時留在原處。
    pub(super) fn set_auto_managed(&self, ids: &[TorrentId], enabled: bool) {
        let mut state = self.shared.lock();
        for id in ids {
            let hash = id.as_str();
            if !enabled {
                state.make_manual(hash);
            } else if let Some(meta) = state.meta.get_mut(hash).filter(|m| !m.auto_managed) {
                meta.auto_managed = true;
                state.save_meta(hash);
                state.relocate(hash);
            }
        }
    }

    /// 改分類的路徑（`SessionImpl::setCategoryOptions`）；分類不存在時先建立。
    pub(super) fn set_category_paths(&self, category: &str, paths: CategoryPaths) -> Result<(), BackendError> {
        let category = category.trim().trim_matches('/').to_string();
        if category.is_empty() {
            return Err(BackendError::new("分類名稱不能是空白", "請輸入分類名稱"));
        }
        let paths = category_paths::checked(paths)?;
        let mut state = self.shared.lock();
        let before = state.path_rules();
        state.persist(|store| store.set_category_paths(&category, &paths));
        if paths == CategoryPaths::default() {
            state.category_paths.remove(&category);
        } else {
            state.category_paths.insert(category, paths);
        }
        let manual_instead = state.downloads.auto.manual_on_category_path_change;
        state.paths_changed(&before, manual_instead);
        state.reload_labels();
        Ok(())
    }

    /// 下載完成：搬到儲存路徑，搬完才執行外部程式。自動管理的重新算一次：剛換的分類可能還沒處理。
    pub(super) fn move_finished(state: &mut State, hash: &str, target: String, after: AfterMove) {
        let auto = state.meta.get(hash).is_some_and(|m| m.auto_managed);
        state.request_move(hash, if auto { Target::Category } else { Target::SavePath(target) }, after);
    }

    /// 開始可以搬的（每次輪詢）。
    pub(super) fn start_moves(&self, engine: &Engine, state: &mut State, items: &Items) {
        let waiting: Vec<String> = state
            .moves
            .iter()
            .filter(|(hash, m)| !m.running && !state.leaving.contains(*hash))
            .map(|(hash, _)| hash.clone())
            .collect();
        for hash in waiting {
            let Some(item) = items.values().find(|i| i.hash == hash) else {
                // 已經移除了。
                state.moves.remove(&hash);
                continue;
            };
            // 檢查完才知道下載完了沒，也才能搬。
            if matches!(item.stats.state, TorrentStatsState::Initializing { .. }) || item.handle.is_moving() {
                continue;
            }
            let Some(target) = state.moves.get(&hash).map(|m| m.target.clone()) else { continue };
            let target = match target {
                Target::SavePath(path) => PathBuf::from(path),
                Target::Chosen(path) => path,
                Target::Category => {
                    let rules = state.path_rules();
                    // 已經改成手動管理的不搬。
                    let Some(meta) = state.meta.get_mut(&hash).filter(|m| m.auto_managed) else {
                        state.moves.remove(&hash);
                        continue;
                    };
                    // 完成過的不再搬回未完成的資料夾（qBittorrent `m_hasFinishedStatus`）。
                    let finished = item.stats.finished || meta.completed_on.is_some();
                    let location = rules.location(&meta.category, finished);
                    let when_finished = location.when_finished.map(|p| p.display().to_string());
                    if meta.move_on_finish != when_finished {
                        meta.move_on_finish = when_finished;
                        state.save_meta(&hash);
                    }
                    location.now
                }
            };
            if target == item.handle.save_path() {
                if let Some(done) = state.moves.remove(&hash) {
                    self.run_after_move(state, done.after);
                }
                continue;
            }
            if let Some(pending) = state.moves.get_mut(&hash) {
                pending.running = true;
            }
            let session = Arc::clone(&engine.session);
            let handle = Arc::clone(&item.handle);
            let shared = Arc::clone(&self.shared);
            self.shared.runtime.spawn(async move {
                let moved = session.move_storage(&handle, target.clone()).await;
                let still_here = session.get(TorrentIdOrHash::Hash(handle.info_hash()));
                let mut state = shared.lock();
                if !still_here.is_some_and(|h| Arc::ptr_eq(&h, &handle)) {
                    // 搬的時候被移除了：不是搬移的問題，不用說。
                    state.moves.remove(&hash);
                    return;
                }
                shared.move_ended(&mut state, &hash, &handle, &target, moved.map_err(|e| format!("{e:#}")));
            });
        }
    }

    fn run_after_move(&self, state: &mut State, after: AfterMove) {
        if let Some((program, info)) = after {
            self.run_program(state, &program, &info);
        }
    }
}

impl Shared {
    /// 移除之前：不再開始搬，正在搬的等它搬完（同 qBittorrent）。邊搬邊移除的話，檔案會散在兩個地方，
    /// 馬上重新加入的 torrent 也會找不到資料。`State::leaving` 要在送出移除的當下就先記好。
    pub(super) async fn moves_done(&self, hash: &str) {
        while self.lock().moves.get(hash).is_some_and(|m| m.running) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// 移除做完了，或失敗了（`removed` 是 false：等著搬的之後繼續）。
    pub(super) fn left(state: &mut State, hash: &str, removed: bool) {
        state.leaving.remove(hash);
        if removed {
            state.moves.remove(hash);
        }
    }

    /// 搬完了（或失敗了）。
    fn move_ended(
        &self,
        state: &mut State,
        hash: &str,
        handle: &Handle,
        target: &std::path::Path,
        result: Result<(), String>,
    ) {
        let Some(pending) = state.moves.get_mut(hash) else { return };
        pending.running = false;
        let chosen = matches!(pending.target, Target::Chosen(_));
        let finished = !chosen && (pending.after.is_some() || matches!(pending.target, Target::SavePath(_)));
        if matches!(&result, Err(detail) if is_temporary(detail)) {
            // 下次輪詢再試。
            return;
        }
        if std::mem::take(&mut pending.again) {
            // 目的地又變了，下次輪詢搬到新的。這次的結果還是要說。
            if let Err(detail) = result {
                state.push_error(move_error(detail));
            }
            return;
        }
        let after = state.moves.remove(hash).and_then(|m| m.after);
        let name = handle.name().unwrap_or_default();
        match result {
            Ok(()) => {
                let shown = target.display();
                let text = if chosen {
                    format!("已搬移 torrent「{name}」到「{shown}」")
                } else if finished {
                    format!("已把下載完成的 torrent「{name}」搬到儲存路徑「{shown}」")
                } else {
                    format!("已把自動管理的 torrent「{name}」搬到分類的路徑「{shown}」")
                };
                crate::log::log_msg(text, crate::log::MsgType::Normal);
                if let Some((program, info)) = after {
                    if let Err(e) = crate::autorun::run(&program, &info) {
                        state.push_error(super::errors::external_program_error(e));
                    }
                }
            }
            Err(detail) if finished => state.push_error(
                BackendError::new(
                    "下載完成了，但無法搬到儲存路徑，檔案還在未完成的資料夾",
                    "請確認儲存路徑可以寫入、空間足夠，再用「搬移儲存位置」手動搬移",
                )
                .with_detail(detail),
            ),
            Err(detail) if chosen => state.push_error(move_error(detail)),
            Err(detail) => {
                let why = move_error(detail);
                state.push_error(
                    BackendError::new(format!("自動管理的「{name}」：{}", why.what), why.how)
                        .with_detail(why.detail.unwrap_or_default()),
                );
            }
        }
    }
}

impl LibrqbitBackend {
    /// 使用者指定的位置：改成手動管理再搬（qBittorrent `setSelectedTorrentsLocation`）。還沒下載完、
    /// 放在另一個路徑的只改完成後要去的地方（`TorrentImpl::setSavePath`）。
    pub(super) fn move_torrents(&self, ids: Vec<TorrentId>, save_path: String) -> Result<(), BackendError> {
        let target = PathBuf::from(save_path.trim());
        if save_path.trim().is_empty() || !target.is_absolute() {
            return Err(BackendError::new("搬移的目的地要是完整的資料夾路徑", super::errors::folder_hint()));
        }
        for id in &ids {
            let (_, handle) = self.handle(id)?;
            let waits = {
                let mut state = self.shared.lock();
                state.make_manual(id.as_str());
                let finished = handle.stats().finished;
                let meta = state.meta.get_mut(id.as_str());
                let waits = meta.filter(|m| !finished && m.move_on_finish.is_some());
                let waits = waits.map(|m| m.move_on_finish = Some(target.display().to_string())).is_some();
                if waits {
                    state.save_meta(id.as_str());
                }
                waits
            };
            if !waits {
                self.move_to(id, target.clone())?;
            }
        }
        Ok(())
    }

    /// 搬到使用者指定的位置，取代還沒開始的搬移；正在檢查或搬移時等它做完。
    pub(super) fn move_to(&self, id: &TorrentId, target: PathBuf) -> Result<(), BackendError> {
        let (_, handle) = self.handle(id)?;
        if matches!(handle.stats().state, TorrentStatsState::Initializing { .. }) || handle.is_moving() {
            crate::log::log_msg(
                format!(
                    "torrent「{}」正在檢查或搬移，做完之後會搬到「{}」",
                    handle.name().unwrap_or_default(),
                    target.display()
                ),
                crate::log::MsgType::Info,
            );
        }
        self.shared.lock().request_move(id.as_str(), Target::Chosen(target), None);
        Ok(())
    }
}
