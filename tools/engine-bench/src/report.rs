// qbt-rs — engine-bench：中位數、範圍、輸贏與表格
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use std::fmt::Write;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Metric {
    /// MiB/s
    Speed,
    /// 毫秒
    Time,
    /// 每 GiB 的 CPU 秒數
    Cpu,
    /// MiB
    Memory,
    /// 完整的程式：從開始執行到畫面載入完，毫秒
    Start,
    /// 閒置時的 CPU，一個核心是 100%
    IdleCpu,
    /// 閒置時佔用的記憶體，MiB
    Pss,
    /// 點選與捲動之後到畫面更新，毫秒
    Select,
    Scroll,
    Reads,
    /// MiB
    Written,
    Writes,
    Flushes,
    /// 同時進行的 TCP 下載還剩多少速度，%
    OthersSpeed,
    /// 其他程式的網路來回多了多少毫秒
    AddedDelay,
}

impl Metric {
    fn label(self) -> &'static str {
        match self {
            Metric::Speed => "速度 MiB/s",
            Metric::Time => "時間 ms",
            Metric::Cpu => "CPU 秒/GiB",
            Metric::Memory => "記憶體 MiB",
            Metric::Start => "啟動 ms",
            Metric::IdleCpu => "閒置 CPU %",
            Metric::Pss => "閒置記憶體 MiB",
            Metric::Select => "點選 ms",
            Metric::Scroll => "捲動 ms",
            Metric::Reads => "讀取次數",
            Metric::Written => "寫入 MiB",
            Metric::Writes => "寫入次數",
            Metric::Flushes => "強制寫入次數",
            Metric::OthersSpeed => "同時的 TCP 剩 %",
            Metric::AddedDelay => "增加的延遲 ms",
        }
    }

    fn show(self, v: f64) -> String {
        match self {
            Metric::Cpu | Metric::IdleCpu => format!("{v:.2}"),
            Metric::Select | Metric::Scroll => format!("{v:.1}"),
            Metric::Time | Metric::Memory | Metric::Speed if v.abs() < 100.0 => format!("{v:.1}"),
            _ => format!("{v:.0}"),
        }
    }
}

/// 一次執行的結果：情境 → 項目 → 引擎 → 每次的數字。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Results(pub BTreeMap<String, BTreeMap<Metric, BTreeMap<String, Vec<f64>>>>);

pub fn median(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => f64::NAN,
        n if n % 2 == 1 => v[n / 2],
        n => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

fn range(values: &[f64]) -> (f64, f64) {
    values.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(*v), hi.max(*v)))
}

/// `a` 和 `b` 比。數字相同才算平手，沒有容許範圍（使用者 2026-12-29 決定）；兩邊的範圍重疊時註明，
/// 多跑幾次才能下結論。
fn verdict(metric: Metric, a: &[f64], b: &[f64]) -> String {
    let (ma, mb) = (median(a), median(b));
    let word = if ma == mb {
        "平手"
    } else if (ma > mb) == matches!(metric, Metric::Speed | Metric::OthersSpeed) {
        "贏"
    } else {
        "輸"
    };
    let ((lo_a, hi_a), (lo_b, hi_b)) = (range(a), range(b));
    let overlap = ma != mb && lo_a <= hi_b && lo_b <= hi_a;
    format!("{word}{}", if overlap { "（範圍重疊）" } else { "" })
}

impl Results {
    pub fn add(&mut self, scenario: &str, engine: &str, metric: Metric, value: f64) {
        // 磁碟的計數扣掉背景活動之後會有小數與負數，都是雜訊。
        let counted = matches!(metric, Metric::Reads | Metric::Written | Metric::Writes | Metric::Flushes);
        let value = if counted { value.round().max(0.0) } else { value };
        let scenario = self.0.entry(scenario.to_string()).or_default();
        scenario.entry(metric).or_default().entry(engine.to_string()).or_default().push(value);
    }

    /// Markdown 表格。`before`：同一個工具之前存的結果，多一欄 rqbit 的變化。
    pub fn table(&self, [ours, theirs]: [&str; 2], order: &[&str], before: Option<&Results>) -> String {
        let mut out = format!("| 情境 | 項目 | {ours} | {theirs} | 結果 |");
        out += if before.is_some() { " 之前 |\n|---|---|---|---|---|---|\n" } else { "\n|---|---|---|---|---|\n" };
        let cell = |metric: Metric, v: Option<&Vec<f64>>| match v {
            None => "—".to_string(),
            Some(v) => {
                let (lo, hi) = range(v);
                format!("{}（{}～{}）", metric.show(median(v)), metric.show(lo), metric.show(hi))
            }
        };
        for name in order {
            for (metric, engines) in self.0.get(*name).into_iter().flatten() {
                let (a, b) = (engines.get(ours), engines.get(theirs));
                let new = a;
                let result = match (a, b) {
                    (Some(a), Some(b)) => verdict(*metric, a, b),
                    _ => "—".into(),
                };
                let (a, b) = (cell(*metric, a), cell(*metric, b));
                let _ = write!(out, "| {name} | {} | {a} | {b} | {result} |", metric.label());
                if let Some(before) = before {
                    let old = before.0.get(*name).and_then(|m| m.get(metric)).and_then(|e| e.get(ours));
                    let change = match (old, new) {
                        (Some(old), Some(new)) if median(old) != 0.0 => {
                            format!("，{:+.1}%", (median(new) / median(old) - 1.0) * 100.0)
                        }
                        _ => String::new(),
                    };
                    let _ = write!(out, " {}{change} |", cell(*metric, old));
                }
                out.push('\n');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
        assert!(median(&[]).is_nan());
    }

    #[test]
    fn verdicts_have_no_tolerance() {
        assert_eq!(verdict(Metric::Speed, &[101.0], &[100.0]), "贏");
        assert_eq!(verdict(Metric::Cpu, &[1.01], &[1.0]), "輸", "CPU 越少越好");
        assert_eq!(verdict(Metric::Speed, &[100.0], &[100.0]), "平手");
        assert_eq!(verdict(Metric::Speed, &[90.0, 101.0, 110.0], &[95.0, 100.0, 105.0]), "贏（範圍重疊）");
    }

    #[test]
    fn disk_noise_is_not_a_result() {
        let mut r = Results::default();
        r.add("硬碟", "rqbit", Metric::Flushes, -0.4);
        r.add("硬碟", "libtorrent", Metric::Flushes, 0.3);
        assert!(r.table(["rqbit", "libtorrent"], &["硬碟"], None).ends_with("| 0（0～0） | 0（0～0） | 平手 |\n"));
    }

    #[test]
    fn table_with_an_older_run() {
        let mut new = Results::default();
        let mut old = Results::default();
        for v in [120.0, 110.0, 100.0] {
            new.add("下載", "rqbit", Metric::Speed, v);
        }
        new.add("下載", "libtorrent", Metric::Speed, 200.0);
        old.add("下載", "rqbit", Metric::Speed, 100.0);
        let table = new.table(["rqbit", "libtorrent"], &["沒跑的", "下載"], Some(&old));
        let row = table.lines().last().unwrap();
        assert_eq!(row, "| 下載 | 速度 MiB/s | 110（100～120） | 200（200～200） | 輸 | 100（100～100），+10.0% |");
        let json = serde_json::to_string(&new).unwrap();
        assert_eq!(serde_json::from_str::<Results>(&json).unwrap(), new);
    }
}
