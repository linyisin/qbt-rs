# 專案：qbt-rs — Rust + iced 的 qBittorrent 風格 BT 客戶端

## 回覆規則
- 一律用繁體中文回覆，禁用簡體中文。
- 回答要有依據（原始碼、規格、文件）；沒有依據的部分要明講是推測，推測要合乎邏輯。
- 每完成一個步驟都要 `cargo build` 和 `cargo test` 通過才算完成。

## 目標
做一個介面與功能對齊 qBittorrent 的原生桌面 BT 客戶端：
- GUI：iced 0.14（Elm 架構）
- 引擎：自己 fork 的 librqbit（rqbit），並逐步補上 qBittorrent / libtorrent 有、librqbit 沒有的功能
- 授權：GPL-3.0-or-later

## 目錄結構
```
qbt-rs/
├── CLAUDE.md
├── app/                 # iced 應用程式（本專案主體）
├── core/                # 桌面與網頁共用的資料模型、顯示格式、色值與尺寸
├── web/                 # 網頁介面（Leptos → WebAssembly）
├── rqbit/               # git submodule：我的 rqbit fork（保留 upstream remote）
└── ref/                 # 參考原始碼，淺層 clone，加進 .gitignore，不要修改
    ├── qBittorrent/     # https://github.com/qbittorrent/qBittorrent
    └── libtorrent/      # https://github.com/arvidn/libtorrent
```
- app 用 path 依賴指向 `../rqbit/crates/librqbit`。
- rqbit 本身是一個 Cargo workspace，不要把它納入外層 workspace（若外層有 workspace，要 `exclude` 掉 `rqbit` 和 `ref`）。

## 三份藍圖與授權
| 來源 | 授權 | 用途 |
|---|---|---|
| qBittorrent | 原始碼 GPLv2+（含 OpenSSL 例外） | 介面與應用層行為的規格 |
| libtorrent | BSD 類 | 引擎缺少功能的參考實作 |
| librqbit | Apache-2.0 | 引擎骨架（fork） |

- 參考 qBittorrent 改寫的檔案，檔頭要保留原作者版權聲明。
- 修改 rqbit 的檔案，要加上修改說明（Apache-2.0 第 4 條）。
- 參考 libtorrent 的實作，要保留它的版權聲明。

## qBittorrent 原始碼重點（2026-11-17 版）
- GUI 透過兩個抽象介面存取引擎：`src/base/bittorrent/torrent.h`（128 個純虛擬方法，GUI 用到 110 個）、`session.h`（321 個）。Rust 這邊的 `TorrentBackend` trait 就照這兩個介面的子集定義。
- 狀態：`torrent.h` 的 `enum class TorrentState`（19 種）。
- 列表欄位：`src/gui/transferlistmodel.h` 的 `enum Column`（38 欄）。
- 側欄篩選邏輯：`src/base/torrentfilter.{h,cpp}`。
- 介面版面：`src/gui/**/*.ui`（Qt Designer XML，共 37 個）。
- 可以對照翻譯的引擎無關模組：`base/rss`、`base/search`、`base/net`、`base/utils`。
- `base/bittorrent` 跟 libtorrent 綁很深（1,275 處 `lt::`），不能直接翻，要對著 librqbit 重寫。
- 搜尋外掛 `src/searchengine/nova3` 是 Python：不使用（2026-12-29 決定，程式不依賴 Python）。搜尋來源用 Rust 寫在 `app/src/search/`：Torznab 與 JSON 設定檔。

## librqbit 9 現況（2026-11-03 原始碼查證）
- 有：DHT、PEX、LSD（BEP 14）、UDP tracker、私有 torrent、IPv6、IP 黑名單（`blocklist_url`）、uTP（實驗性，壅塞控制用 CUBIC 而非 LEDBAT）、UPnP、SOCKS、全域限速（`Limits::set_upload_bps` / `set_download_bps`）。
- 狀態只有 `TorrentStatsState::{Initializing, Live, Paused, Error}`，qBittorrent 的 19 種要在 App 層推算。
- `PeerStats` 只有 counters、state、conn_kind、client_name，沒有每個 peer 的進度。
- 檔案只有 `included: bool`，沒有優先度。
- Tracker 只存 URL，沒有狀態；scrape 沒實作。（fork 已補上狀態、scrape 與分層：`TrackerStatuses`、`TrackerList`。）
- 沒有：加密連線（MSE/PE）、純 BT v2（只處理 hybrid 的 v1 相容層）、web seed、佇列、強制重新檢查、搬移儲存位置、超級做種、NAT-PMP、Fast extension。
- 公開路徑：`librqbit::{TorrentStats, TorrentStatsState}`；`LiveStats.download_speed.mbps`。

