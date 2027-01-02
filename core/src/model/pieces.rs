// qbt-rs — 分塊圖：哪些地方已經有了
// SPDX-License-Identifier: GPL-3.0-or-later

/// 把分塊壓縮成 `columns` 個像素欄，相鄰且比例相同的欄合併成一段：(起點, 寬度, 完成比例)。
pub fn piece_runs(pieces: &[bool], columns: usize) -> Vec<(usize, usize, f32)> {
    let n = pieces.len();
    if n == 0 || columns == 0 {
        return Vec::new();
    }
    let mut runs: Vec<(usize, usize, f32)> = Vec::new();
    for x in 0..columns {
        let start = x * n / columns;
        let end = ((x + 1) * n / columns).max(start + 1).min(n);
        let have = pieces[start..end].iter().filter(|p| **p).count();
        // 量化成 1/16，相鄰欄才容易合併，畫的矩形數量才不會隨寬度暴增。
        let ratio = ((have as f32 / (end - start) as f32) * 16.0).round() / 16.0;
        match runs.last_mut() {
            Some(last) if last.2 == ratio && last.0 + last.1 == x => last.1 += 1,
            _ => runs.push((x, 1, ratio)),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piece_runs_merge_and_cover_every_column() {
        assert!(piece_runs(&[], 10).is_empty());
        assert!(piece_runs(&[true], 0).is_empty());

        let pieces = [true, true, true, true, false, false, false, false];
        let runs = piece_runs(&pieces, 4);
        assert_eq!(runs, vec![(0, 2, 1.0), (2, 2, 0.0)]);

        // 分塊比像素少：每個像素欄都要有對應的分塊，不能越界。
        let runs = piece_runs(&[true, false], 7);
        assert_eq!(runs.iter().map(|r| r.1).sum::<usize>(), 7);

        // 分塊比像素多：部分完成的欄用比例表示。
        let half: Vec<bool> = (0..100).map(|i| i % 2 == 0).collect();
        let runs = piece_runs(&half, 10);
        assert_eq!(runs, vec![(0, 10, 0.5)]);
    }
}
