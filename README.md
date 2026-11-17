# qbt-rs

Rust + iced 的 qBittorrent 風格 BT 客戶端。介面與功能對齊 qBittorrent，引擎使用 rqbit（librqbit）的 fork。
專案規範與設計規則見 [CLAUDE.md](CLAUDE.md)。授權：GPL-3.0-or-later（見 [LICENSE](LICENSE)、[NOTICE](NOTICE)）。

## 目錄

| 路徑 | 內容 |
|---|---|
| `app/` | iced 應用程式（本專案主體） |
| `rqbit/` | git submodule：[linyisin/rqbit](https://github.com/linyisin/rqbit)（[ikatson/rqbit](https://github.com/ikatson/rqbit) 的 fork），釘在 `v9.1.0`，工作分支 `qbt-rs`。要同步上游時，在 `rqbit/` 內執行 `git remote add upstream https://github.com/ikatson/rqbit` |
| `ref/` | 參考原始碼（不納入版本控制，見下方「取得參考原始碼」） |

## 建置

需要 Rust 1.88 以上（開發時用 1.100.0，MSVC 工具鏈）與 Visual Studio Build Tools 的 C++ 工作負載。

```
git submodule update --init
cargo build
cargo test
```

## 取得參考原始碼

`ref/` 只供對照，不要修改。本專案撰寫時對照的版本：

| 來源 | 分支 | commit | 日期 |
|---|---|---|---|
| [qBittorrent](https://github.com/qbittorrent/qBittorrent) | master | `d9aae7f7a4f696274e03c735e2c5869da1ea0bf7` | 2026-11-17 |
| [libtorrent](https://github.com/arvidn/libtorrent) | RC_2_1 | `a53f32a8e65d74f1f9730e32dbed7a68c9573dc9` | 2026-11-16 |
| [rqbit](https://github.com/ikatson/rqbit) | tag v9.1.0 | `4309d38769ef93f6ee4f01a1ab147009a197fa8f` | — |

```
git clone --depth 1 https://github.com/qbittorrent/qBittorrent ref/qBittorrent
git clone --depth 1 https://github.com/arvidn/libtorrent ref/libtorrent
```

## 目前進度（2026-11-17）

里程碑定義在 CLAUDE.md。「已驗收」表示 `cargo build` 與 `cargo test` 都通過。

- [x] **里程碑 1**：目錄結構、rqbit submodule、ref clone、授權檔。
- [x] **里程碑 2**（已驗收）：`app/src/model/`（`TorrentState` 19 種、`Column` 38 欄、`TorrentFilter`、排序、狀態顯示群組）、`app/src/format.rs`。
- [ ] **里程碑 3**（進行中）
  - 已驗收：`app/src/theme.rs`（深淺主題 token、WCAG 對比度單元測試）、`app/src/ui/icons.rs`（Lucide SVG）、`app/src/backend/mod.rs`（`TorrentBackend` trait）、`app/src/backend/mock.rs`（`MockBackend`）。目前共 93 個單元測試通過。
  - **已寫但尚未接上、尚未編譯過**：`app/src/app.rs`、`app/src/ui/{root,menu_bar,toolbar,sidebar,torrent_table,widgets}.rs`。這些檔案還沒有加進模組樹（`main.rs`／`ui/mod.rs`），所以不影響目前的建置，但裡面可能有編譯錯誤。
  - 還沒寫：`ui/details.rs`（一般／Tracker／使用者／內容／速度五個分頁）、`ui/speed_graph.rs`、`ui/status_bar.rs`、`ui/dialogs.rs`；`theme.rs` 要補 `pane_grid`、`divider_background`、`tab_bar` 三個樣式函式；`main.rs` 要接上 iced 應用程式與啟動參數；`Cargo.toml` 要加 `png`（截圖用）。
  - 還沒做：實際執行畫面的檢查（深淺主題截圖、繁中字型顯示）、用 ui-ux-pro-max `--domain ux` 做無障礙檢查。
- [ ] **里程碑 4**：`LibrqbitBackend`、SQLite metadata。
- [ ] **里程碑 5**：在 rqbit fork 補功能。
- [ ] **里程碑 6**：RSS、搜尋。

### 已查證、和原始計畫不同的地方

- **表格元件**：`iced_table 0.14.0` 與 `iced_table2 0.14.2` 都會為每一列建立元件，沒有只畫可見列的機制（已讀兩者的 `src/lib.rs`）。因此 torrent 列表改為自行實作（`ui/torrent_table.rs`），只建立可見範圍內的列。
- **系統主題**：iced 0.14 內建 `iced::system::theme()` 與 `theme_changes()`，可以跟隨系統深淺色，不需要另外的 crate。
- **等寬數字**：iced 0.14 的 `Font` 沒有 OpenType feature 欄位，無法啟用 Noto Sans TC 的 tabular figures，數字欄改用 JetBrains Mono。
- **省略號**：iced 0.14 的文字元件沒有省略號功能，改用字元寬度估計來截斷（`ui/widgets.rs` 的 `ellipsize`），這是估計值，不是精確量測。
- **鍵盤焦點**：iced 0.14 只有 `text_input` 可以取得鍵盤焦點（按鈕不行）。鍵盤操作改由應用程式層處理：F6 在側欄／列表／詳細面板之間切換，有焦點的區塊與列會畫 2px 的 accent 焦點框。
