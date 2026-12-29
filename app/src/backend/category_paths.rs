// qbt-rs — 分類的儲存路徑與自動 torrent 管理：路徑怎麼決定、哪些變更會影響哪些 torrent
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/base/bittorrent/{sessionimpl,torrentimpl,categoryoptions}.cpp。原作者版權聲明：
//   Bittorrent Client using Qt and libtorrent.
//   Copyright (C) 2015-2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
//
// 這裡只算路徑，不碰檔案。真正搬檔在 engine/moves.rs。
//
// 和 qBittorrent 不同：改了預設路徑或分類的路徑時，只有「算出來的路徑真的變了」的 torrent 才受影響。
// qBittorrent 看的是分類有沒有填絕對路徑，而且改分類的路徑時不管子分類（子分類的路徑是接在上層後面的，
// 之後會和實際位置對不起來）。另外，開關「未完成的 torrent 放在另一個路徑」時 qBittorrent 一律搬檔，
// 這裡和改預設路徑一樣照設定決定。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{BackendError, DownloadSettings};
use crate::model::share_limits::parent_category;

/// 分類的「未完成的 torrent 放在另一個路徑」（qBittorrent `DownloadPathOption`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CategoryDownloadPath {
    /// 跟著上層分類；最上層的分類跟著全域設定。
    #[default]
    Default,
    /// 放在這個路徑；空白是「上層的未完成路徑／分類名稱」。
    Yes(String),
    No,
}

/// 一個分類自己的路徑設定（qBittorrent `CategoryOptions`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CategoryPaths {
    /// 空白是「上層分類的路徑／分類名稱」；相對路徑接在預設儲存路徑後面。
    pub save_path: String,
    pub download_path: CategoryDownloadPath,
}

/// 自動 torrent 管理的設定（qBittorrent「選項 → 下載 → 儲存管理」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoManagement {
    /// 新加入的 torrent 預設自動管理（qBittorrent `DisableAutoTMMByDefault` 的相反）。
    pub by_default: bool,
    /// torrent 換了分類時改成手動，不搬檔（`DisableAutoTMMTriggers/CategoryChanged`）。
    pub manual_on_category_change: bool,
    /// 預設路徑改變時，受影響的改成手動，不搬檔（`DefaultSavePathChanged`）。
    pub manual_on_default_path_change: bool,
    /// 分類的路徑改變時，受影響的改成手動，不搬檔（`CategorySavePathChanged`）。
    pub manual_on_category_path_change: bool,
    /// 手動管理的 torrent 新增時也用分類的路徑（`UseCategoryPathsInManualMode`）。
    pub category_paths_in_manual: bool,
}

impl Default for AutoManagement {
    fn default() -> Self {
        AutoManagement {
            by_default: false,
            manual_on_category_change: false,
            manual_on_default_path_change: true,
            manual_on_category_path_change: true,
            category_paths_in_manual: false,
        }
    }
}

/// torrent 該放在哪裡。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// 現在的位置。
    pub now: PathBuf,
    /// 下載完成後要搬去的地方；不用搬是 `None`。
    pub when_finished: Option<PathBuf>,
}

/// 決定路徑需要的所有設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRules {
    save_path: PathBuf,
    use_download_path: bool,
    download_path: PathBuf,
    categories: HashMap<String, CategoryPaths>,
}

impl PathRules {
    pub fn new(downloads: &DownloadSettings, categories: &HashMap<String, CategoryPaths>) -> PathRules {
        let save_path = PathBuf::from(downloads.save_path.trim());
        // 沒填時和設定頁的預設一樣（qBittorrent：儲存路徑底下的 temp）。
        let download_path = match downloads.download_path.trim() {
            "" => save_path.join("temp"),
            path => PathBuf::from(path),
        };
        PathRules {
            save_path,
            use_download_path: downloads.use_download_path,
            download_path,
            categories: categories.clone(),
        }
    }

