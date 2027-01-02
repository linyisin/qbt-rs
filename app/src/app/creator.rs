// qbt-rs — 製作 torrent（qBittorrent 的「Torrent 製作工具」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/gui/torrentcreatordialog.{ui,cpp}（Copyright (C) 2024 Vladimir Golovnev
// 等，GPLv2+）：要分享的檔案或資料夾、torrent 格式（v1／v2／混合）、piece 大小（自動或 16 KiB～
// 128 MiB）、忽略點開頭的檔案、私人 torrent、立刻開始做種、tracker（空行分隔層級）、web seed、
// 註解、來源。雜湊計算用 fork 的 `librqbit::torrent_creator`（piece 大小的自動規則與 pad 檔的位置
// 照 libtorrent）。
//
// 和原版的差異：
//   - 路徑直接輸入（iced 沒有內建的檔案對話框）；存檔位置也在對話框裡填，預設放在來源旁邊。
//   - 沒有「最佳化對齊」（只對 libtorrent 1.x 的 v1 有意義，libtorrent 2 的 v1 也沒有）。
//   - 「忽略分享率限制」的勾選不記住（qBittorrent 存在設定裡），每次預設不勾。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use iced::widget::text_editor;
use iced::Task;
use librqbit::torrent_creator::{create_torrent_file, TorrentCreatorOptions, TorrentFormat};

use super::{App, Dialog, Message};
use crate::backend::{AddRequest, AddSource, Command};
use crate::model::share_limits::{Limit, ShareLimits};

/// piece 大小的選項：`None` 是自動；其他是 16 KiB × 2ⁿ，到 128 MiB（同 qBittorrent）。
pub const PIECE_SIZES: [Option<u32>; 15] = {
    let mut sizes = [None; 15];
    let mut i = 0;
    while i < 14 {
        sizes[i + 1] = Some(1024u32 << (i + 4));
        i += 1;
    }
    sizes
};

/// piece 大小下拉選單的一項。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PieceChoice(pub Option<u32>);

impl std::fmt::Display for PieceChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            None => f.write_str("自動"),
            Some(bytes) if bytes >= 1024 * 1024 => write!(f, "{} MiB", bytes / (1024 * 1024)),
            Some(bytes) => write!(f, "{} KiB", bytes / 1024),
        }
    }
}

/// 多行輸入框的內容。`text_editor::Content` 不能複製也不能比較，對話框（`Dialog`）需要這兩個。
pub struct EditorText(pub text_editor::Content);

impl EditorText {
    pub fn text(&self) -> String {
        self.0.text()
    }
}

impl Default for EditorText {
    fn default() -> Self {
        EditorText(text_editor::Content::new())
    }
}

impl Clone for EditorText {
    fn clone(&self) -> Self {
        EditorText(text_editor::Content::with_text(&self.0.text()))
    }
}

impl PartialEq for EditorText {
    fn eq(&self, other: &Self) -> bool {
        self.0.text() == other.0.text()
    }
}

impl Eq for EditorText {}

impl std::fmt::Debug for EditorText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("EditorText").field(&self.0.text()).finish()
    }
}

/// 進行中的製作：已讀的位元組、總大小、取消旗標（背景工作與畫面共用）。
#[derive(Clone, Debug, Default)]
pub struct CreatorJob {
    pub hashed: Arc<AtomicU64>,
    pub total: Arc<AtomicU64>,
    pub cancel: Arc<AtomicBool>,
}

impl PartialEq for CreatorJob {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.hashed, &other.hashed)
    }
}

