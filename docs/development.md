# 開發者說明

這份說明給要建置、修改或維護 qbt-rs 的人，內容包括：架構、建置與測試、程式碼規範、授權規則、rqbit fork 的維護，以及發佈前的檢查清單。

專案的完整規範（設計系統、狀態對照表、字級、無障礙規則、里程碑）寫在 [CLAUDE.md](../CLAUDE.md)，這裡不重複，只寫做法；兩邊衝突時以 CLAUDE.md 為準。各功能怎麼做、對照了哪些原始碼，見 [progress.md](progress.md)。

## 架構

```
┌──────────────────────────── app/（qbt-rs，GPL-3.0-or-later）────────────────────────────┐
│  iced 0.14（Elm 架構）                                                                  │
│    ui/*         畫面（view）：選單列、工具列、側欄、列表、詳細面板、對話框、狀態列     │
│    app.rs、app/ 狀態與 update：Message → 改狀態 → 對後端下 Command                     │
│    theme.rs     設計系統：元件樣式（色值與尺寸在 core/）                               │
│    web/         網頁介面的伺服器（WebUI API）與內嵌的網頁檔                            │
│                                                                                         │
│  backend/mod.rs   TorrentBackend trait（照 qBittorrent torrent.h／session.h 的子集）     │
│    ├─ mock.rs     MockBackend：假資料，介面開發、截圖、UI 測試用                         │
│    └─ engine/     LibrqbitBackend：真正的引擎                                            │
│         ├─ store.rs  App 層的 metadata（SQLite：分類、標籤、時間戳、設定）                │
│         ├─ queue.rs  佇列（誰該執行，純邏輯，不改 fork）                                  │
│         └─ rate.rs   速率平滑（libtorrent 的算法）                                        │
│  rss/、search/、geoip/、mail.rs、watch.rs …  對照 qBittorrent base/ 翻譯的引擎無關模組   │
└─────────────────────────────────────┬───────────────────────────────────────────────────┘
                                      │ path 依賴
┌──────────────────────────── core/（和網頁 web/ 共用）───────────────────────────────────┐
│  model/       與 GUI、引擎無關的資料與規則（TorrentState、Column、TorrentFilter…）       │
│  format.rs    單位與時間的顯示    palette.rs、size.rs  色值與尺寸                        │
│  web_api.rs   API 的 JSON 讀回資料模型（網頁用）                                         │
└─────────────────────────────────────┬───────────────────────────────────────────────────┘
                                      │ path 依賴
┌─────────────────────────── rqbit/（fork，Apache-2.0）──────────────────────────────────┐
│  crates/librqbit        Session、ManagedTorrent、儲存、peer 連線                          │
│  crates/librqbit-utp    μTP（從 crates.io 0.7.0 複製進來，加上 LEDBAT）                   │
│  crates/librqbit_core、dht、lsd、peer_protocol、tracker_comms …                           │
└─────────────────────────────────────────────────────────────────────────────────────────┘
```

重點：

- **一個 tokio runtime**：iced 開 `tokio` feature，librqbit 跑在同一個 runtime。`boot`／`update` 在 runtime 裡被呼叫，可以用 `Handle::current()`，但**不能** `block_on`（會 panic）；librqbit 的 async 呼叫一律 `spawn`，結果用 `Task` 送回 `Message`。
- **狀態推算**：librqbit 只有 `Initializing／Live／Paused／Error` 四種狀態，qBittorrent 的 19 種 `TorrentState` 在 `core/src/model/torrent_state.rs` 推算。
- **每秒 Tick**：後端每秒產生快照並和上次比對，只有變動的 torrent 會更新；列表只畫看得見的列（`ui/torrent_table.rs`，自行實作）。
- **結束**：一定要走後端的 `shutdown()`（內部呼叫 `Session::stop()`，等 `.bitv` 寫完）。直接 `iced::exit()` 會丟掉已驗證的進度。
- **網路**：從網路讀內容一律用 `net::read_limited`，HTTP client 一律用 `net::client`（有逾時、照 proxy 設定）。

### 要改哪個檔案

