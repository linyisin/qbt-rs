// qbt-rs — 分享限制：分享率、做種時間、不活動做種時間到了之後要做什麼（與引擎無關的純邏輯）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/base/bittorrent/sharelimits.h：ShareLimits、ShareLimitAction、ShareLimitsMode 與特殊值
//     （-2「預設」、-1「不限制」）。
//   - src/base/bittorrent/sessionimpl.cpp：SessionImpl::processTorrentShareLimits()（檢查順序、
//     「符合任一」與「符合全部」的判斷、達到後的動作），以及全域預設值（不限制、符合任一、停止）。
//   - src/base/bittorrent/torrentimpl.cpp：TorrentImpl::effectiveShareLimits()（個別設定是「預設」
//     的項目改用上一層的值）。
//   - sessionimpl.cpp 的 SessionImpl::categoryShareLimits() 與 session.cpp 的
//     Session::parentCategoryName()：上一層是分類，分類的「預設」再往上找父分類，最後是全域設定。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2015-2026  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2006  Christophe Dumez <chris@qbittorrent.org>
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, write to the Free Software
// Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301, USA.
//
// In addition, as a special exception, the copyright holders give permission to
// link this program with the OpenSSL project's "OpenSSL" library (or with
// modified versions of it that use the same license as the "OpenSSL" library),
// and distribute the linked executables. You must obey the GNU General Public
// License in all respects for all of the code used other than "OpenSSL".  If you
// modify file(s), you may extend this exception to your version of the file(s),
// but you are not obligated to do so. If you do not wish to do so, delete this
// exception statement from your version.

/// 一項限制：沿用上一層、不限制、或設定的值。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Limit<T> {
    /// qBittorrent 的 -2（`DEFAULT_RATIO_LIMIT`／`DEFAULT_SEEDING_TIME_LIMIT`）。
    #[default]
    Default,
    /// qBittorrent 的 -1。
    Unlimited,
    Set(T),
}

impl<T: Copy> Limit<T> {
    /// 這一項是「預設」就用 `parent` 的。
    pub fn or(self, parent: Limit<T>) -> Limit<T> {
        match self {
            Limit::Default => parent,
            other => other,
        }
    }

    /// 有設定的值才回傳（「預設」和「不限制」都是 `None`）。
    pub fn value(self) -> Option<T> {
        match self {
            Limit::Set(v) => Some(v),
            _ => None,
        }
    }
}

/// 達到限制後做的事（qBittorrent `ShareLimitAction`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareLimitAction {
    /// 沿用上一層。
    #[default]
    Default,
    Stop,
    Remove,
    RemoveWithContent,
    EnableSuperSeeding,
}

impl ShareLimitAction {
    /// 設定頁的選項（不含「預設」），順序同 qBittorrent 的 `comboRatioLimitAct`。
    pub const CHOICES: [ShareLimitAction; 4] = [
        ShareLimitAction::Stop,
        ShareLimitAction::Remove,
        ShareLimitAction::RemoveWithContent,
        ShareLimitAction::EnableSuperSeeding,
    ];

    /// 顯示文字（qBittorrent `TorrentShareLimitsWidget::shareLimitActionName`）。
    pub fn label(self) -> &'static str {
        match self {
            ShareLimitAction::Default => "預設",
            ShareLimitAction::Stop => "停止 torrent",
            ShareLimitAction::Remove => "移除 torrent",
            ShareLimitAction::RemoveWithContent => "移除 torrent 及其內容",
            ShareLimitAction::EnableSuperSeeding => "為 torrent 啟用超級做種",
        }
    }

    /// 存進資料庫的數字，同 qBittorrent 設定檔（-1 預設、0 停止、1 移除、3 連內容移除、2 超級做種）。
    pub fn to_code(self) -> i64 {
        match self {
            ShareLimitAction::Default => -1,
            ShareLimitAction::Stop => 0,
            ShareLimitAction::Remove => 1,
            ShareLimitAction::EnableSuperSeeding => 2,
            ShareLimitAction::RemoveWithContent => 3,
        }
    }

    pub fn from_code(code: i64) -> Self {
        match code {
            0 => ShareLimitAction::Stop,
            1 => ShareLimitAction::Remove,
            2 => ShareLimitAction::EnableSuperSeeding,
            3 => ShareLimitAction::RemoveWithContent,
            _ => ShareLimitAction::Default,
        }
    }
}

impl std::fmt::Display for ShareLimitAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 有好幾項限制時，要符合任一還是全部（qBittorrent `ShareLimitsMode`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareLimitsMode {
    #[default]
    Default,
    MatchAny,
    MatchAll,
}

