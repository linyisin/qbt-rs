// qbt-rs — 主程式：系統的檔案對話框（路徑欄位旁邊的「瀏覽…」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 選好的路徑用欄位原本的訊息送回去，和使用者自己打字完全一樣，所以每個欄位只要說明「選什麼」和
// 「選好送哪個訊息」。輸入框都留著：沒有檔案對話框的系統、只用鍵盤的人照樣能用。
//
// Linux 走 xdg-desktop-portal（沒有時用 zenity），Windows 與 macOS 用系統的對話框（crate `rfd`）。

use std::path::Path;

use super::*;

/// 對話框裡只列出哪些檔案。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileKind {
    pub name: &'static str,
    /// 副檔名（不含點）；第一個是存檔時的預設。
    pub extensions: &'static [&'static str],
}

pub const TORRENT_FILES: FileKind = FileKind { name: "Torrent 檔案", extensions: &["torrent"] };
pub const JSON_FILES: FileKind = FileKind { name: "JSON 檔案", extensions: &["json"] };
pub const IP_FILTER_FILES: FileKind = FileKind { name: "IP 過濾檔", extensions: &["dat", "p2p", "p2b"] };
pub const PEM_FILES: FileKind = FileKind { name: "PEM 檔案", extensions: &["pem", "crt", "cer", "key"] };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickWhat {
    Folder,
    /// 一個已經存在的檔案；`None` 是任何檔案。
    File(Option<FileKind>),
    /// 一次可以選好幾個 .torrent 檔：第一個填進欄位，其他的接著一個一個顯示新增對話框。
    TorrentFiles,
    /// 要存成的檔案。
    Save(FileKind),
}

/// 一個「瀏覽…」按鈕。
#[derive(Clone)]
pub struct Pick {
    title: &'static str,
    what: PickWhat,
    /// 欄位現在的內容，決定對話框從哪裡開始。
    current: String,
    /// 選好的路徑 → 欄位的訊息。
    then: Arc<dyn Fn(String) -> Message + Send + Sync>,
    /// 填好欄位之後接著送的訊息（例如選好檔案就匯出）。
    also: Option<Box<Message>>,
}

impl std::fmt::Debug for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pick").field("title", &self.title).field("what", &self.what).finish_non_exhaustive()
    }
}

impl Pick {
    pub fn new(
        title: &'static str,
        what: PickWhat,
        current: &str,
        then: impl Fn(String) -> Message + Send + Sync + 'static,
    ) -> Pick {
        Pick { title, what, current: current.trim().to_string(), then: Arc::new(then), also: None }
    }

    pub fn and_then(mut self, message: Message) -> Pick {
        self.also = Some(Box::new(message));
        self
    }
}

/// 對話框從哪個資料夾開始、存檔時預先填的檔名。欄位裡的路徑還不存在時，往上找到存在的資料夾；
/// 什麼都沒填（或是相對路徑）就從 `fallback` 開始。
fn start_at(what: PickWhat, current: &str, fallback: &Path) -> (PathBuf, Option<String>) {
    let path = Path::new(current);
    let existing = |p: &Path| p.ancestors().find(|a| a.is_dir()).map(Path::to_path_buf);
    let fallback = || existing(fallback).unwrap_or_else(|| fallback.to_path_buf());
    if !path.is_absolute() {
        return (fallback(), None);
    }
    let file = match what {
        PickWhat::Save(_) if !path.is_dir() => path.file_name().map(|n| n.to_string_lossy().into_owned()),
        _ => None,
    };
    (existing(path).unwrap_or_else(fallback), file)
}

/// 存檔的檔名不是這種檔案的副檔名時補上（同 qBittorrent 製作 torrent 時）。Windows 與 macOS 的對話框會自己補，Linux 不會。
///
/// 補上之後的檔案如果已經存在，系統問過的是「沒有副檔名的那個」能不能覆蓋，所以要請使用者重選。
fn with_extension(path: PathBuf, kind: FileKind) -> Result<PathBuf, String> {
    let known = |e: &std::ffi::OsStr| kind.extensions.iter().any(|k| e.eq_ignore_ascii_case(k));
    let Some(extension) = kind.extensions.first().filter(|_| !path.extension().is_some_and(known)) else {
        return Ok(path);
    };
    // 接在後面，不是取代：「ubuntu-26.10」的「.10」是名稱的一部分。
    let mut path = path.into_os_string();
    path.push(format!(".{extension}"));
    let path = PathBuf::from(path);
    if path.exists() {
        return Err(format!("「{}」已經存在。要覆蓋的話，請再選一次並直接選那個檔案", path.display()));
    }
    Ok(path)
}