| 要改的東西 | 檔案（都在 `app/src/`） |
|---|---|
| 新的訊息或操作 | `app/message.rs`，處理在 `app.rs` 的 `update()`；內容長的放進對應主題的檔案 |
| 對話框的開啟、送出、取消 | `app/dialogs.rs`（每個對話框一個 `submit_*`） |
| 設定頁的欄位與儲存 | `app/settings_form.rs`（`SettingsForm::change`、每一組設定一個 `submit_*`） |
| 拖放 | 規則在 `app/drops.rs`；Wayland 的接收在 `drop_wayland.rs`；清單裡的拖曳用 `ui/drag_list.rs` 包住 |
| 路徑欄位的「瀏覽…」 | `app/pickers.rs`；在畫面上用 `ui/dialogs.rs` 的 `browse()` 包住輸入框 |
| 儲存路徑怎麼決定（分類、自動管理） | `backend/category_paths.rs`（只算路徑）；搬檔在 `backend/engine/moves.rs` |
| 快捷鍵與鍵盤選單／列表選取 | `app/keys.rs`／`app/selection.rs` |
| 視窗、通知區域、鎖定、結束 | `app/desktop.rs` |
| 每秒取資料、側欄數量、排序 | `app/data.rs` |
| 引擎每秒的輪詢（一個步驟一個函式） | `backend/engine/refresh.rs` |
| 引擎的指令（一個指令一個函式） | `backend/engine/commands.rs`；設定類的在 `settings.rs` |
| 新增 torrent／啟動 session／錯誤說明 | `backend/engine/add.rs`／`session.rs`／`errors.rs` |
| librqbit 的狀態轉成列表的一列 | `backend/engine/snapshot.rs` |
| 各平台寫法不同的小事（快捷鍵文字、範例路徑、開啟網址、主控台） | `platform.rs` |
| 搜尋：Torznab／JSON 設定檔／來源清單與同時搜尋 | `search/torznab.rs`／`definition.rs`／`mod.rs` |
| 網頁介面的 API 與伺服器（見 [web-api.md](web-api.md)） | `web/` |
| 網頁本身（Leptos，WebAssembly） | 專案根目錄的 `web/`，見下方「網頁介面」 |
| 欄位、排序、篩選、單位、色值、尺寸 | `core/src/`：桌面與網頁共用，改了兩邊都會變 |
| 安裝與移除 | `install/{linux,macos,windows}.rs` |
| 只執行一份（socket、具名管道）／macOS 從 Finder 開檔與 ⌘Q | `instance.rs`／`macos_events.rs` |

測試在 `app/tests/` 與 `backend/engine/tests/`，依主題分檔。

### 目錄