impl CreatorJob {
    /// 0.0–1.0。
    pub fn progress(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            0.0
        } else {
            (self.hashed.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CreatorForm {
    pub path: String,
    pub output: String,
    /// 存檔位置還是自動產生的（使用者沒改過）：來源改了就跟著改。
    pub output_auto: bool,
    pub format: TorrentFormat,
    pub piece_size: PieceChoice,
    pub ignore_dotfiles: bool,
    pub private: bool,
    pub start_seeding: bool,
    /// 做種時不套用分享限制（qBittorrent「忽略此 torrent 的分享率限制」）。
    pub ignore_share_limits: bool,
    pub trackers: EditorText,
    pub web_seeds: EditorText,
    pub comment: String,
    pub source: String,
    pub job: Option<CreatorJob>,
    /// 上次的結果：成功（說明）或失敗（發生什麼事＋怎麼處理）。
    pub message: Option<Result<String, String>>,
}

impl Default for CreatorForm {
    fn default() -> Self {
        CreatorForm {
            path: String::new(),
            output: String::new(),
            output_auto: true,
            // 同 qBittorrent（libtorrent 2）的預設：混合。
            format: TorrentFormat::Hybrid,
            piece_size: PieceChoice(None),
            ignore_dotfiles: false,
            private: false,
            start_seeding: true,
            ignore_share_limits: false,
            trackers: EditorText::default(),
            web_seeds: EditorText::default(),
            comment: String::new(),
            source: String::new(),
            job: None,
            message: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum CreatorMessage {
    Open,
    Path(String),
    Output(String),
    Format(TorrentFormat),
    PieceSize(PieceChoice),
    IgnoreDotfiles(bool),
    Private(bool),
    StartSeeding(bool),
    IgnoreShareLimits(bool),
    Trackers(text_editor::Action),
    WebSeeds(text_editor::Action),
    Comment(String),
    Source(String),
    Create,
    Cancel,
    Done(Result<Created, String>),
}

/// 製作完成的摘要。
#[derive(Clone, Debug, PartialEq)]
pub struct Created {
    pub output: PathBuf,
    pub save_path: PathBuf,
    pub piece_count: u64,
    pub format: TorrentFormat,
}

/// 來源旁邊的「名稱.torrent」。
pub fn default_output(source: &str) -> String {
    let path = Path::new(source.trim());
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent.join(format!("{}.torrent", name.to_string_lossy())).display().to_string(),
        _ => String::new(),
    }
}

/// tracker 文字：一行一個，空行分隔層級（同 qBittorrent）。
pub fn tracker_tiers(text: &str) -> Vec<Vec<String>> {
    let mut tiers: Vec<Vec<String>> = vec![Vec::new()];
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            if !tiers.last().is_some_and(Vec::is_empty) {
                tiers.push(Vec::new());
            }
        } else if let Some(last) = tiers.last_mut() {
            last.push(line.to_string());
        }
    }
    tiers.retain(|t| !t.is_empty());
    tiers
}

/// 檔案或資料夾的總大小（進度條用）。
fn total_size(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        Ok(m) if m.is_dir() => {
            std::fs::read_dir(path).map(|entries| entries.flatten().map(|e| total_size(&e.path())).sum()).unwrap_or(0)
        }
        _ => 0,
    }
}

/// 檢查表單，回傳（來源, 存檔位置）或「發生什麼事＋怎麼處理」。
fn validate(form: &CreatorForm) -> Result<(PathBuf, PathBuf), String> {
    Ok((check_source(&form.path)?, check_output(&form.output)?))
}

pub fn check_source(path: &str) -> Result<PathBuf, String> {
    let source = PathBuf::from(path.trim());
    if path.trim().is_empty() {
        return Err("還沒有選要分享的檔案或資料夾，請輸入它的完整路徑".into());
    }
    if !source.exists() {
        return Err(format!("找不到「{}」，請確認路徑是否正確", source.display()));
    }
    Ok(source)
}

pub fn check_output(path: &str) -> Result<PathBuf, String> {
    let output = PathBuf::from(path.trim());
    if path.trim().is_empty() || !output.is_absolute() {
        return Err(format!("存檔位置要是完整的路徑，例如「{}」", crate::platform::example_path("下載/名稱.torrent")));
    }
    if output.exists() {
        return Err(format!("「{}」已經存在，請換一個檔名，或先把舊的檔案移走", output.display()));
    }
    if output.parent().is_some_and(|p| !p.is_dir()) {
        return Err("存檔位置的資料夾不存在，請先建立資料夾或換一個位置".into());
    }
    Ok(output)
}

fn friendly_error(raw: &str) -> String {
    if raw.contains("cancelled") {
        "已經取消製作，沒有建立任何檔案".into()
    } else if raw.contains("no files") {
        "資料夾裡沒有可以放進 torrent 的檔案（點開頭的檔案可能被忽略了），請換一個資料夾".into()
    } else if raw.contains("not valid UTF-8") {
        "有檔名不是有效的 Unicode，請先把那個檔案改名再試一次".into()
    } else if raw.contains("changed while") {
        "有檔案在讀取時被修改了，請等檔案不再變動後再試一次".into()
    } else if raw.contains("power of two") {
        "BitTorrent v2 需要 2 的次方大小的 piece，請改選其他 piece 大小".into()
    } else {
        "無法讀取要分享的檔案，請確認檔案存在而且有讀取權限，再試一次".into()
    }
}

/// 做種時的儲存路徑。一般是來源的上一層（torrent 有自己的資料夾）；來源是資料夾、做出來卻是單一檔案的
/// torrent 時是來源本身：v2 沒有記錄「資料夾裡只有一個檔案」，同 libtorrent 當成單一檔案。
pub fn seed_folder(source: &Path, torrent: &[u8]) -> PathBuf {
    let has_folder = librqbit::torrent_from_bytes(torrent).is_ok_and(|t| t.info.data.is_multi_file());
    if source.is_dir() && !has_folder {
        return source.to_path_buf();
    }
    source.parent().map(Path::to_path_buf).unwrap_or_default()
}

pub fn write_torrent(output: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(output, bytes).map_err(|e| {
        eprintln!("寫入 torrent 檔失敗：{e}");
        "無法寫入 torrent 檔，請確認存檔的資料夾可以寫入、磁碟還有空間".to_string()
    })
}

/// 計算雜湊（在背景執行緒執行）；回傳 .torrent 的內容與 piece 數。
pub fn hash_blocking(
    source: &Path,
    options: &TorrentCreatorOptions,
    job: &CreatorJob,
) -> Result<(bytes::Bytes, u64), String> {
    job.total.store(total_size(source), Ordering::Relaxed);
    let created = create_torrent_file(source, options, &job.hashed, &job.cancel).map_err(|e| {
        let raw = format!("{e:#}");
        eprintln!("製作 torrent 失敗：{raw}");
        friendly_error(&raw)
    })?;
    Ok((created.bytes, created.piece_count))
}

/// 計算雜湊並寫出 .torrent 檔（在背景執行緒執行）。
fn create_blocking(
    source: &Path,
    output: &Path,
    options: &TorrentCreatorOptions,
    job: &CreatorJob,
    format: TorrentFormat,
) -> Result<Created, String> {
    let (bytes, piece_count) = hash_blocking(source, options, job)?;
    write_torrent(output, &bytes)?;
    let save_path = seed_folder(source, &bytes);
    Ok(Created { output: output.to_path_buf(), save_path, piece_count, format })
}

impl App {
    fn creator_form(&mut self) -> Option<&mut CreatorForm> {
        match &mut self.dialog {
            Some(Dialog::Creator(form)) => Some(form),
            _ => None,
        }
    }

    pub(super) fn update_creator(&mut self, message: CreatorMessage) -> Task<Message> {
        if let CreatorMessage::Open = message {
            if !matches!(self.dialog, Some(Dialog::Creator(_))) {
                self.dialog = Some(Dialog::Creator(Box::default()));
            }
            return iced::widget::operation::focus(iced::widget::Id::new(super::DIALOG_INPUT_ID));
        }
        if let CreatorMessage::Done(result) = message {
            let Some(form) = self.creator_form() else {
                return Task::none();
            };
            form.job = None;
            match result {
                Err(error) => form.message = Some(Err(error)),
                Ok(created) => {
                    let kind = match created.format {
                        TorrentFormat::V1 => "v1",
                        TorrentFormat::V2 => "v2",
                        TorrentFormat::Hybrid => "v1＋v2 混合",
                    };
                    form.message = Some(Ok(format!(
                        "已建立「{}」（{kind}，{} 個 piece）",
                        created.output.display(),
                        created.piece_count
                    )));
                    let seed = form.start_seeding;
                    // 同 qBittorrent：三項都設成「不限制」（不是「預設」），全域設定怎麼改都不會停止做種。
                    let share_limits = if form.ignore_share_limits {
                        ShareLimits {
                            ratio: Limit::Unlimited,
                            seeding_minutes: Limit::Unlimited,
                            inactive_minutes: Limit::Unlimited,
                            ..ShareLimits::default()
                        }
                    } else {
                        ShareLimits::default()
                    };
                    if seed {
                        // 同 qBittorrent：從來源所在的資料夾做種（會先檢查一次檔案）。
                        let request = AddRequest {
                            source: AddSource::File(created.output.display().to_string()),
                            save_path: created.save_path.display().to_string(),
                            auto_managed: None,
                            category: String::new(),
                            tags: vec![],
                            stopped: false,
                            only_files: None,
                            share_limits,
                            content_layout: None,
                            stop_condition: None,
                            merge_trackers: crate::backend::MergeTrackers::Auto,
                        };
                        self.run(Command::Add(request));
                    }
                }
            }
            return Task::none();
        }
        let Some(form) = self.creator_form() else {
            return Task::none();
        };
        if form.job.is_some() && !matches!(message, CreatorMessage::Cancel) {
            return Task::none(); // 製作中不能改
        }
        match message {
            CreatorMessage::Open | CreatorMessage::Done(_) => {}
            CreatorMessage::Path(text) => {
                if form.output_auto {
                    form.output = default_output(&text);
                }
                form.path = text;
                form.message = None;
            }
            CreatorMessage::Output(text) => {
                form.output = text;
                form.output_auto = false;
                form.message = None;
            }
            CreatorMessage::Format(format) => form.format = format,
            CreatorMessage::PieceSize(choice) => form.piece_size = choice,
            CreatorMessage::IgnoreDotfiles(v) => form.ignore_dotfiles = v,
            CreatorMessage::Private(v) => form.private = v,
            CreatorMessage::StartSeeding(v) => form.start_seeding = v,
            CreatorMessage::IgnoreShareLimits(v) => form.ignore_share_limits = v,
            CreatorMessage::Trackers(action) => form.trackers.0.perform(action),
            CreatorMessage::WebSeeds(action) => form.web_seeds.0.perform(action),
            CreatorMessage::Comment(text) => form.comment = text,
            CreatorMessage::Source(text) => form.source = text,
            CreatorMessage::Cancel => {
                if let Some(job) = &form.job {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
            CreatorMessage::Create => {
                let (source, output) = match validate(form) {
                    Ok(paths) => paths,
                    Err(error) => {
                        form.message = Some(Err(error));
                        return Task::none();
                    }
                };
                let job = CreatorJob::default();
                let options = TorrentCreatorOptions {
                    format: form.format,
                    piece_length: form.piece_size.0,
                    private: form.private,
                    trackers: tracker_tiers(&form.trackers.text()),
                    web_seeds: form
                        .web_seeds
                        .text()
                        .lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect(),
                    comment: Some(form.comment.trim().to_string()).filter(|c| !c.is_empty()),
                    source: Some(form.source.trim().to_string()).filter(|s| !s.is_empty()),
                    created_by: Some(format!("qbt-rs {}", env!("CARGO_PKG_VERSION"))),
                    creation_date: Some(super::unix_ms() / 1000),
                    ignore_dotfiles: form.ignore_dotfiles,
                };
                form.job = Some(job.clone());
                form.message = None;
                let format = form.format;
                return Task::perform(
                    async move {
                        let task = tokio::task::spawn_blocking(move || {
                            create_blocking(&source, &output, &options, &job, format)
                        });
                        task.await.unwrap_or_else(|_| Err("製作 torrent 時發生內部錯誤，請再試一次".into()))
                    },
                    |result| Message::Creator(CreatorMessage::Done(result)),
                );
            }
        }
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_sizes_follow_qbittorrent() {
        assert_eq!(PIECE_SIZES[0], None);
        assert_eq!(PIECE_SIZES[1], Some(16 * 1024));
        assert_eq!(PIECE_SIZES[14], Some(128 * 1024 * 1024));
        assert_eq!(PieceChoice(Some(16 * 1024)).to_string(), "16 KiB");
        assert_eq!(PieceChoice(Some(4 * 1024 * 1024)).to_string(), "4 MiB");
        assert_eq!(PieceChoice(None).to_string(), "自動");
    }

    #[test]
    fn tracker_text_becomes_tiers() {
        let tiers = tracker_tiers("http://a/announce\n udp://b:1/announce \n\n\nhttp://c/announce\n");
        assert_eq!(
            tiers,
            vec![
                vec!["http://a/announce".to_string(), "udp://b:1/announce".to_string()],
                vec!["http://c/announce".to_string()]
            ]
        );
        assert!(tracker_tiers("\n\n").is_empty());
    }

    #[test]
    fn default_output_is_next_to_the_source() {
        assert_eq!(default_output(&crate::platform::abs("/data/影片")), crate::platform::abs("/data/影片.torrent"));
        assert_eq!(default_output(&crate::platform::abs("/data/a.iso")), crate::platform::abs("/data/a.iso.torrent"));
        assert_eq!(default_output(""), "");
    }

    #[test]
    fn creates_a_hybrid_torrent_file() {
        let dir = std::env::temp_dir().join(format!("qbt-rs-creator-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let content = dir.join("分享");
        std::fs::create_dir_all(content.join("子資料夾")).unwrap();
        std::fs::write(content.join("a.bin"), vec![7u8; 50_000]).unwrap();
        std::fs::write(content.join("子資料夾/b.txt"), b"hello").unwrap();
        let output = dir.join("分享.torrent");
        let job = CreatorJob::default();
        let options = TorrentCreatorOptions {
            trackers: tracker_tiers("http://t.example/announce"),
            ..TorrentCreatorOptions::default()
        };
        let created = create_blocking(&content, &output, &options, &job, TorrentFormat::Hybrid).unwrap();
        assert_eq!(created.save_path, dir);
        assert_eq!(job.progress(), 1.0);
        let bytes = std::fs::read(&output).unwrap();
        let parsed = librqbit::torrent_from_bytes(&bytes).unwrap();
        assert!(parsed.info_hash_v2.is_some());
        assert_eq!(parsed.iter_announce().count(), 1);
        // 取消：不寫出檔案。
        let cancelled = CreatorJob::default();
        cancelled.cancel.store(true, Ordering::Relaxed);
        let other = dir.join("取消.torrent");
        let error = create_blocking(&content, &other, &options, &cancelled, TorrentFormat::V2).unwrap_err();
        assert!(error.contains("取消"));
        assert!(!other.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validation_explains_what_to_do() {
        let mut form = CreatorForm::default();
        assert!(validate(&form).unwrap_err().contains("完整路徑"));
        form.path = "/沒有這個/路徑".into();
        assert!(validate(&form).unwrap_err().contains("找不到"));
        let dir = std::env::temp_dir();
        form.path = dir.display().to_string();
        form.output = "相對.torrent".into();
        assert!(validate(&form).unwrap_err().contains("完整的路徑"));
    }
}