## 地雷
- `SessionOptions::default()` 的 `listen` 是 `None`：會關掉外來連線和做種，一定要自己設定。
- v8 到 v9 的 API 有重新整理過，不要照抄 v8 時代的範例。
- librqbit 是 tokio async，iced 要開 `tokio` feature，讓兩邊共用同一個 runtime。
- iced 對版本很敏感；附加的元件套件要跟 iced 0.14 對齊（目前都自己做，沒有用）。
- 大量 torrent 時，每秒的 Tick 只更新有變動的資料，列表只畫看得見的列。
- 新增 torrent 的編號由 persistence store 配發（上游 582a0d9c；fork 原本自己的修法已經拿掉，2026-12-29）。qbt-rs 的 `concurrent_adds_get_distinct_ids` 是回歸測試。
- fork 的 `tokio::select!`：`Some(Ok(x)) = futs.next()` 這種寫法在結果是 `Err` 時會停用該分支，其他還沒完成的 future 就沒人處理（傳入連線曾因此卡住，session 也無法釋放）；一律先收下結果再判斷。
- fork 把 `librqbit-utp 0.7.0` 複製到 `rqbit/crates/librqbit-utp`（workspace 依賴改成 path），加上 LEDBAT 並設成預設（2026-12-26）；同步上游時不要被 crates.io 版本蓋掉。
- iced 0.14 在 tokio runtime 裡呼叫 `boot`／`update`：可以用 `Handle::current()` 取得 runtime，但不能在裡面 `block_on`（會 panic），librqbit 的 async 呼叫一律 `spawn`。
- 結束程式一定要走後端的 `shutdown()`（內部呼叫 `Session::stop()` 並等 `.bitv` 寫完）：直接 `iced::exit()` 會丟掉每個 torrent 最多 16 MiB 的已驗證進度，佇列也可能在關閉途中把 torrent 重新開始（2026-12-28 修正）。關機／睡眠前用 `flush()`。
- 執行外部程式並讀 stdout 時，stderr 要同時讀（或導到 null）：管線滿了對方會停住。外部程式一律要有時間限制。
- 內嵌字型用 `main.rs` 的 `load_fonts()`，不要用 iced 的 `.font()`（會把 11 MiB 複製到記憶體）。
- 三個平台都要能用（2026-12-29 決定）：執行外部程式要加 `.no_console()`（Windows 才不會跳出黑色視窗）；範例路徑用 `platform::example_path()`、快捷鍵文字用 `platform::shortcuts()`；測試裡的完整路徑用 `platform::abs()`。
- winit 0.30 在 Windows 上，視窗都關掉之後要求結束會卡住（等一個不會來的訊息）；結束一律走 `App::exit()` → `exit_now()`，由它叫醒事件迴圈。升級 winit／iced 時再確認還需不需要。
- 種子裡的名稱要變成路徑時，一律經過 fork 的 `FileIteratorName::to_pathbuf()` 或 `os_file_name()`：Windows 上 `D:x` 接到資料夾後面會變成別的磁碟。
- 從網路讀內容一律用 `net::read_limited`，不要用 reqwest 的 `bytes()`／`text()`：沒有 Content-Length 的 chunked 回應可以無限送；HTTP client 一律用 `net::client`（有逾時、照 proxy 設定），不要用 `reqwest::get`。
- 下載的資料經過 fork 的 `piece_writer.rs`：每個區塊直接從 socket 收進自己的緩衝區（`chunk_to_receive`），不管順序；湊滿 1 MiB 或 piece 完成時，由另一個執行緒算雜湊並一次寫入，不讀回來檢查（2026-12-31）。被別的 peer 接手的 piece 會換一個新的 `PieceWriter`，舊的不可以再寫。`.bitv` 故意不 `fsync`（資料沒有 `fsync`，只同步進度檔在斷電後會記錯）；同步上游時兩者都不要被蓋掉。
- fork 的 peer 連線（2026-12-31）：socket 一律開 `TCP_NODELAY`，所以要送的訊息要先湊在一起再寫（`peer_connection.rs` 的 `MAX_WRITE`），不要一個訊息寫一次；加密的串流會留著還沒送出的資料，寫完一定要 `flush()`。同一個檔案同時只讓一個執行緒寫（`OpenedFile::one_writer()`），Linux 上搶寫的執行緒會空轉。
- 閒置的 torrent 不可以有定時醒來的工作或預先配置的通道（2026-12-31，5000 個 torrent 時是主要的 CPU 與記憶體）。fork 裡會改變 `ManagedTorrent::activity()` 的地方都要標記（`torrent_marks.rs`：狀態走 `locked_mut()`、peer 走 `live_peers_changed()`、tracker 走 `TrackerStatuses`），否則介面最多晚 30 秒才更新；`e2e_changed_torrents` 是回歸測試。
- App 後端改了 torrent 的資料要經過 `State::save_meta()`、設定要經過 `State::persist()`，下次輪詢才會重讀；詳細面板顯示中的 torrent 由 `watch()` 保持每秒重讀。只寫資料庫、不影響顯示的用 `State::write()`。
- `vendor/iced_tiny_skia` 是改過的 iced CPU 繪圖（`[patch.crates-io]`），升級 iced 時要一起換成新版並重新套用修改（每個檔案開頭有說明）。Linux 預設用它；改介面或繪圖之後跑 `engine-bench --app`，它會檢查殘影。
- 新的按鈕、核取方塊、下拉選單要用 `ui/widgets.rs`、`ui/dialogs.rs` 的共用元件，或包上 `focusable()`（`ui/focusable.rs`），不然鍵盤到不了；一排相關的用 `group()` 包起來。不要用 iced 的 `focus_next`／`focus_previous`（會走到對話框後面）。給 `iced_aw::ContextMenu` 的選單要包上 `quiet()`，不然選單開著時按 Tab 會當掉。螢幕閱讀器的內容也從這些元件來：清單的列、選單項目用 `described()`，前面沒有欄位名稱的輸入框用 `named()`；AccessKit 只能在主執行緒使用（`a11y.rs`）。`App::update` 由 `App::on_message` 呼叫，對話框開關時靠它移動焦點（2027-01-01）。
- 網頁（`web/`，Leptos，2027-01-02）：和桌面共用 `core/`（`model/`、`format.rs`、`palette.rs`、`size.rs`），app 裡的 `crate::model`、`crate::format` 就是它；`core` 不能依賴 iced、引擎或作業系統。色碼與字級改 `core/src/palette.rs`、`size.rs`，欄位的顯示與排序改 `core/src/model/column.rs`，不要在網頁另外寫一份。改了之後跑 `cargo run -p build-web`，再用 `--features web-page` 建置。
- 網頁介面的伺服器（`app/src/web/`，2027-01-01）：和桌面共用後端，但只能用 `peek()` 讀，不能用 `poll()`（會取走桌面要顯示的錯誤）。所有要求先過 `guard.rs` 再讀內容；新的功能加在 `api/mod.rs` 的 `ACTIONS`，會改變東西的用 `write()`（只接受 POST）。RSS 與搜尋的資料在 `App`：用 `call.on_desktop()`（`web/desktop.rs`），不要另外存一份。「執行外部程式」的設定不能從網頁改；新的設定有密碼時照 `set_mail()`，不給出來，換伺服器就清掉。
- 列表的列（`ui/torrent_table.rs` 的 `table_row`）只能用 `Shared`、`TorrentSnapshot`、`Look` 裡的資料：這些沒變時會沿用上次的結果。畫面上要逐秒更新的新東西要加進 `app/ticks.rs` 的 `needs_every_second()`。
- 對手有上傳限速時，資料是一陣一陣來的（libtorrent 一秒兩次）。跟速度有關的規則（搶 piece 的 `is_worth_stealing`、`RequestWindow`）不能把短暫的停頓當成慢；改了要跑 engine-bench 的「下載-3限速」「下載-50」「硬碟-下載」。
- 會搬使用者檔案的改動，先在 `backend/engine/tests/auto_management.rs` 寫清楚「會搬／不會搬」再實作。重新啟動不搬任何檔案；手動管理的 torrent 只有使用者指定位置、或下載完成要離開未完成的資料夾時才搬。
- tracker 清單一律用 fork 的 `TrackerList`（順序與層級，BEP 12），文字用 `backend/trackers.rs` 轉換（空行分隔層級）；不要改回 `HashSet<Url>`。誰該宣告由 `tracker_comms/src/tracker_tiers.rs` 的 `plan()` 決定，改規則先改它的測試表（2026-12-29）。
- `--seed`／`--backend mock` 不能和 `--data-dir`、`--no-dht` 等引擎選項一起用（程式會拒絕）：以前後面的選項會默默換回真的引擎，截圖時就連上網路、請路由器開連接埠（2026-12-29）。
- `vendor/winit` 是改過的 winit（可以拖進連結與文字），升級 winit 時要重新套用（修改的檔案開頭都有說明）。
- Wayland 的拖放（`app/src/drop_wayland.rs`）借用 winit 的連線：一定要在 `iced::exit()` 之前 `drop_wayland::stop()`，不然會用到已經關閉的連線；桌面還沒同意動作（`wl_data_offer.action`）就送 `finish` 是違反協定，整個連線會被關掉（2026-12-31）。
- `ui/root.rs` 最外層固定用 `Stack`：外層的元件種類一變，iced 會丟掉底下所有元件的狀態（捲動位置、按著的列）。
- fork 的 μTP（`librqbit-utp`，2027-01-02）：已經送出去的封包，編號和內容不可以再改（對方可能收到了，只是確認遺失），試探大小失敗也要原樣重送；只有試探的封包可以禁止分片；`flush()` 不等對方確認。改了要跑 engine-bench 的「μTP」情境；同步上游時不要被蓋掉。
- 要保存的檔案不要用 `tokio::fs::File`：`sync_all()` 會吞掉前一次 `write_all()` 的錯誤（磁碟滿時空檔會蓋掉好的），而且中途取消時最後一步還會在別的執行緒執行。用 `spawn_blocking` 加 `std::fs` 一次做完：寫自己的暫存檔 → `sync_all` → 改名（fork 的 `session_persistence/json.rs`，2027-01-02；同步上游時不要被蓋掉）。
- 不要新增定期寫入硬碟的東西；真的需要時，沒有變動就不寫，間隔以分鐘計。
- 沒選的檔案不建立：fork 的 `FilesystemStorage` 照 libtorrent 把邊界 piece 裡屬於沒選檔案的資料存進 `<下載資料夾>/.<info hash>.parts`（`storage/filesystem/part_file.rs`，格式同 libtorrent），選回來時搬進檔案；`TorrentStorage::set_file_wanted()` 要在第一次讀取前呼叫。新的 storage／middleware 要轉發 `set_file_wanted` 與 `will_read`；同步上游時不要被「init 時建立所有檔案」蓋掉（2026-12-29）。

