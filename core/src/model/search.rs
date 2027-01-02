// qbt-rs — 搜尋結果的篩選與排序
// SPDX-License-Identifier: GPL-3.0-or-later
//
// 對照 qBittorrent src/gui/search/searchsortmodel.cpp（2026-11-17 版）：
//   Copyright (C) 2025  Vladimir Golovnev <glassez@yandex.ru>
//   Copyright (C) 2013  sledgehammer999 <hammered999@gmail.com>
//   授權：GPL-2.0-or-later（附 OpenSSL 連結例外）

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResult {
    pub file_url: String,
    pub name: String,
    /// 位元組；-1 表示不知道。
    pub size: i64,
    /// -1 表示不知道。
    pub seeders: i64,
    pub leechers: i64,
    /// 顯示的搜尋引擎名稱。
    pub engine: String,
    /// 來源的代碼（`Source::id`），下載時用。
    pub source: String,
    pub site_url: String,
    pub desc_link: String,
    /// Unix 秒。
    pub pub_date: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchColumn {
    Name,
    Size,
    Seeders,
    Leechers,
    Engine,
    Published,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobFilter {
    /// 只顯示名稱包含查詢每個詞的結果（qBittorrent 預設「Torrent names only」）。
    pub names_only: bool,
    pub min_seeds: String,
    /// MiB。
    pub min_size: String,
    pub max_size: String,
}

impl Default for JobFilter {
    fn default() -> Self {
        JobFilter { names_only: true, min_seeds: String::new(), min_size: String::new(), max_size: String::new() }
    }
}

/// 篩選與排序後要顯示的結果（索引）；`sort` 的第二個是由大到小。
pub fn visible(results: &[SearchResult], pattern: &str, filter: &JobFilter, sort: (SearchColumn, bool)) -> Vec<usize> {
    let words: Vec<String> = {
        let p = pattern.trim();
        if p.len() > 2 && p.starts_with('"') && p.ends_with('"') {
            vec![p[1..p.len() - 1].to_lowercase()]
        } else {
            p.split(' ').filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
        }
    };
    let min_seeds: i64 = filter.min_seeds.trim().parse().unwrap_or(0);
    let mib = |s: &str| s.trim().parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| (v * 1024.0 * 1024.0) as i64);
    let (min_size, max_size) = (mib(&filter.min_size), mib(&filter.max_size));
    let mut list: Vec<usize> = (0..results.len())
        .filter(|&i| {
            let r = &results[i];
            let name = r.name.to_lowercase();
            (!filter.names_only || words.iter().all(|w| name.contains(w)))
                && (min_seeds <= 0 || r.seeders >= min_seeds)
                && min_size.is_none_or(|m| r.size >= m)
                && max_size.is_none_or(|m| r.size <= m)
        })
        .collect();
    let (column, descending) = sort;
    list.sort_by(|&a, &b| {
        let (x, y) = (&results[a], &results[b]);
        let order = match column {
            SearchColumn::Name => x.name.to_lowercase().cmp(&y.name.to_lowercase()),
            SearchColumn::Size => x.size.cmp(&y.size),
            SearchColumn::Seeders => x.seeders.cmp(&y.seeders),
            SearchColumn::Leechers => x.leechers.cmp(&y.leechers),
            SearchColumn::Engine => x.engine.cmp(&y.engine),
            SearchColumn::Published => x.pub_date.cmp(&y.pub_date),
        };
        if descending {
            order.reverse()
        } else {
            order
        }
    });
    list
}
