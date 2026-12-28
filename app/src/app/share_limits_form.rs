// qbt-rs — 分享限制的輸入表單（設定頁的「做種限制」與右鍵選單的「分享限制…」共用）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent：
//   - src/gui/optionsdialog.{ui,cpp}「BitTorrent → 做種限制」（Copyright (C) 2006 Christophe Dumez
//     等，GPLv2+）：三個核取方塊＋數值、「以上任一項／以上全部」、「然後」的動作。預設值分享率 1、
//     時間 1440 分鐘；上限是分享率 INT_MAX（optionsdialog.cpp 的 setMaximum）、時間 9999999 分鐘
//     （.ui 的 maximum）。
//   - src/gui/torrentsharelimitswidget.{ui,cpp}（Copyright (C) 2024 Vladimir Golovnev，GPLv2+）：
//     個別 torrent 的每一項是「預設／不限制／設定為」，模式與動作多一個「預設」。

use crate::model::share_limits::{Limit, ShareLimitAction, ShareLimits, ShareLimitsMode};

/// 分享率上限的最大值（qBittorrent `spinMaxRatio->setMaximum(INT_MAX)`）。
pub const MAX_RATIO_LIMIT: f64 = i32::MAX as f64;
/// 時間上限的最大值，分鐘（qBittorrent `spinMaxSeedingMinutes` 的 maximum）。
pub const MAX_MINUTES: u32 = 9_999_999;

/// 三項限制中的哪一項。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareLimitKind {
    Ratio,
    SeedingTime,
    InactiveTime,
}

/// 每一項的選擇。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitChoice {
    /// 沿用全域設定（只有個別 torrent 有）。
    Default,
    Unlimited,
    Set,
}

/// 一項限制的輸入：選擇＋數值（數字先存成文字，送出時才檢查）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LimitField {
    pub choice: LimitChoice,
    pub value: String,
}

impl LimitField {
    fn of<T: Copy + ToString>(limit: Limit<T>, fallback: &str) -> Self {
        match limit {
            Limit::Default => LimitField { choice: LimitChoice::Default, value: fallback.to_string() },
            Limit::Unlimited => LimitField { choice: LimitChoice::Unlimited, value: fallback.to_string() },
            Limit::Set(v) => LimitField { choice: LimitChoice::Set, value: v.to_string() },
        }
    }
}

/// 分享限制的輸入內容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareLimitsForm {
    pub ratio: LimitField,
    pub seeding: LimitField,
    pub inactive: LimitField,
    pub mode: ShareLimitsMode,
    pub action: ShareLimitAction,
}

impl ShareLimitsForm {
    /// 「設定為」還沒填值時預先放的數字（qBittorrent 的 spin box 預設值）。
    pub fn from_limits(limits: &ShareLimits) -> Self {
        ShareLimitsForm {
            ratio: LimitField::of(limits.ratio, "1"),
            seeding: LimitField::of(limits.seeding_minutes, "1440"),
            inactive: LimitField::of(limits.inactive_minutes, "1440"),
            mode: limits.mode,
            action: limits.action,
        }
    }

    pub fn field(&self, kind: ShareLimitKind) -> &LimitField {
        match kind {
            ShareLimitKind::Ratio => &self.ratio,
            ShareLimitKind::SeedingTime => &self.seeding,
            ShareLimitKind::InactiveTime => &self.inactive,
        }
    }

    pub fn field_mut(&mut self, kind: ShareLimitKind) -> &mut LimitField {
        match kind {
            ShareLimitKind::Ratio => &mut self.ratio,
            ShareLimitKind::SeedingTime => &mut self.seeding,
            ShareLimitKind::InactiveTime => &mut self.inactive,
        }
    }

