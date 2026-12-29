// qbt-rs — tracker 清單：文字格式（空行分隔層級）與新增、編輯、移除、換層
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/base/bittorrent/trackerentry.cpp、src/gui/trackerlist/trackerlistwidget.cpp、
// src/gui/trackersadditiondialog.cpp。原作者版權聲明：
//   Bittorrent Client using Qt and libtorrent.
//   Copyright (C) 2015-2023  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
//
// 層級的規則（先用哪一個、什麼時候換）在引擎：rqbit/crates/tracker_comms/src/tracker_tiers.rs。

use librqbit::{Tracker, TrackerList};

use super::{parse_tracker_url, BackendError};

/// 一行一個網址；每個空行把後面的往下移一層（qBittorrent `parseTrackerEntries`）。
fn lines(text: &str) -> impl Iterator<Item = (&str, u32)> {
    let mut tier = 0u32;
    text.lines().map(str::trim).filter_map(move |line| {
        if line.is_empty() {
            tier = tier.saturating_add(1);
            return None;
        }
        Some((line, tier))
    })
}

/// 存起來的或下載來的清單：看不懂的行略過。
pub fn parse(text: &str) -> TrackerList {
    lines(text).filter_map(|(url, tier)| Some(Tracker { url: url.parse().ok()?, tier })).collect()
}

/// 使用者輸入的清單：有一行不對就不接受。
pub fn parse_input(text: &str) -> Result<TrackerList, BackendError> {
    let list: TrackerList = lines(text)
        .map(|(line, tier)| Ok(Tracker { url: parse_tracker_url(line)?, tier }))
        .collect::<Result<Vec<_>, BackendError>>()?
        .into_iter()
        .collect();
    if list.is_empty() {
        return Err(BackendError::new("沒有輸入 tracker", "請一行輸入一個 tracker 網址"));
    }
    Ok(list)
}

/// [`parse`] 讀得回來的文字。
pub fn to_text(list: &TrackerList) -> String {
    let mut out = String::new();
    let mut tier = 0;
    for t in list.iter() {
        for _ in tier..t.tier {
            out.push('\n');
        }
        tier = t.tier;
        out.push_str(t.url.as_str());
        out.push('\n');
    }
    out
}

/// 新增的放在現有的層級之後（qBittorrent `TrackersAdditionDialog::onAccepted`）；已經有的不動。
pub fn add(mut list: TrackerList, new: TrackerList) -> TrackerList {
    list.append(new);
    list
}

pub fn remove(list: TrackerList, urls: &[String]) -> TrackerList {
    list.into_iter().filter(|t| !urls.iter().any(|u| u == t.url.as_str())).collect()
}

/// 把 `old` 換成 `new`，層級不變（qBittorrent `editSelectedTracker`：新網址已經在清單裡時不改）。
pub fn edit(list: TrackerList, old: &str, new: &str) -> Result<TrackerList, BackendError> {
    let new = parse_tracker_url(new)?;
    if new.as_str() == old {
        return Ok(list);
    }
    if list.urls().any(|u| *u == new) {
        return Err(BackendError::new("這個 tracker 已經在清單裡了", "請輸入別的網址，或直接移除原本的那一個"));
    }
    if !list.urls().any(|u| u.as_str() == old) {
        return Err(BackendError::new("找不到要編輯的 tracker", "它可能已經被移除了，請重新整理清單"));
    }
    Ok(list.into_iter().map(|t| if t.url.as_str() == old { Tracker { url: new.clone(), ..t } } else { t }).collect())
}

/// 往上（先用）或往下一層；最上面的不能再往上（qBittorrent `decreaseSelectedTrackerTiers`、
/// `increaseSelectedTrackerTiers`）。
pub fn move_tier(list: TrackerList, urls: &[String], up: bool) -> TrackerList {
    list.into_iter()
        .map(|t| {
            if !urls.iter().any(|u| u == t.url.as_str()) {
                return t;
            }
            let tier = if up { t.tier.saturating_sub(1) } else { t.tier.saturating_add(1) };
            Tracker { tier, ..t }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiers(list: &TrackerList) -> Vec<(&str, u32)> {
        list.iter().map(|t| (t.url.host_str().unwrap(), t.tier)).collect()
    }

    const TEXT: &str = "http://a/x\n  udp://b:1/x \r\n\nhttp://c/x\n\n\nhttp://d/x";

    #[test]
    fn blank_lines_separate_tiers() {
        let list = parse(TEXT);
        assert_eq!(tiers(&list), [("a", 0), ("b", 0), ("c", 1), ("d", 3)]);
        assert_eq!(parse(&to_text(&list)), list, "存起來再讀回來一樣，包括空的層級");
        let list = parse("\nhttp://a/x\n不是網址\nhttp://a/x\n\nhttp://a/x");
        assert_eq!(tiers(&list), [("a", 1)], "看不懂的略過，重複的只留第一個");
        assert_eq!(parse(&to_text(&list)), list);
        assert!(parse("\n\n").is_empty());
        assert_eq!(to_text(&TrackerList::default()), "");
    }

    #[test]
    fn input_is_checked() {
        assert_eq!(parse_input(TEXT).unwrap(), parse(TEXT));
        assert!(parse_input("http://a/x\nftp://b/x").unwrap_err().what.contains("ftp://b/x"));
        assert!(parse_input(" \n\n").unwrap_err().what.contains("沒有輸入"));
    }

    #[test]
    fn editing() {
        let list = || parse(TEXT);
        let url = |s: &str| vec![s.to_string()];
        let added = add(list(), parse("http://e/x\nhttp://a/x\n\nhttp://f/x"));
        assert_eq!(tiers(&added)[4..], [("e", 4), ("f", 5)], "接在最後一層之後，已經有的不動");
        assert_eq!(tiers(&remove(list(), &url("http://a/x"))), [("b", 0), ("c", 1), ("d", 3)]);

        assert_eq!(tiers(&edit(list(), "http://c/x", "http://n/x").unwrap())[2], ("n", 1), "層級不變");
        assert!(edit(list(), "http://c/x", "http://a/x").is_err(), "已經有的網址");
        assert!(edit(list(), "http://z/x", "http://n/x").is_err(), "不在清單裡");
        assert_eq!(edit(list(), "http://c/x", "http://c/x").unwrap(), list());

        let both = vec!["http://a/x".to_string(), "http://c/x".to_string()];
        assert_eq!(tiers(&move_tier(list(), &both, true)), [("a", 0), ("b", 0), ("c", 0), ("d", 3)]);
        assert_eq!(tiers(&move_tier(list(), &both, false)), [("b", 0), ("a", 1), ("c", 2), ("d", 3)]);
    }
}