impl ShareLimitsMode {
    pub fn label(self) -> &'static str {
        match self {
            ShareLimitsMode::Default => "預設",
            ShareLimitsMode::MatchAny => "符合任一項",
            ShareLimitsMode::MatchAll => "符合全部",
        }
    }

    /// 存進資料庫的數字，同 qBittorrent（-1 預設、0 任一、1 全部）。
    pub fn to_code(self) -> i64 {
        match self {
            ShareLimitsMode::Default => -1,
            ShareLimitsMode::MatchAny => 0,
            ShareLimitsMode::MatchAll => 1,
        }
    }

    pub fn from_code(code: i64) -> Self {
        match code {
            0 => ShareLimitsMode::MatchAny,
            1 => ShareLimitsMode::MatchAll,
            _ => ShareLimitsMode::Default,
        }
    }
}

impl std::fmt::Display for ShareLimitsMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 一組分享限制。時間單位是分鐘（同 qBittorrent）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShareLimits {
    pub ratio: Limit<f64>,
    pub seeding_minutes: Limit<u32>,
    pub inactive_minutes: Limit<u32>,
    pub mode: ShareLimitsMode,
    pub action: ShareLimitAction,
}

impl ShareLimits {
    /// 全域設定的預設值（qBittorrent `SessionImpl` 建構子）：都不限制、符合任一、停止。
    pub const GLOBAL_DEFAULT: ShareLimits = ShareLimits {
        ratio: Limit::Unlimited,
        seeding_minutes: Limit::Unlimited,
        inactive_minutes: Limit::Unlimited,
        mode: ShareLimitsMode::MatchAny,
        action: ShareLimitAction::Stop,
    };

    /// 個別設定是「預設」的項目改用 `parent` 的（`TorrentImpl::effectiveShareLimits`）。
    pub fn resolve(self, parent: &ShareLimits) -> ShareLimits {
        ShareLimits {
            ratio: self.ratio.or(parent.ratio),
            seeding_minutes: self.seeding_minutes.or(parent.seeding_minutes),
            inactive_minutes: self.inactive_minutes.or(parent.inactive_minutes),
            mode: if self.mode == ShareLimitsMode::Default {
                parent.mode
            } else {
                self.mode
            },
            action: if self.action == ShareLimitAction::Default {
                parent.action
            } else {
                self.action
            },
        }
    }

    /// 有任何一項限制。
    pub fn any(&self) -> bool {
        self.ratio.value().is_some()
            || self.seeding_minutes.value().is_some()
            || self.inactive_minutes.value().is_some()
    }
}

/// 父分類（「影片/電影」→「影片」，沒有父分類時是空字串；qBittorrent `Session::parentCategoryName`）。
pub fn parent_category(category: &str) -> &str {
    category.rfind('/').map_or("", |i| &category[..i])
}

/// 分類的分享限制，「預設」的項目已經往上解析過（qBittorrent `SessionImpl::categoryShareLimits`）：
/// 沒有分類就是全域設定；分類每一項都有設定就直接用；否則有設定的用自己的，其他用父分類的。
/// `own` 是每個分類自己的設定，沒有列出的分類每一項都是「預設」。
pub fn category_limits(
    category: &str,
    own: &std::collections::HashMap<String, ShareLimits>,
    global: &ShareLimits,
) -> ShareLimits {
    if category.is_empty() {
        return *global;
    }
    let mine = own.get(category).copied().unwrap_or_default();
    let has_defaults = mine.ratio == Limit::Default
        || mine.seeding_minutes == Limit::Default
        || mine.inactive_minutes == Limit::Default
        || mine.mode == ShareLimitsMode::Default
        || mine.action == ShareLimitAction::Default;
    if !has_defaults {
        return mine;
    }
    mine.resolve(&category_limits(parent_category(category), own, global))
}

/// 檢查時需要的 torrent 狀態。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShareStatus {
    /// 下載完成（選取的檔案都下載完）。
    pub finished: bool,
    /// 強制開始的不檢查。
    pub forced: bool,
    pub ratio: f64,
    /// 完成後做種的累計秒數。
    pub seeding_secs: u64,
    /// 距離上次傳輸的秒數；`None` 表示從來沒有傳輸過（算 0 分鐘，同 qBittorrent）。
    pub inactive_secs: Option<u64>,
}

/// 達到了哪一項限制（決定紀錄的文字）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    Ratio,
    SeedingTime,
    InactiveTime,
    /// 「符合全部」模式。
    All,
}