    /// 數值不對時的說明（顯示在輸入框下面）；沒選「設定為」的不檢查。
    pub fn error(&self, kind: ShareLimitKind) -> Option<&'static str> {
        let field = self.field(kind);
        if field.choice != LimitChoice::Set {
            return None;
        }
        let text = field.value.trim();
        match kind {
            ShareLimitKind::Ratio => match text.parse::<f64>() {
                Ok(v) if (0.0..=MAX_RATIO_LIMIT).contains(&v) => None,
                _ => Some("請輸入 0 以上的數字，例如 1.5"),
            },
            ShareLimitKind::SeedingTime | ShareLimitKind::InactiveTime => match text.parse::<u32>() {
                Ok(v) if v <= MAX_MINUTES => None,
                _ => Some("請輸入 0 到 9999999 之間的整數（分鐘）"),
            },
        }
    }

    /// 轉成分享限制；有欄位不對時回傳第一個錯誤的說明。
    pub fn parse(&self) -> Result<ShareLimits, &'static str> {
        for kind in [ShareLimitKind::Ratio, ShareLimitKind::SeedingTime, ShareLimitKind::InactiveTime] {
            if let Some(error) = self.error(kind) {
                return Err(error);
            }
        }
        let minutes = |f: &LimitField| match f.choice {
            LimitChoice::Default => Limit::Default,
            LimitChoice::Unlimited => Limit::Unlimited,
            LimitChoice::Set => Limit::Set(f.value.trim().parse().unwrap_or(0)),
        };
        Ok(ShareLimits {
            ratio: match self.ratio.choice {
                LimitChoice::Default => Limit::Default,
                LimitChoice::Unlimited => Limit::Unlimited,
                LimitChoice::Set => Limit::Set(self.ratio.value.trim().parse().unwrap_or(0.0)),
            },
            seeding_minutes: minutes(&self.seeding),
            inactive_minutes: minutes(&self.inactive),
            mode: self.mode,
            action: self.action,
        })
    }

    /// 設定頁：有勾任何一項時，「然後」的動作才有意義（qBittorrent `toggleComboRatioLimitAct`）。
    #[cfg(test)]
    pub fn any_set(&self) -> bool {
        [&self.ratio, &self.seeding, &self.inactive].iter().any(|f| f.choice == LimitChoice::Set)
    }
}

/// 一項限制的文字，例如「2」「1440 分鐘」「不限制」（對話框裡說明預設值用）。
pub fn describe_ratio(limit: Limit<f64>) -> String {
    match limit {
        Limit::Set(v) => format!("{v:.2}"),
        _ => "不限制".to_string(),
    }
}

pub fn describe_minutes(limit: Limit<u32>) -> String {
    match limit {
        Limit::Set(v) => format!("{v} 分鐘"),
        _ => "不限制".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_validation() {
        let limits = ShareLimits {
            ratio: Limit::Set(1.5),
            seeding_minutes: Limit::Unlimited,
            inactive_minutes: Limit::Default,
            mode: ShareLimitsMode::MatchAll,
            action: ShareLimitAction::Remove,
        };
        let mut form = ShareLimitsForm::from_limits(&limits);
        assert_eq!(form.parse(), Ok(limits));
        assert!(form.any_set());

        // 沒選「設定為」的欄位不檢查；選了就要是範圍內的數字。
        form.seeding.value = "abc".into();
        assert_eq!(form.parse(), Ok(limits));
        form.seeding.choice = LimitChoice::Set;
        assert!(form.error(ShareLimitKind::SeedingTime).is_some());
        form.seeding.value = "10000000".into();
        assert!(form.parse().is_err());
        form.seeding.value = " 60 ".into();
        assert_eq!(form.parse().unwrap().seeding_minutes, Limit::Set(60));
        form.ratio.value = "-1".into();
        assert!(form.error(ShareLimitKind::Ratio).unwrap().contains("0 以上"));

        let global = ShareLimitsForm::from_limits(&ShareLimits::GLOBAL_DEFAULT);
        assert!(!global.any_set());
        assert_eq!(global.ratio.value, "1", "勾選後預先放的數字");
    }
}