## iced 版面對應
選單列 `ui/menu_bar.rs`／側欄篩選／torrent 列表（iced_table 或 iced_table2）＋右鍵 `ui/context_area.rs`／詳細面板 `iced_aw::Tabs`（一般、Tracker、使用者、內容、速度）／上下分隔 `pane_grid`／速度圖 `canvas`／狀態列。

## UI/UX 設計：使用 ui-ux-pro-max skill
凡是改到介面外觀或互動的工作（配色、字體、間距、狀態顏色、圖示、深淺色主題、無障礙、速度圖），都要先用 ui-ux-pro-max skill 查詢，再寫 iced 程式碼。

使用規則：
- 版面結構以 qBittorrent 為準（側欄＋表格＋詳細分頁＋狀態列）；skill 只負責視覺與 UX 細節，不能改掉這個結構。
- 這個 skill 的 22 個 stack 裡沒有 iced／Rust，**不要用 `--stack`**，也不要套用任何 Web 框架的寫法。要參考桌面平台的慣例時，最接近的是 `avalonia`、`wpf`、`winui`，只取概念。
- 本專案是**桌面、滑鼠鍵盤操作、資訊密度高**的工具。skill 裡偏向手機或網頁的規則（觸控目標 44px、mobile-first 斷點、viewport meta、landing page 區塊）一律不適用。
- `--design-system` 只取 STYLE（Data-Dense Dashboard）、COLORS、TYPOGRAPHY；PATTERN 欄位常會給出 landing page 結構，忽略它。
- 查到的顏色和字級放在 `core/src/palette.rs`、`size.rs`，轉成 iced 的 style 函式集中放在 `app/src/theme.rs`，元件裡不要直接寫死色碼。
- 每次做完介面改動，都要用 `--domain ux` 查無障礙相關規則做檢查（對比 4.5:1、鍵盤操作、可見的焦點框、不只靠顏色傳達狀態）。
- 中文字型要確認 iced 能正確顯示繁體中文（CJK 字型 fallback）。

