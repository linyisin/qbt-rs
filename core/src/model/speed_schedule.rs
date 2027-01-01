// qbt-rs — 替代速率限制的排程（qBittorrent「選項 → 速度 → 排程替代速率限制」）
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 翻譯自 qBittorrent（commit d9aae7f）：
//   - src/base/bittorrent/bandwidthscheduler.cpp：isScheduledDay、isTimeForAlternative（跨午夜的時段
//     算在開始的那一天）；每 30 秒檢查一次、只在進出時段時切換（中間手動切換的會保留到下一次進出）。
//   - src/base/preferences.cpp：預設 08:00～20:00、每天；preferences.h 的 Scheduler::Days（存檔用的數字）。
//
// qBittorrent 的原始版權聲明：
//
// Bittorrent Client using Qt and libtorrent.
// Copyright (C) 2017  Vladimir Golovnev <glassez@yandex.ru>
// Copyright (C) 2010  Christophe Dumez <chris@qbittorrent.org>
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

use chrono::{Datelike, Duration, NaiveDate, NaiveTime};

/// 哪幾天（qBittorrent `Scheduler::Days`，數字是存檔用的值）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScheduleDays {
    #[default]
    EveryDay,
    Weekday,
    Weekend,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl ScheduleDays {
    pub const ALL: [ScheduleDays; 10] = [
        ScheduleDays::EveryDay,
        ScheduleDays::Weekday,
        ScheduleDays::Weekend,
        ScheduleDays::Monday,
        ScheduleDays::Tuesday,
        ScheduleDays::Wednesday,
        ScheduleDays::Thursday,
        ScheduleDays::Friday,
        ScheduleDays::Saturday,
        ScheduleDays::Sunday,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScheduleDays::EveryDay => "每天",
            ScheduleDays::Weekday => "平日（週一到週五）",
            ScheduleDays::Weekend => "週末",
            ScheduleDays::Monday => "星期一",
            ScheduleDays::Tuesday => "星期二",
            ScheduleDays::Wednesday => "星期三",
            ScheduleDays::Thursday => "星期四",
            ScheduleDays::Friday => "星期五",
            ScheduleDays::Saturday => "星期六",
            ScheduleDays::Sunday => "星期日",
        }
    }

    pub fn to_code(self) -> u8 {
        ScheduleDays::ALL
            .iter()
            .position(|d| *d == self)
            .unwrap_or(0) as u8
    }

    pub fn from_code(code: u8) -> Self {
        ScheduleDays::ALL
            .get(code as usize)
            .copied()
            .unwrap_or_default()
    }

    /// `weekday`：1 是星期一……7 是星期日（同 Qt 的 dayOfWeek）。
    fn contains(self, weekday: u32) -> bool {
        match self {
            ScheduleDays::EveryDay => true,
            ScheduleDays::Weekday => (1..=5).contains(&weekday),
            ScheduleDays::Weekend => weekday == 6 || weekday == 7,
            day => u32::from(day.to_code()) - 2 == weekday,
        }
    }
}

impl std::fmt::Display for ScheduleDays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// 排程：在 `start`～`end`（含兩端）用替代速率。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeedSchedule {
    pub start: NaiveTime,
    pub end: NaiveTime,
    pub days: ScheduleDays,
}

impl Default for SpeedSchedule {
    fn default() -> Self {
        SpeedSchedule {
            start: NaiveTime::from_hms_opt(8, 0, 0).unwrap_or_default(),
            end: NaiveTime::from_hms_opt(20, 0, 0).unwrap_or_default(),
            days: ScheduleDays::EveryDay,
        }
    }
}

impl SpeedSchedule {
    /// 現在（當地時間）是否在時段內（qBittorrent `isTimeForAlternative`）。
    pub fn is_active(&self, today: NaiveDate, now: NaiveTime) -> bool {
        let weekday = |d: NaiveDate| d.weekday().number_from_monday();
        if self.start <= self.end {
            return self.start <= now && now <= self.end && self.days.contains(weekday(today));
        }
        // 跨午夜：算在開始的那一天。
        if now >= self.start {
            return self.days.contains(weekday(today));
        }
        if now <= self.end {
            return self.days.contains(weekday(today - Duration::days(1)));
        }
        false
    }
}