/// 路徑欄位是文字，放不下不是 Unicode 的檔名。
fn to_text(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_string)
        .ok_or_else(|| format!("「{}」的名稱含有無法辨識的字元，請先重新命名再選一次", path.display()))
}

/// 這個系統能不能開檔案對話框。`rfd` 在 Linux 上開不起來時和按「取消」一樣沒有結果，所以要先問。
async fn available() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let portal = async {
            let bus = zbus::Connection::session().await?;
            let portal = zbus::Proxy::new(
                &bus,
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.FileChooser",
            )
            .await?;
            portal.get_property::<u32>("version").await
        };
        // 服務沒在執行時 D-Bus 會先啟動它，第一次可能要幾秒。
        let found = matches!(tokio::time::timeout(Duration::from_secs(10), portal).await, Ok(Ok(_)));
        let zenity = || {
            std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|dir| dir.join("zenity").is_file()))
        };
        if !found && !zenity() {
            return Err(
                "這個桌面沒有提供檔案對話框，請直接在欄位輸入路徑；安裝 xdg-desktop-portal 之後就能使用「瀏覽…」"
                    .to_string(),
            );
        }
    }
    Ok(())
}

impl App {
    /// 按了「瀏覽…」：先確認系統有檔案對話框。
    pub(super) fn pick(&mut self, pick: Pick) -> Task<Message> {
        // 已經開著一個：等它關閉。
        if self.picking.is_some() {
            return Task::none();
        }
        self.pick_error = None;
        self.picking = Some(self.dialog.as_ref().map(std::mem::discriminant));
        Task::perform(available(), move |result| match result {
            Ok(()) => Message::PickReady(pick.clone()),
            Err(why) => Message::Picked(pick.clone(), Err(why)),
        })
    }

    /// 開啟對話框。要在主執行緒建立（macOS 的規定），也要有主視窗當父視窗，所以交給視窗執行。
    pub(super) fn open_picker(&mut self, pick: Pick) -> Task<Message> {
        let Some(window) = self.window else {
            self.picking = None;
            return Task::none();
        };
        let fallback = PathBuf::from(self.backend.default_save_path());
        let (folder, file_name) = start_at(pick.what, &pick.current, &fallback);
        let (title, what) = (pick.title, pick.what);
        iced::window::run(window, move |window| {
            let mut dialog = rfd::AsyncFileDialog::new().set_parent(window).set_title(title).set_directory(folder);
            if let Some(name) = file_name {
                dialog = dialog.set_file_name(name);
            }
            let kind = match what {
                PickWhat::Folder => None,
                PickWhat::File(kind) => kind,
                PickWhat::TorrentFiles => Some(TORRENT_FILES),
                PickWhat::Save(kind) => Some(kind),
            };
            if let Some(kind) = kind {
                dialog = dialog.add_filter(kind.name, kind.extensions);
                // 副檔名不同的也選得到；存檔時不需要，免得 Windows 不補副檔名。
                if !matches!(what, PickWhat::Save(_)) {
                    dialog = dialog.add_filter("所有檔案", &["*"]);
                }
            }
            type Picking = std::pin::Pin<Box<dyn std::future::Future<Output = Vec<PathBuf>> + Send>>;
            let one = |file: Option<rfd::FileHandle>| file.map(|f| f.path().to_path_buf()).into_iter().collect();
            // 對話框在這裡（主執行緒）就要建立，不能等到 async 區塊開始執行。
            let picking: Picking = match what {
                PickWhat::Folder => {
                    let picked = dialog.pick_folder();
                    Box::pin(async move { one(picked.await) })
                }
                PickWhat::File(_) => {
                    let picked = dialog.pick_file();
                    Box::pin(async move { one(picked.await) })
                }
                PickWhat::Save(_) => {
                    let picked = dialog.save_file();
                    Box::pin(async move { one(picked.await) })
                }
                PickWhat::TorrentFiles => {
                    let picked = dialog.pick_files();
                    Box::pin(async move {
                        picked.await.unwrap_or_default().iter().map(|f| f.path().to_path_buf()).collect()
                    })
                }
            };
            picking
        })
        .then(move |picking| {
            let pick = pick.clone();
            Task::perform(picking, move |paths| Message::Picked(pick.clone(), Ok(paths)))
        })
    }