建議查詢：
- `"desktop data-dense torrent client" --design-system -p "qbt-rs"`
- `"status color semantic success warning error" --domain color`
- `"data table dense readable" --domain ux`
- `"realtime line chart throughput" --domain chart`
- `"keyboard navigation focus visible" --domain ux`

## 視覺風格規則
定位：現代化的資訊密集型桌面工具。版面骨架照 qBittorrent，視覺上要乾淨、有層次。這一節是專案的設計規範；ui-ux-pro-max 查到的結果跟這裡衝突時，以這一節為準。所有數值都集中定義在 `core/src/palette.rs`、`core/src/size.rs`（桌面由 `app/src/theme.rs` 取用，網頁轉成 CSS 變數），元件裡不得寫死色碼或尺寸。

### 1. 狀態：顏色＋圖示＋文字，三者都要
依據 WCAG 1.4.1，不能只靠顏色傳達狀態。同一套對照要套用在狀態欄文字、進度條、側欄篩選、詳細面板。

| qBittorrent `TorrentState` | 顯示文字 | 語意色 token | 圖示 |
|---|---|---|---|
| Downloading、ForcedDownloading、DownloadingMetadata、ForcedDownloadingMetadata | 下載中 | `status.downloading`（藍，與 accent 同色系） | 下載箭頭 ↓ |
| Uploading、ForcedUploading | 做種中 | `status.seeding`（綠） | 上傳箭頭 ↑ |
| StalledDownloading、StalledUploading | 停滯 | `status.stalled`（琥珀） | 時鐘 |
| StoppedDownloading、StoppedUploading | 暫停 | `status.paused`（中性灰） | 暫停 ⏸ |
| QueuedDownloading、QueuedUploading | 佇列中 | `status.queued`（淺灰） | 沙漏 |
| CheckingDownloading、CheckingUploading、CheckingResumeData、Moving | 檢查中／搬移中 | `status.checking`（紫） | 旋轉箭頭 ↻ |
| Error、MissingFiles | 錯誤／檔案遺失 | `status.error`（紅） | 警告三角 ⚠ |
| 已完成但未做種（暫停中且 finished） | 已完成 | `status.completed`（綠，比 seeding 淡） | 勾號 ✓ |