    /// 把某個分類的設定換掉（分類對話框預覽還沒存的內容）。
    pub fn with_category(mut self, name: &str, paths: CategoryPaths) -> PathRules {
        self.categories.insert(name.to_string(), paths);
        self
    }

    fn options(&self, category: &str) -> CategoryPaths {
        self.categories.get(category).cloned().unwrap_or_default()
    }

    /// 分類的儲存路徑（`SessionImpl::categorySavePath`）；空字串是未分類，用預設儲存路徑。
    pub fn save_path(&self, category: &str) -> PathBuf {
        if category.is_empty() {
            return self.save_path.clone();
        }
        match self.options(category).save_path.trim() {
            "" => self.save_path(parent_category(category)).join(folder_name(category)),
            // 絕對路徑會取代前面的。
            path => self.save_path.join(path),
        }
    }

    /// 分類的未完成路徑；不用另一個路徑時是 `None`（`SessionImpl::categoryDownloadPath`）。
    pub fn download_path(&self, category: &str) -> Option<PathBuf> {
        self.uses_download_path(category).then(|| self.download_folder(category))
    }

    /// 要不要放在另一個路徑（`resolveCategoryDownloadPathOption`）。
    fn uses_download_path(&self, category: &str) -> bool {
        if category.is_empty() {
            return self.use_download_path;
        }
        match self.options(category).download_path {
            CategoryDownloadPath::Default => self.uses_download_path(parent_category(category)),
            CategoryDownloadPath::Yes(_) => true,
            CategoryDownloadPath::No => false,
        }
    }

    /// 未完成的資料夾。上層分類就算關閉了，子分類的相對路徑還是接在它「如果開啟」的路徑後面。
    fn download_folder(&self, category: &str) -> PathBuf {
        if category.is_empty() {
            return self.download_path.clone();
        }
        let own = match self.options(category).download_path {
            CategoryDownloadPath::Yes(path) if !path.trim().is_empty() => PathBuf::from(path.trim()),
            _ => PathBuf::from(folder_name(category)),
        };
        if own.is_absolute() {
            return own;
        }
        self.download_folder(parent_category(category)).join(own)
    }

    /// 自動管理的 torrent 該放在哪裡（`TorrentImpl::adjustStorageLocation`）。
    pub fn location(&self, category: &str, finished: bool) -> Location {
        let save_path = self.save_path(category);
        match self.download_path(category) {
            Some(now) if !finished && now != save_path => Location { now, when_finished: Some(save_path) },
            _ => Location { now: save_path, when_finished: None },
        }
    }

    /// 換成 `new` 之後，這個分類的 torrent 要放的地方會不會不一樣。
    pub fn moves(&self, new: &PathRules, category: &str) -> bool {
        self.save_path(category) != new.save_path(category)
            || self.download_path(category) != new.download_path(category)
    }
}

/// 沒有設定路徑的分類用自己的名稱（不含上層）當資料夾名稱。
fn folder_name(category: &str) -> String {
    super::valid_file_name(category.rsplit('/').next().unwrap_or(category))
}

/// 檢查並整理分類的路徑（去掉前後空白）。
pub fn checked(paths: CategoryPaths) -> Result<CategoryPaths, BackendError> {
    let check = |what: &str, path: &str| {
        check_category_path(path).map_err(|how| BackendError::new(format!("分類的{what}不正確"), how))?;
        Ok(path.trim().to_string())
    };
    Ok(CategoryPaths {
        save_path: check("儲存路徑", &paths.save_path)?,
        download_path: match paths.download_path {
            CategoryDownloadPath::Yes(path) => CategoryDownloadPath::Yes(check("未完成的路徑", &path)?),
            other => other,
        },
    })
}

/// 使用者輸入的分類路徑可不可以用。相對路徑可以，但不能用「..」跑到預設路徑外面。
pub fn check_category_path(path: &str) -> Result<(), String> {
    let path = Path::new(path.trim());
    if !path.is_absolute() && path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(format!(
            "請輸入完整的路徑（例如「{}」），或只輸入資料夾名稱，會放在預設路徑底下",
            crate::platform::example_path("影片")
        ));
    }
    Ok(())
}