    /// 對話框關閉了：沒有路徑是按了「取消」。
    pub(super) fn picked(&mut self, pick: Pick, result: Result<Vec<PathBuf>, String>) -> Task<Message> {
        let opened_from = self.picking.take();
        // 選檔案的時候，欄位所在的對話框已經關掉或換成別的了。
        if opened_from != Some(self.dialog.as_ref().map(std::mem::discriminant)) {
            return Task::none();
        }
        let texts = result.and_then(|paths| {
            paths
                .into_iter()
                .map(|path| match pick.what {
                    PickWhat::Save(kind) => with_extension(path, kind),
                    _ => Ok(path),
                })
                .map(|path| to_text(&path?))
                .collect::<Result<Vec<_>, _>>()
        });
        let mut texts = match texts {
            Ok(texts) => texts.into_iter(),
            Err(why) => {
                self.pick_error = Some(why);
                return Task::none();
            }
        };
        let Some(first) = texts.next() else { return Task::none() };
        self.queued_adds.extend(texts);
        let mut task = self.update((pick.then)(first.clone()));
        if pick.what == PickWhat::TorrentFiles {
            // 和從檔案管理員開啟的一樣（「取消加入的也刪除」的設定，同 qBittorrent `TorrentFileGuard`）。
            if let Some(form) = self.add_form() {
                form.opened_file = Some(first);
            }
        }
        if let Some(also) = pick.also {
            task = Task::batch([task, self.update(*also)]);
        }
        task
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> TempDir {
            let path = std::env::temp_dir().join(format!("qbt-rs-pick-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            TempDir(path)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn starts_at_the_nearest_existing_folder() {
        let dir = TempDir::new("start");
        let root = &dir.0;
        let file = root.join("一.torrent");
        std::fs::write(&file, b"x").unwrap();
        let fallback = root.join("還沒建立");
        let at = |what, path: &Path| start_at(what, path.to_str().unwrap(), &fallback);

        assert_eq!(at(PickWhat::Folder, root), (root.clone(), None));
        assert_eq!(at(PickWhat::Folder, &root.join("沒有/這個")), (root.clone(), None), "往上找存在的資料夾");
        assert_eq!(at(PickWhat::TorrentFiles, &file), (root.clone(), None), "檔案所在的資料夾");
        for empty in ["", "logs"] {
            assert_eq!(start_at(PickWhat::Folder, empty, &fallback), (root.clone(), None), "「{empty}」用預設的");
        }
        let save = PickWhat::Save(TORRENT_FILES);
        assert_eq!(at(save, &root.join("新.torrent")), (root.clone(), Some("新.torrent".into())));
        assert_eq!(at(save, root), (root.clone(), None), "資料夾不是檔名");
    }

    #[test]
    fn saved_files_get_an_extension_but_never_replace_silently() {
        let dir = TempDir::new("extension");
        let path = |name: &str| dir.0.join(name);
        assert_eq!(with_extension(path("規則"), JSON_FILES), Ok(path("規則.json")));
        assert_eq!(with_extension(path("ubuntu-26.10"), TORRENT_FILES), Ok(path("ubuntu-26.10.torrent")));
        assert_eq!(with_extension(path("一.TORRENT"), TORRENT_FILES), Ok(path("一.TORRENT")));
        std::fs::write(path("規則.json"), b"x").unwrap();
        assert!(with_extension(path("規則"), JSON_FILES).unwrap_err().contains("已經存在"));
        assert_eq!(with_extension(path("規則.json"), JSON_FILES), Ok(path("規則.json")), "系統已經問過能不能覆蓋");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn names_that_are_not_unicode_are_explained() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new("/tmp").join(std::ffi::OsStr::from_bytes(b"\xff.torrent"));
        assert!(to_text(&path).unwrap_err().contains("重新命名"));
        assert_eq!(to_text(Path::new("/tmp/一")), Ok("/tmp/一".into()));
    }
}