- 速度相關一律固定：下載＝`status.downloading` 色，上傳＝`status.seeding` 色。狀態列的 ↓↑ 數字、速度圖的兩條線、詳細面板裡的速度欄位，都用這兩個顏色。
- 圖示統一用同一套 outline 風格的圖示集（建議 Lucide 或 Tabler，SVG 嵌入）；不得使用 emoji 當圖示。
- 狀態文字在淡色底上要用同色系最深的那一階，不要用純黑或一般灰。

### 2. 顏色
- 介面以灰階為主，只有**一個強調色**（accent，藍色系），只用在：選取列底色、焦點框、主要按鈕、連結。
- 狀態色只用在狀態相關的地方，不可拿來當裝飾。
- 用背景深淺區分區塊（側欄、列表、詳細面板、狀態列各一個層級），少畫框線；需要分隔時用 1px 的淡色線（依據：格式塔鄰近原則、Tufte 資料墨水比）。
- 對比度：文字對背景 ≥ 4.5:1（WCAG 1.4.3）；圖示、進度條、焦點框等非文字元素 ≥ 3:1（WCAG 1.4.11）。深淺兩套主題都要驗證，並寫成單元測試（用相對亮度公式計算 `theme.rs` 裡每一組前景／背景）。

### 3. 深色與淺色主題
- 兩套主題都要做，預設跟隨系統；設定頁可手動切換。若 iced 0.14 無法偵測系統主題，先預設深色並留下 TODO（未查證，要實際確認）。
- 深色主題：底色用深灰（約 #121212～#1E1E1E），不要純黑；狀態色和強調色要降低飽和度、提高亮度，避免在暗底上刺眼（依據：Material Design 深色主題指引）。
- 層級：深色主題越上層越亮；淺色主題越上層越白。
- 兩套主題用同一組語意 token 名稱，只換值。