/// 一個變更對自動管理的 torrent 的影響。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// 什麼都不做。
    Nothing,
    /// 改成手動管理，檔案留在原處。
    BecomesManual,
    /// 搬到新的位置。
    Relocates,
}

/// 路徑變了之後怎麼辦：手動管理的永遠不動；自動管理的照設定，改成手動或搬過去。
pub fn effect(auto: bool, path_changes: bool, manual_instead: bool) -> Effect {
    match (auto && path_changes, manual_instead) {
        (false, _) => Effect::Nothing,
        (true, true) => Effect::BecomesManual,
        (true, false) => Effect::Relocates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::abs;

    fn downloads(save: &str, download: Option<&str>) -> DownloadSettings {
        DownloadSettings {
            use_download_path: download.is_some(),
            download_path: download.map(abs).unwrap_or_default(),
            ..DownloadSettings::with_save_path(&abs(save))
        }
    }

    fn own(save_path: &str, download_path: CategoryDownloadPath) -> CategoryPaths {
        CategoryPaths { save_path: save_path.into(), download_path }
    }

    fn rules(download: Option<&str>, categories: &[(&str, CategoryPaths)]) -> PathRules {
        let map = categories.iter().map(|(n, p)| (n.to_string(), p.clone())).collect();
        PathRules::new(&downloads("/下載", download), &map)
    }

    fn p(path: &str) -> PathBuf {
        PathBuf::from(abs(path))
    }

    use CategoryDownloadPath::{Default as Inherit, No, Yes};

    #[test]
    fn save_paths() {
        let r = rules(
            None,
            &[
                ("影片", own(&abs("/影片庫"), Inherit)),
                ("軟體", own("程式", Inherit)),
                ("軟體/遊戲", own("好玩的", Inherit)),
            ],
        );
        for (category, expected) in [
            ("", "/下載"),
            ("書", "/下載/書"),
            ("書/小說", "/下載/書/小說"),
            ("影片", "/影片庫"),
            ("影片/電影", "/影片庫/電影"),
            ("影片/電影/經典", "/影片庫/電影/經典"),
            ("軟體", "/下載/程式"),
            ("軟體/工具", "/下載/程式/工具"),
            // 同 qBittorrent：自己填的相對路徑接在預設路徑後面，不是接在上層分類後面。
            ("軟體/遊戲", "/下載/好玩的"),
            ("..", "/下載/_"),
        ] {
            assert_eq!(r.save_path(category), p(expected), "「{category}」");
        }
    }

    #[test]
    fn download_paths() {
        let r = rules(
            Some("/未完成"),
            &[
                ("影片", own("", Yes(abs("/快的硬碟")))),
                ("書", own("", No)),
                ("書/漫畫", own("", Yes(String::new()))),
                ("軟體", own("", Yes("暫存".into()))),
            ],
        );
        for (category, expected) in [
            ("", Some("/未完成")),
            ("音樂", Some("/未完成/音樂")),
            ("影片", Some("/快的硬碟")),
            ("影片/電影", Some("/快的硬碟/電影")),
            ("書", None),
            ("書/小說", None),
            // 上層關閉了，自己開啟：接在上層「如果開啟」的路徑後面。
            ("書/漫畫", Some("/未完成/書/漫畫")),
            ("軟體", Some("/未完成/暫存")),
        ] {
            assert_eq!(r.download_path(category), expected.map(p), "「{category}」");
        }
        // 全域關閉時，只有自己開啟的分類（和它的子分類）才用。
        let off = rules(None, &[("影片", own("", Yes(abs("/快的硬碟"))))]);
        assert_eq!((off.download_path(""), off.download_path("音樂")), (None, None));
        assert_eq!(off.download_path("影片/電影"), Some(p("/快的硬碟/電影")));
    }

    #[test]
    fn unfinished_torrents_wait_in_the_download_path() {
        let r = rules(Some("/未完成"), &[("相同", own(&abs("/未完成/相同"), Inherit))]);
        let waiting = Location { now: p("/未完成/書"), when_finished: Some(p("/下載/書")) };
        assert_eq!(r.location("書", false), waiting);
        assert_eq!(r.location("書", true), Location { now: p("/下載/書"), when_finished: None });
        assert_eq!(r.location("相同", false).when_finished, None, "兩個路徑一樣就不用搬");
    }

    #[test]
    fn category_paths_stay_inside_the_default_folder() {
        for good in ["", "影片", "影片/電影", " 影片 "] {
            assert!(check_category_path(good).is_ok(), "「{good}」");
        }
        assert!(check_category_path(&abs("/影片庫")).is_ok());
        for bad in ["..", "../別的地方", "影片/../../別的地方", "./影片"] {
            assert!(check_category_path(bad).unwrap_err().contains("完整的路徑"), "「{bad}」");
        }
    }

    /// 哪些變更會讓哪些分類的 torrent 換位置。沒列出來的分類都不受影響。
    #[test]
    fn only_torrents_whose_path_changes_are_affected() {
        let categories = [
            ("影片", own(&abs("/影片庫"), Inherit)),
            ("軟體", own("程式", Inherit)),
            ("固定", own(&abs("/甲"), Yes(abs("/乙")))),
        ];
        let all = ["", "書", "書/小說", "影片", "影片/電影", "軟體", "軟體/工具", "固定"];
        let before = rules(None, &categories);
        let with = |save: &str, download: Option<&str>, categories: &[(&str, CategoryPaths)]| {
            PathRules::new(
                &downloads(save, download),
                &categories.iter().map(|(n, p)| (n.to_string(), p.clone())).collect(),
            )
        };
        let changed = |name: &'static str, paths: CategoryPaths| {
            let mut c = categories.to_vec();
            c.retain(|(n, _)| *n != name);
            c.push((name, paths));
            with("/下載", None, &c)
        };
        for (what, after, affected) in [
            ("沒有改變", before.clone(), &[][..]),
            ("預設儲存路徑", with("/新的", None, &categories), &["", "書", "書/小說", "軟體", "軟體/工具"]),
            (
                "開啟未完成的路徑",
                with("/下載", Some("/未完成"), &categories),
                &["", "書", "書/小說", "影片", "影片/電影", "軟體", "軟體/工具"],
            ),
            (
                "沒開啟時改未完成的路徑",
                {
                    let mut d = downloads("/下載", None);
                    d.download_path = abs("/別的");
                    PathRules::new(&d, &categories.iter().map(|(n, p)| (n.to_string(), p.clone())).collect())
                },
                &[],
            ),
            // 子分類的路徑接在上層後面，要一起處理。
            ("分類的路徑", changed("影片", own(&abs("/新影片庫"), Inherit)), &["影片", "影片/電影"]),
            ("分類的未完成路徑", changed("影片", own(&abs("/影片庫"), Yes(String::new()))), &["影片", "影片/電影"]),
            ("填了和算出來一樣的路徑", changed("書", own(&abs("/下載/書"), Inherit)), &[]),
        ] {
            let hit: Vec<&str> = all.into_iter().filter(|c| before.moves(&after, c)).collect();
            assert_eq!(hit, affected, "{what}");
        }
    }

    #[test]
    fn manual_torrents_never_move() {
        use Effect::*;
        for (auto, path_changes, manual_instead, expected) in [
            (false, true, false, Nothing),
            (false, true, true, Nothing),
            (true, false, false, Nothing),
            (true, false, true, Nothing),
            (true, true, true, BecomesManual),
            (true, true, false, Relocates),
        ] {
            assert_eq!(effect(auto, path_changes, manual_instead), expected);
        }
        // 預設值同 qBittorrent：換分類會搬；改路徑的設定不會搬。
        let d = AutoManagement::default();
        assert!(!d.by_default && !d.manual_on_category_change && !d.category_paths_in_manual);
        assert!(d.manual_on_default_path_change && d.manual_on_category_path_change);
    }
}
