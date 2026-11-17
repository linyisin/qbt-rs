// qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端
// SPDX-License-Identifier: GPL-3.0-or-later

// 介面還在逐步接上；全部接完之後移除這一行。
#![allow(dead_code, unused_imports)]

mod backend;
mod format;
mod model;
mod theme;
mod ui;

fn main() {
    println!("qbt-rs {}", env!("CARGO_PKG_VERSION"));
}
