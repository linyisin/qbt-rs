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

需要 Rust 1.88 以上（開發時用 1.100.0）。

- Windows：MSVC 工具鏈與 Visual Studio Build Tools 的 C++ 工作負載。
- Linux：已在 CachyOS（Wayland、COSMIC）上建置與執行過，不需要額外的系統套件。

```
git submodule update --init
cargo build
cargo test
```

執行（目前用假資料的 `MockBackend`）：

```
cargo run -- --help
cargo run -- --mock-count 5000 --theme light
```

除錯用的啟動參數可以直接截圖檢查畫面，例如
`cargo run -- --theme dark --select 0 --tab peers --menu view --screenshot out.png`
（畫面穩定 2.5 秒後存成 PNG 並結束）。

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
- [ ] **里程碑 3**（進行中，介面已全部接上；剩下需要人工操作確認的部分）
  - 已驗收：`theme.rs`（深淺主題 token、WCAG 對比度單元測試）、`ui/icons.rs`（Lucide SVG）、`backend/`（`TorrentBackend` trait、`MockBackend`）、`app.rs`（狀態、訊息、鍵盤與選取邏輯）、`ui/` 全部元件：選單列與下拉選單、工具列、側欄、torrent 列表、詳細面板五個分頁（一般含分塊圖／Tracker／使用者／內容含優先度下拉選單／速度圖）、狀態列、對話框（新增、移除確認、單行輸入、設定、關於）。`main.rs` 已接上 iced 與啟動參數。目前共 135 個單元測試通過，`cargo build` 沒有警告。
  - 已用截圖確認（2026-11-17，Linux）：深淺兩套主題、繁體中文字型、各分頁、選單、對話框都能正確顯示。
  - 還沒確認：需要實際用滑鼠操作的部分（右鍵選單、欄寬拖曳、pane 分隔拖曳、tooltip、捲動同步）；`ui-ux-pro-max --domain ux` 的無障礙檢查（這次的工作環境沒有這個 skill，改依 CLAUDE.md §8 自行檢查）。
- [ ] **里程碑 4**：`LibrqbitBackend`、SQLite metadata。
- [ ] **里程碑 5**：在 rqbit fork 補功能。
- [ ] **里程碑 6**：RSS、搜尋。

### 已查證、和原始計畫不同的地方

- **表格元件**：`iced_table 0.14.0` 與 `iced_table2 0.14.2` 都會為每一列建立元件，沒有只畫可見列的機制（已讀兩者的 `src/lib.rs`）。因此 torrent 列表改為自行實作（`ui/torrent_table.rs`），只建立可見範圍內的列。
- **系統主題**：iced 0.14 內建 `iced::system::theme()` 與 `theme_changes()`，可以跟隨系統深淺色，不需要另外的 crate。
- **等寬數字**：iced 0.14 的 `Font` 沒有 OpenType feature 欄位，無法啟用 Noto Sans TC 的 tabular figures，數字欄改用 JetBrains Mono。
- **省略號**：iced 0.14 的文字元件沒有省略號功能，改用字元寬度估計來截斷（`ui/widgets.rs` 的 `ellipsize`），這是估計值，不是精確量測。
- **選單列**：`iced_aw 0.14.1` 的 `MenuBar` 會在每次重建介面時，把「有下拉選單的項目」的狀態樹整個重設（`menu_tree.rs` 的 `Item::diff`），根項目的文字大多數時候畫不出來（用最小範例實測確認）。改為自行實作（`ui/menu_bar.rs`）：選單內容是資料，下拉選單疊在最上層，並支援 Alt+F／E／V／T／H、方向鍵、Enter、Esc。右鍵選單仍用 `iced_aw::ContextMenu`（它的 `diff` 寫法正確，但還沒實際點過確認）。
- **對話框的 Esc**：輸入框有焦點時會吃掉 Esc（只用來取消焦點），`keyboard::listen` 收不到；對話框開著時另外用 `event::listen_with` 監聽所有 Esc，按一次就能關閉。
- **鍵盤焦點**：iced 0.14 只有 `text_input` 可以取得鍵盤焦點（按鈕不行）。鍵盤操作改由應用程式層處理：F6 在側欄／列表／詳細面板之間切換，有焦點的區塊與列會畫 2px 的 accent 焦點框。