impl Reached {
    /// 同 qBittorrent 的紀錄文字。
    pub fn describe(self) -> &'static str {
        match self {
            Reached::Ratio => "torrent 已達到分享率上限。",
            Reached::SeedingTime => "torrent 已達到做種時間上限。",
            Reached::InactiveTime => "torrent 已達到不活動做種時間上限。",
            Reached::All => "torrent 已達到分享限制。",
        }
    }
}

/// `limits` 是已經解析過的（[`ShareLimits::resolve`]）。沒有達到、或不需要檢查時回傳 `None`。
pub fn check(limits: &ShareLimits, status: &ShareStatus) -> Option<Reached> {
    if !status.finished || status.forced || !limits.any() {
        return None;
    }
    let seeding_minutes = status.seeding_secs / 60;
    // qBittorrent `timeSinceActivity()`：從來沒有傳輸過是 -1，除以 60 後是 0 分鐘（C++ 整數除法
    // 向零取整），所以只有 0 分鐘的限制會達到。
    let inactive_minutes = status.inactive_secs.map_or(0, |s| s / 60);
    let ratio_reached = |limit: f64| status.ratio >= limit;
    let seeding_reached = |limit: u32| seeding_minutes >= u64::from(limit);
    let inactive_reached = |limit: u32| inactive_minutes >= u64::from(limit);

    if limits.mode == ShareLimitsMode::MatchAll {
        // 同 qBittorrent：只看有設定的項目，全部都達到才算。
        let all = limits.ratio.value().is_none_or(ratio_reached)
            && limits.seeding_minutes.value().is_none_or(seeding_reached)
            && limits.inactive_minutes.value().is_none_or(inactive_reached);
        return all.then_some(Reached::All);
    }
    if limits.ratio.value().is_some_and(ratio_reached) {
        Some(Reached::Ratio)
    } else if limits.seeding_minutes.value().is_some_and(seeding_reached) {
        Some(Reached::SeedingTime)
    } else if limits
        .inactive_minutes
        .value()
        .is_some_and(inactive_reached)
    {
        Some(Reached::InactiveTime)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(ratio: f64, seeding_secs: u64, inactive_secs: Option<u64>) -> ShareStatus {
        ShareStatus {
            finished: true,
            forced: false,
            ratio,
            seeding_secs,
            inactive_secs,
        }
    }

    fn limits(
        ratio: Limit<f64>,
        seeding: Limit<u32>,
        inactive: Limit<u32>,
        mode: ShareLimitsMode,
    ) -> ShareLimits {
        ShareLimits {
            ratio,
            seeding_minutes: seeding,
            inactive_minutes: inactive,
            mode,
            action: ShareLimitAction::Stop,
        }
    }

    #[test]
    fn defaults_match_qbittorrent() {
        let g = ShareLimits::GLOBAL_DEFAULT;
        assert!(!g.any());
        assert_eq!(
            (g.mode, g.action),
            (ShareLimitsMode::MatchAny, ShareLimitAction::Stop)
        );
        // 新的 torrent 每一項都是「預設」。
        assert_eq!(ShareLimits::default().resolve(&g), g);
        assert_eq!(check(&g, &done(100.0, 1 << 30, Some(1 << 30))), None);
    }

    #[test]
    fn match_any_checks_in_qbittorrent_order() {
        let l = limits(
            Limit::Set(2.0),
            Limit::Set(60),
            Limit::Set(30),
            ShareLimitsMode::MatchAny,
        );
        assert_eq!(check(&l, &done(1.9, 59 * 60, Some(29 * 60))), None);
        assert_eq!(check(&l, &done(2.0, 0, None)), Some(Reached::Ratio));
        assert_eq!(
            check(&l, &done(0.5, 60 * 60, None)),
            Some(Reached::SeedingTime)
        );
        assert_eq!(
            check(&l, &done(0.5, 0, Some(30 * 60))),
            Some(Reached::InactiveTime)
        );
        // 兩項都達到時，回報順序在前的那一項。
        assert_eq!(check(&l, &done(3.0, 90 * 60, None)), Some(Reached::Ratio));
    }

    #[test]
    fn match_all_needs_every_set_limit() {
        let l = limits(
            Limit::Set(1.0),
            Limit::Set(10),
            Limit::Unlimited,
            ShareLimitsMode::MatchAll,
        );
        assert_eq!(check(&l, &done(1.5, 9 * 60, None)), None);
        assert_eq!(check(&l, &done(0.9, 10 * 60, None)), None);
        assert_eq!(check(&l, &done(1.0, 10 * 60, None)), Some(Reached::All));
        // 從來沒有傳輸過算 0 分鐘（同 qBittorrent）：只有 0 分鐘的限制會達到。
        let inactive = limits(
            Limit::Unlimited,
            Limit::Unlimited,
            Limit::Set(1),
            ShareLimitsMode::MatchAll,
        );
        assert_eq!(check(&inactive, &done(0.0, 0, None)), None);
        assert_eq!(
            check(&inactive, &done(0.0, 0, Some(60))),
            Some(Reached::All)
        );
        let zero = limits(
            Limit::Unlimited,
            Limit::Unlimited,
            Limit::Set(0),
            ShareLimitsMode::MatchAny,
        );
        assert_eq!(
            check(&zero, &done(0.0, 0, None)),
            Some(Reached::InactiveTime)
        );
    }

    #[test]
    fn unfinished_and_forced_are_skipped() {
        let l = limits(
            Limit::Set(0.0),
            Limit::Unlimited,
            Limit::Unlimited,
            ShareLimitsMode::MatchAny,
        );
        assert_eq!(check(&l, &done(0.0, 0, None)), Some(Reached::Ratio));
        assert_eq!(
            check(
                &l,
                &ShareStatus {
                    finished: false,
                    ..done(5.0, 0, None)
                }
            ),
            None
        );
        assert_eq!(
            check(
                &l,
                &ShareStatus {
                    forced: true,
                    ..done(5.0, 0, None)
                }
            ),
            None
        );
    }

    #[test]
    fn per_torrent_overrides_global() {
        let global = ShareLimits {
            ratio: Limit::Set(2.0),
            seeding_minutes: Limit::Set(60),
            action: ShareLimitAction::Remove,
            ..ShareLimits::GLOBAL_DEFAULT
        };
        let own = ShareLimits {
            ratio: Limit::Unlimited,
            action: ShareLimitAction::EnableSuperSeeding,
            ..Default::default()
        };
        let eff = own.resolve(&global);
        assert_eq!(eff.ratio, Limit::Unlimited);
        assert_eq!(eff.seeding_minutes, Limit::Set(60));
        assert_eq!(eff.mode, ShareLimitsMode::MatchAny);
        assert_eq!(eff.action, ShareLimitAction::EnableSuperSeeding);
        assert_eq!(check(&eff, &done(10.0, 0, None)), None);
    }

    #[test]
    fn category_limits_follow_parent_then_global() {
        let global = ShareLimits {
            ratio: Limit::Set(2.0),
            ..ShareLimits::GLOBAL_DEFAULT
        };
        let mut own = std::collections::HashMap::new();
        own.insert(
            "影片".to_string(),
            ShareLimits {
                seeding_minutes: Limit::Set(60),
                action: ShareLimitAction::Remove,
                ..Default::default()
            },
        );
        own.insert(
            "影片/電影".to_string(),
            ShareLimits {
                ratio: Limit::Unlimited,
                ..Default::default()
            },
        );
        assert_eq!(parent_category("影片/電影/老片"), "影片/電影");
        assert_eq!(parent_category("影片"), "");

        assert_eq!(category_limits("", &own, &global), global, "未分類用全域");
        let movies = category_limits("影片/電影", &own, &global);
        assert_eq!(movies.ratio, Limit::Unlimited, "自己的設定優先");
        assert_eq!(movies.seeding_minutes, Limit::Set(60), "再來是父分類");
        assert_eq!(movies.action, ShareLimitAction::Remove);
        assert_eq!(movies.mode, ShareLimitsMode::MatchAny, "最後是全域");
        // 沒有設定的子分類整組沿用父分類。
        assert_eq!(
            category_limits("影片/動畫", &own, &global),
            category_limits("影片", &own, &global)
        );
        // torrent 自己的「預設」用分類的。
        let torrent = ShareLimits {
            action: ShareLimitAction::Stop,
            ..Default::default()
        };
        let eff = torrent.resolve(&movies);
        assert_eq!(
            (eff.ratio, eff.seeding_minutes, eff.action),
            (Limit::Unlimited, Limit::Set(60), ShareLimitAction::Stop)
        );
    }

    #[test]
    fn codes_roundtrip() {
        for a in ShareLimitAction::CHOICES
            .into_iter()
            .chain([ShareLimitAction::Default])
        {
            assert_eq!(ShareLimitAction::from_code(a.to_code()), a);
        }
        for m in [
            ShareLimitsMode::Default,
            ShareLimitsMode::MatchAny,
            ShareLimitsMode::MatchAll,
        ] {
            assert_eq!(ShareLimitsMode::from_code(m.to_code()), m);
        }
    }
}