impl SpeedSchedule {
    /// 排程開著時每次檢查：進出時段才回傳要切換成的狀態（`last` 是上次看到的；`None` 表示剛開啟
    /// 排程，同 qBittorrent `BandwidthScheduler::start` 馬上依目前的時段設定一次）。中間手動切換的
    /// 替代速率會保留到下一次進出時段。
    pub fn transition(
        &self,
        last: &mut Option<bool>,
        today: NaiveDate,
        now: NaiveTime,
    ) -> Option<bool> {
        let active = self.is_active(today, now);
        if *last == Some(active) {
            return None;
        }
        *last = Some(active);
        Some(active)
    }
}

/// 「HH:MM」→ 時間；格式不對時回傳 `None`。
pub fn parse_time(text: &str) -> Option<NaiveTime> {
    let (h, m) = text.trim().split_once(':')?;
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m.trim().parse().ok()?, 0)
}

pub fn format_time(time: NaiveTime) -> String {
    time.format("%H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    // 2026-11-23 是星期一。
    fn monday() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 23).unwrap()
    }

    #[test]
    fn daytime_window() {
        let s = SpeedSchedule::default();
        assert!(!s.is_active(monday(), t(7, 59)));
        assert!(s.is_active(monday(), t(8, 0)), "含開始");
        assert!(s.is_active(monday(), t(20, 0)), "含結束");
        assert!(!s.is_active(monday(), t(20, 1)));
    }

    #[test]
    fn days() {
        let weekend = SpeedSchedule {
            days: ScheduleDays::Weekend,
            ..Default::default()
        };
        let saturday = monday() + Duration::days(5);
        assert!(!weekend.is_active(monday(), t(12, 0)));
        assert!(weekend.is_active(saturday, t(12, 0)));
        let tuesday = SpeedSchedule {
            days: ScheduleDays::Tuesday,
            ..Default::default()
        };
        assert!(tuesday.is_active(monday() + Duration::days(1), t(12, 0)));
        assert!(!tuesday.is_active(monday(), t(12, 0)));
        let weekday = SpeedSchedule {
            days: ScheduleDays::Weekday,
            ..Default::default()
        };
        assert!(
            weekday.is_active(monday() + Duration::days(4), t(12, 0)),
            "星期五"
        );
        assert!(!weekday.is_active(saturday, t(12, 0)));
    }

    #[test]
    fn overnight_belongs_to_the_starting_day() {
        // 星期五 22:00～隔天 06:00。
        let s = SpeedSchedule {
            start: t(22, 0),
            end: t(6, 0),
            days: ScheduleDays::Friday,
        };
        let friday = monday() + Duration::days(4);
        let saturday = friday + Duration::days(1);
        assert!(s.is_active(friday, t(23, 0)));
        assert!(s.is_active(saturday, t(5, 0)), "星期六清晨還是星期五的時段");
        assert!(!s.is_active(saturday, t(23, 0)), "星期六晚上不是");
        assert!(!s.is_active(friday, t(12, 0)));
    }

    #[test]
    fn switches_only_on_entering_or_leaving() {
        let s = SpeedSchedule::default();
        let mut last = None;
        assert_eq!(
            s.transition(&mut last, monday(), t(7, 0)),
            Some(false),
            "剛開啟：照目前的時段"
        );
        assert_eq!(s.transition(&mut last, monday(), t(7, 30)), None);
        assert_eq!(
            s.transition(&mut last, monday(), t(8, 0)),
            Some(true),
            "進入時段"
        );
        assert_eq!(
            s.transition(&mut last, monday(), t(12, 0)),
            None,
            "中間不動（手動切換的保留）"
        );
        assert_eq!(
            s.transition(&mut last, monday(), t(20, 1)),
            Some(false),
            "離開時段"
        );
    }

    #[test]
    fn codes_and_time_text() {
        for d in ScheduleDays::ALL {
            assert_eq!(ScheduleDays::from_code(d.to_code()), d);
        }
        assert_eq!(ScheduleDays::Sunday.to_code(), 9, "同 qBittorrent 的存檔值");
        assert_eq!(parse_time(" 7:05 "), Some(t(7, 5)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("abc"), None);
        assert_eq!(format_time(t(7, 5)), "07:05");
    }
}