### 4. 字型
- 內嵌 **Noto Sans TC**（思源黑體，SIL OFL 授權）作為介面字型，不依賴系統字型；授權檔一併放進 `app/assets/fonts/`。
- 數字欄位需要等寬數字：若 Noto Sans TC 的 tabular figures 在 iced 中無法啟用，數字欄改用等寬字型（例如 JetBrains Mono 或 Noto Sans Mono，同為 OFL）。
- 字重只用兩種：Regular（400）與 Medium（500）。

### 5. 字級與尺寸（經驗值，實際看效果再微調，但要改就改 `core/src/size.rs` 一處）
| 用途 | 數值 |
|---|---|
| 內文、對話框、設定頁 | 14px |
| 表格內容、側欄項目 | 13px |
| 表頭、次要資訊、狀態列 | 12px |
| 最小字級 | 11px（不得更小） |
| 表格列高 | 28px |
| 表頭高度 | 26px |
| 工具列按鈕 | 28×28px |
| 進度條（列內，位於名稱下方） | 高 4px、圓角 2px |
| 間距單位 | 4px 的倍數（4／8／12／16／24） |
| 圓角 | 控制項 6px，對話框 10px |

- 這是滑鼠鍵盤操作的桌面工具，不採用手機的 44px 觸控目標（依據：Fitts 定律，滑鼠指向誤差遠小於手指）。
- 名稱過長用省略號截斷，滑鼠停留時以 tooltip 顯示全名。

### 6. 數字與單位
- 數字一律靠右對齊，使用等寬數字，避免速度跳動時文字左右抖動。
- 單位用二進位（KiB、MiB、GiB），在設定頁提供切換成十進位（KB、MB、GB）的選項；同一欄內單位規則一致。
- 速度顯示到小數一位（例如 `12.4 MiB/s`），0 速度顯示 `0 B/s`；無資料顯示 `—`，不要顯示 0 或空白。
- 剩餘時間用最大的兩個單位（例如 `2h 41m`、`3m 12s`），無限顯示 `∞`。

### 7. 動畫限制
- 只在狀態改變時做 150～200ms 的淡入淡出（例如下載完成轉為做種、新加入的 torrent 出現）。
- 進度條數值直接更新，不做補間或流光效果；不得有常駐循環動畫（例外：「檢查中」的圖示可以緩慢旋轉，但同時旋轉的數量要有上限，或改用靜態圖示）。
- 提供「減少動態效果」的設定，開啟後所有過場動畫改為立即切換。

### 8. 互動與無障礙
- 每個可聚焦元件都要有清楚可見的焦點框（accent 色，2px）。
- 全部主要操作都能用鍵盤完成，快捷鍵沿用 qBittorrent 的習慣（以 `src/gui` 原始碼中的 shortcut 定義為準，翻譯前先查）。
- 選取列：accent 色的淡底色；滑鼠移過：更淡一階的中性底色。兩者不能只差在色相，亮度也要有差。
- 純圖示按鈕必須有 tooltip 文字。
- 錯誤訊息寫「發生什麼事＋怎麼處理」，例如「找不到下載資料夾，請在設定中重新選擇路徑」，不要直接顯示錯誤代碼或 Rust 的錯誤字串。

## 里程碑
1. 建立目錄結構、submodule、ref clone、授權檔。
2. 資料模型：把 `TorrentState`、`Column`、`torrentfilter` 翻成 Rust，附單元測試。
3. `TorrentBackend` trait 和 `MockBackend`（假資料），搭出完整的 qBittorrent 版面；先用 ui-ux-pro-max 產出設計系統，寫進 `theme.rs`。
4. `LibrqbitBackend`，加上 App 層的 metadata 存放（分類、標籤、時間戳，用 SQLite）。
5. 在 rqbit fork 補功能，順序：強制重新檢查 → 佇列 → 檔案優先度 → 搬移儲存位置 → Tracker 狀態 / scrape → MSE/PE → web seed → BT v2。
   - 例外：佇列（含強制開始）做在 qbt-rs 的後端（`app/src/backend/queue.rs`），不改 fork（2026-11-17 決定）。理由：佇列是「誰該執行」的規則，librqbit 現有的暫停／執行就夠用；放在 App 層不必改動 session、續傳保存與狀態機，和上游的差異比較小，規則也能完全照 qBittorrent／libtorrent 寫測試。
6. RSS（對照 `base/rss`）、搜尋（原本呼叫 nova3，2026-12-29 改成 Rust）。