| 路徑 | 內容 |
|---|---|
| `app/` | qbt-rs 本體（套件名稱 `qbt-rs`） |
| `core/` | 桌面與網頁共用的資料模型、顯示格式、色值與尺寸 |
| `web/` | 網頁介面（Leptos）；`web/dist/` 是產生的，不納入版本控制 |
| `tools/build-web/` | 把 `web/` 編譯、打包成 `web/dist/` |
| `app/assets/` | 內嵌的字型、Lucide 圖示（各自附授權），內建的搜尋來源設定檔 |
| `rqbit/` | git submodule：[linyisin/rqbit](https://github.com/linyisin/rqbit) 的 `qbt-rs` 分支 |
| `ref/` | 參考原始碼（不納入版本控制，不要修改），見下方「參考原始碼」 |
| `tools/third-party-licenses/` | 產生 `THIRD_PARTY_LICENSES.md` 的工具 |
| `tools/lt-interop/` | 和 libtorrent 互傳的相容性測試（Python，手動執行） |
| `tools/engine-bench/` | 和 libtorrent 比較引擎、和 qBittorrent 比較整個程式的速度、CPU 與記憶體（手動執行） |
| `vendor/iced_tiny_skia/` | iced 用 CPU 繪圖的部分（MIT），改成只重畫有變的地方；`Cargo.toml` 的 `[patch.crates-io]` 指到這裡 |
| `vendor/winit/` | 視窗系統（Apache-2.0），改成可以把連結與文字拖進視窗，也是用 `[patch.crates-io]`；改了什麼寫在 `src/platform_impl/linux/x11/dnd.rs` 開頭。測試：`cargo test --manifest-path vendor/winit/Cargo.toml --target-dir target/winit --lib -- dnd drop_handler window_delegate` |
| `packaging/` | 各平台安裝用的檔案（.desktop、Info.plist、.ico、install.cmd）與 CI 用的實際執行測試（`smoke-test.*`） |
| `docs/` | 使用說明、開發紀錄、手動檢查清單、截圖 |

外層是 Cargo workspace；平常的 `cargo build`、`cargo test` 不含 `web` 與 `tools/build-web`（`default-members`）。`rqbit` 和 `ref` 被 `exclude`：rqbit 本身是另一個 workspace，不要把它併進來。建置輸出在專案根目錄的 `target/`。

## 建置

需求：

- Rust 1.95 以上（開發時用 1.101.0）。`rust-version` 寫在 `app/Cargo.toml`，由 CI 的 MSRV job 檢查。
- Linux：已在 CachyOS（Wayland、COSMIC）上建置與執行，不需要額外的系統套件。通知區域圖示走 D-Bus（ksni），不需要 GTK。
- Windows：MSVC 工具鏈與 Visual Studio Build Tools 的 C++ 工作負載（含 Windows SDK，圖示要用它的 `rc.exe`）。不用裝 NASM（`.cargo/config.toml`）。
- macOS：Xcode Command Line Tools。

```sh
git clone --recurse-submodules https://github.com/linyisin/qbt-rs
cd qbt-rs
cargo build            # debug
cargo build --release  # 實際使用請用 release，debug 版的雜湊與網路處理慢很多
```

已經 clone 但沒有 submodule 時：`git submodule update --init`。

`target/` 會隨著換版本越來越大，想清空時執行 `cargo clean`（在 `rqbit/` 裡也要執行一次）。

### 網頁介面

平常的建置不含網頁，打開網址只會看到一行說明。要包含網頁（發佈版都有）：

```sh
rustup target add wasm32-unknown-unknown   # 只要一次
cargo run -p build-web                     # 產生 web/dist，不需要 npm、trunk 或 wasm-bindgen
cargo run -p qbt-rs --features web-page -- --seed 1 --webui 8080
```

- 改了 `web/` 或 `core/` 之後要重新執行後兩行。
- 檢查：`cargo clippy -p qbt-web -p build-web --all-targets -- -D warnings`（網頁也能在一般的目標上編譯，只是不能執行）。
- 網頁只用 `web_api::Mirror` 裡的資料。欄位的顯示、排序、篩選都用 `core` 的，不要另外寫一份；`the_page_shows_what_the_desktop_shows` 檢查兩邊顯示的一樣。
- 伺服器的 CSP 不允許寫在 HTML 裡的程式，也不能從別的網站載入東西。
- 中文字型用瀏覽器的：思源黑體一個字重就要 5.7 MB，不適合每個瀏覽器都下載。

### 參考原始碼

`ref/` 只供對照，不要修改，也不要提交。撰寫時對照的版本：

| 來源 | 分支 | commit | 日期 |
|---|---|---|---|
| [qBittorrent](https://github.com/qbittorrent/qBittorrent) | master | `d9aae7f7a4f696274e03c735e2c5869da1ea0bf7` | 2026-11-17 |
| [libtorrent](https://github.com/arvidn/libtorrent) | RC_2_1 | `a53f32a8e65d74f1f9730e32dbed7a68c9573dc9` | 2026-11-16 |
| [rqbit](https://github.com/ikatson/rqbit) | tag v9.1.0 | `4309d38769ef93f6ee4f01a1ab147009a197fa8f` | — |

```sh
git clone --depth 1 https://github.com/qbittorrent/qBittorrent ref/qBittorrent
git clone --depth 1 https://github.com/arvidn/libtorrent ref/libtorrent
```

## 測試

每一個步驟都要 `cargo build` 與 `cargo test` 通過才算完成。

```sh
# qbt-rs（在專案根目錄）
cargo build
cargo test
cargo clippy --all-targets
cargo fmt --all --check

# rqbit fork（rqbit-desktop 需要 Tauri 與 npm，不在測試範圍）
cd rqbit
cargo test --workspace --exclude rqbit-desktop
cargo clippy --workspace --exclude rqbit-desktop --all-targets
cargo fmt --all --check
```

- 測試不連網路、不碰真正的家目錄與資料夾：引擎整合測試用暫存資料夾、本機的假 tracker／HTTP／SMTP 伺服器；安裝測試裝到暫存資料夾。
- 下載完成後的動作（睡眠、關機等）在測試時只記錄，**不會真的執行**（`cfg(test)`）。
- 連網測試預設略過（`#[ignore]`），要另外指定：

  | 指令 | 內容 |
  |---|---|
  | `QBT_ONLINE_TORRENT=<.torrent> cargo test --release online_public_torrent -- --ignored --nocapture` | 從真的 swarm 下載一段（UPnP 關閉） |
  | `cargo test online_feeds -- --ignored` | 真的 RSS／Atom feed |
  | `cargo test online_search -- --ignored --nocapture` | 用內建的 Internet Archive 搜尋並下載一個 .torrent |
  | `QBT_GEOIP_GZ=<.mmdb.gz> cargo test --release real_dbip -- --ignored` | 真的 DB-IP 資料庫 |

- **平台**：CI 在 Ubuntu、Windows、macOS 上都跑 clippy 與測試，再用 `packaging/{windows,macos}/smoke-test.*` 實際安裝、開視窗、從系統開啟 torrent、結束、移除。截圖在 Actions 頁面的 `smoke-test-*` 附件。
  - 測試裡需要完整路徑時用 `crate::platform::abs("/資料/影片")`：`/資料` 在 Windows 上不是完整路徑。
  - 只有一個平台用得到的程式碼，盡量把規則寫成每個平台都會編譯的純函式再測（例如 `install/windows.rs` 的 `registry_values`、fork 的 `windows_file_name`），呼叫系統 API 的部分越薄越好。
- **量測大量 torrent 的成本**：`cargo test --release many_torrents -- --ignored --nocapture`（1000 個 torrent 的加入、每秒輪詢、記憶體、CPU、重新啟動；不連網路）。介面每秒更新的成本：`cargo test --release tick_cost -- --ignored --nocapture`（5000 個 torrent）。

- **和 libtorrent 互傳**：見 [tools/lt-interop/README.md](../tools/lt-interop/README.md)。改到 fork 的儲存、v2、piece 處理時要跑。
- **和 libtorrent 比較效能**：見 [tools/engine-bench/README.md](../tools/engine-bench/README.md)。改到 fork 的傳輸、儲存、檢查時，之前與之後各跑一次，有退步就不合併。
- **和 qBittorrent 比較整個程式**：改到啟動、列表、輪詢或繪圖時，用同一個工具的 `--app`（同一份說明）。
- **需要人工操作的部分**（右鍵選單、拖曳、tooltip、真的網路）：見 [manual-checks.md](manual-checks.md)。

### 截圖與除錯用的啟動參數

iced 沒有 UI 自動化，介面改動用截圖確認。截圖**一律用假資料**（`--seed` 或 `--backend mock`），不要用真正的引擎與自己的資料夾：

```sh
cargo run -- --seed 7 --theme dark --select 0 --tab peers --menu view --screenshot out.png
```

| 參數 | 說明 |
|---|---|
| `--backend mock`、`--mock-count <n>`、`--seed <n>` | 用假資料（固定的亂數種子，每次畫面一樣）；mock 模式不讀也不存 `ui.json` |
| `--theme <system\|light\|dark>`、`--size <寬x高>` | 主題、視窗大小 |
| `--select <列>`、`--tab <分頁>` | 選取第幾列、詳細面板的分頁 |
| `--menu <選單>` | 開啟選單或右鍵選單（`file`、`torrent`、`category`、`tag`、`peers`、`trackers`、`columns`…） |
| `--page <transfers\|search\|rss\|log>` | 主視窗的分頁 |
| `--dialog <對話框>`、`--settings-page <頁>` | 開啟對話框（`settings`、`about`、`creator`…）與設定頁 |
| `--screenshot <路徑>` | 畫面穩定 2.5 秒後存成 PNG 並結束 |

完整清單見 `cargo run -- --help`。

## 程式碼規範

- **格式**：`cargo fmt`。qbt-rs 用 `app/rustfmt.toml`（`max_width = 120`），`tools/` 用同樣設定的 `tools/rustfmt.toml`；fork 用 rustfmt 預設值，維持上游的風格。不要在專案根目錄放 `rustfmt.toml`，rustfmt 會往上層找設定，fork 的檔案也會被套用。
- **lint**：`cargo clippy --all-targets` 不能有警告。
- **語言**：註解、介面文字、錯誤訊息一律用繁體中文。fork 裡的註解用英文，跟上游一致。
- **錯誤訊息**：寫「發生什麼事＋怎麼處理」，例如「找不到下載資料夾，請在設定中重新選擇路徑」，不要直接顯示錯誤代碼或 Rust 的錯誤字串（`BackendError::new(what, how)`）。
- **介面**：色值、字級、尺寸全部放在 `app/src/theme.rs`，元件裡不寫死。狀態一律「顏色＋圖示＋文字」三者都有。圖示只用 Lucide（`app/src/ui/icons.rs`），不用 emoji。深淺兩套主題的對比度由 `theme.rs` 的單元測試檢查。
- **對照 qBittorrent**：行為、預設值、快捷鍵以 qBittorrent 原始碼為準；不同的地方要在程式註解與 progress.md 寫明理由。
- **測試**：新功能要有測試；修 bug 要有能重現問題的回歸測試（拿掉修正時會失敗）。

## 授權與檔頭

qbt-rs 是 GPL-3.0-or-later。新增或修改檔案時照下面的規則加檔頭：

| 情況 | 檔頭 |
|---|---|
| qbt-rs 自己寫的檔案 | `// qbt-rs — <這個檔案做什麼>` 加 `// SPDX-License-Identifier: GPL-3.0-or-later` |
| 參考 qBittorrent 原始碼改寫 | 保留原檔的版權聲明（`Copyright (C) <年> <作者>`），並註明對照的原始檔 |
| 參考 libtorrent 的實作 | 保留 libtorrent 原檔的版權聲明，並指向 `rqbit/LICENSE-libtorrent`（BSD 3-Clause 全文） |
| 修改 fork（rqbit）的檔案 | 檔頭加上 Apache-2.0 第 4(b) 條要求的修改說明（見下方） |
| 在 fork 新增檔案 | `// Added by qbt-rs (https://github.com/linyisin/qbt-rs), <日期>: <內容>` |

fork 的修改說明格式：

```rust
// Modified by qbt-rs (https://github.com/linyisin/qbt-rs), <日期>: <改了什麼>.
// Licensed under Apache-2.0 like the rest of rqbit; this notice satisfies section 4(b).
```

`Cargo.toml` 之類的檔案用 `#` 寫同樣的內容。同一個檔案之後再改，在既有的說明下面補一行日期與內容。

### 第三方授權文件

`THIRD_PARTY_LICENSES.md` 收錄編進執行檔的每個 Rust 套件（所有平台，不含開發用的相依）與內嵌資源的授權全文，由工具產生，不要手動修改：

```sh
cargo run -p third-party-licenses             # 重新產生
cargo run -p third-party-licenses -- --check  # 檢查是不是最新的（不是就結束碼 1）
```

**改了 `Cargo.lock`（新增、升級相依）之後要重新產生**。工具會：

1. 收集每個套件附的 LICENSE／COPYING／NOTICE 等檔案；
2. 套件沒附的話，path 相依往上層找，再找同一個 repository 的其他套件；
3. 還是沒有的話，附上 Cargo.toml 標示的授權的標準全文（`tools/third-party-licenses/templates/`），版權人用 Cargo.toml 的 `authors`；
4. 連標準全文都沒有的授權，會列在「沒有找到授權檔」。出現這一節時要人工處理，可以在 `templates/` 補上那種授權的全文，或找出套件的授權檔。

新增相依時也要確認授權和 GPL-3.0 相容（MIT、Apache-2.0、BSD、ISC、Zlib、MPL-2.0 等都可以；GPL-2.0-only、SSPL、專有授權不行）。內嵌新的字型、圖示等資源時，把授權檔放在資源旁邊，加進工具的 `ASSETS`，並更新 `NOTICE`。

## rqbit fork 的維護

- fork 在 [linyisin/rqbit](https://github.com/linyisin/rqbit) 的 `qbt-rs` 分支，已合併上游 main 到 `f23bacdd`（v9.1.0 之後 5 個 commit）；`crates/librqbit-utp` 另外挑了 librqbit-utp 的 `1776dba3`。先提交、推送 fork，再在外層提交 submodule 的新 commit。
- 同步上游：

  ```sh
  cd rqbit
  git remote add upstream https://github.com/ikatson/rqbit   # 第一次
  git fetch upstream
  git merge <上游的 tag>                                     # 在 qbt-rs 分支上
  ```

- 同步後一定要確認這些修改還在（都有測試，測試沒過就是被蓋掉了）：
  - **沒有卡住的傳入連線、續傳資料的檢查、取消請求等**：2026-12-29 引擎檢查的修正，測試在 `tests/e2e_regressions.rs`。
  - **librqbit-utp**：`crates/librqbit-utp` 是從 crates.io 0.7.0 複製進來的，workspace 依賴是 path，加上了 LEDBAT 並設成預設。不要被 crates.io 的版本蓋掉。
  - **沒選的檔案不建立**：`storage/filesystem/part_file.rs` 照 libtorrent 把邊界 piece 裡屬於沒選檔案的資料存進 `.<info hash>.parts`。新的 storage／middleware 要轉發 `TorrentStorage::set_file_wanted()`，而且要在第一次讀取前呼叫；不要被上游「init 時建立所有檔案」的寫法蓋掉。
- API 地雷：`SessionOptions::default()` 的 `listen` 是 `None`（會關掉外來連線與做種），一定要自己設定；v8 到 v9 的 API 有重新整理過，不要照抄 v8 時代的範例。
- 其他 fork 補上的功能（強制重新檢查、檔案優先度、搬移儲存位置、tracker 狀態／scrape、MSE/PE、web seed、BT v2、PeX 開關、匿名模式…）見 progress.md 的「里程碑 5」。

## 發佈前的檢查清單

1. 兩邊的 build、test、clippy、fmt 都通過（見上方「測試」）。
2. `cargo run -p third-party-licenses -- --check` 通過。
3. 改到 fork 的儲存或協定時，跑一次 lt-interop 與 engine-bench。
4. 照 [manual-checks.md](manual-checks.md) 做一遍會影響到的部分。
5. 介面有改動時，用截圖確認深淺兩套主題。
6. 版本號在 `app/Cargo.toml`。發佈說明寫在 `docs/releases/v<版本>.md`。
7. **散布執行檔時的授權義務**：
   - 附上 `LICENSE`、`NOTICE`、`THIRD_PARTY_LICENSES.md`（`--install` 會裝到 `~/.local/share/doc/qbt-rs/`；打包成其他格式時要自己放進去）。
   - GPL-3.0 第 6 條：要讓收到執行檔的人取得**對應的完整原始碼**，包括 rqbit fork 那個 commit 的原始碼。最簡單的作法是讓 GitHub 上的 qbt-rs 與 linyisin/rqbit 都公開，並在發佈頁面寫明對應的 commit 或 tag；repo 不公開的話，要另外隨執行檔提供原始碼，或附上提供原始碼的書面承諾。
   - 「關於」對話框要繼續標示 DB-IP 的出處（CC BY 4.0）。

### 發佈流程

```sh
# 版本號改好、docs/releases/v0.5.0.md 寫好、合併進 main 之後
git switch main && git pull
git tag -a v0.5.0 -m "qbt-rs 0.5.0"
git push origin v0.5.0
```

push tag 之後，`.github/workflows/release.yml` 會確認版本號與 tag 一致、授權文件是最新的，在三個平台上測試、建置並打包（Linux 在 Ubuntu 22.04 上建置；macOS 是 Intel 與 Apple 晶片合一的 .dmg），再打包含 rqbit submodule 的完整原始碼，最後建立 GitHub Release 並附上 `SHA256SUMS`。GitHub 自動附的「Source code」壓縮檔不含 submodule，所以另外附上完整原始碼，履行 GPL-3.0 第 6 條。在 Actions 頁面手動執行同一個 workflow 只會打包、不會發佈，可以先下載來試。

Windows 與 macOS 的執行檔沒有數位簽章（需要付費的憑證），使用者第一次開啟時會看到警告，步驟寫在 [usage.md](usage.md#安裝)。

## CI

`.github/workflows/ci.yml` 在每次 push 到 `main` 與每個 PR 時執行：

- qbt-rs 的 fmt、clippy（`-D warnings`）、test、授權文件檢查；
- 產生網頁，並測試包含網頁的建置（Linux）；
- 用 `app/Cargo.toml` 的 `rust-version` 跑 `cargo check`，確認最低版本的宣告是真的；
- rqbit fork 的 fmt、clippy、test。

## 提交與 PR

- 一個功能一個分支（`milestone-<n>-<名稱>`），PR 進 `main`。
- 提交訊息用 Conventional Commits 的前綴（`feat:`、`fix:`、`docs:`…）。
- 不要提交 `ref/`、`target/`、密碼或金鑰。
