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

需要 Rust 1.89 以上（開發時用 1.100.0）。

- Windows：MSVC 工具鏈與 Visual Studio Build Tools 的 C++ 工作負載。
- Linux：已在 CachyOS（Wayland、COSMIC）上建置與執行過，不需要額外的系統套件。

```
git submodule update --init
cargo build
cargo test
```

執行：

```
cargo run -- --help
cargo run                                   # 真正的 BT 引擎（librqbit）
cargo run -- 某個.torrent "magnet:?xt=…"    # 啟動後直接加入（同 qBittorrent）
cargo run -- --backend mock --mock-count 5000 --theme light   # 介面開發用的假資料
```

真正的引擎預設：

- 下載到系統的「下載」資料夾（Linux 讀 XDG user-dirs），`--download-dir` 或設定頁的「下載 → 預設儲存路徑」可以改。
- 資料（`qbt-rs.sqlite`、librqbit 的續傳狀態 `session/`、`dht.json`）放在 Linux `~/.local/share/qbt-rs`、Windows `%APPDATA%\qbt-rs`、macOS `~/Library/Application Support/qbt-rs`，`--data-dir` 可以改。
- 監聽埠第一次執行時隨機挑一個並記住，`--port` 可以改。隨機挑到被占用的埠時換一個再試（最多 5 次），引擎啟動成功後才記住；用 `--port` 指定或已經記住的埠被占用時不換，直接說明原因。
- 預設開啟 UPnP、DHT、LSD；`--no-upnp`、`--no-dht`、`--no-lsd` 可以關閉。
- 在通知區域（系統匣）顯示圖示，關閉視窗時縮到通知區域、繼續在背景下載（同 qBittorrent 預設）；`--no-tray` 不顯示圖示，關閉視窗就結束。

- 同一個資料資料夾只會有一份在執行（同 qBittorrent）：已經有一份在執行時，再開一次會把命令列上的 .torrent 檔與磁力連結交給它，沒有參數就把它的視窗叫出來，然後結束。用不同的 `--data-dir` 可以同時開兩份。

### 安裝（Linux）

裝到自己的家目錄，不需要 sudo：

```
cargo build --release --manifest-path app/Cargo.toml
target/release/qbt-rs --install                # 安裝，並設成 .torrent 與磁力連結的預設程式
target/release/qbt-rs --install --no-default   # 安裝，但不改預設程式
qbt-rs --uninstall                             # 移除（下載的檔案與資料都保留）
```

會裝上：

- `~/.local/bin/qbt-rs`；
- 應用程式選單項目 `~/.local/share/applications/qbt-rs.desktop`（欄位照 qBittorrent 的 .desktop 檔，`Exec` 用安裝後的完整路徑）；
- 圖示 `~/.local/share/icons/hicolor/<n>x<n>/apps/qbt-rs.png`（16～256 px，和視窗、通知區域的圖示是同一份程式畫的）。

視窗的 app_id（Wayland）／WM_CLASS（X11）是 `qbt-rs`，和 .desktop 檔同名，工作列才認得出是哪個程式。檔案管理員用 `file://` 網址傳來的檔案會轉成本機路徑（同 qBittorrent）。

安裝的是執行 `--install` 的那個執行檔，裝到哪裡可以用 `PREFIX`、`XDG_DATA_HOME`、`XDG_CONFIG_HOME` 改。預設程式直接寫進 `~/.config/mimeapps.list`（freedesktop 規格），移除時只拿掉 qbt-rs 的項目。更新時重新建置後再執行一次 `target/release/qbt-rs --install` 就好；qbt-rs 正在執行也可以裝，重新開啟後就是新版。Windows、macOS 還沒有安裝方式。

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
  - 還沒確認：需要實際用滑鼠操作的部分（右鍵選單、欄寬拖曳、pane 分隔拖曳、tooltip、捲動同步）。檢查步驟（含里程碑 4 用真的引擎的部分）見 [`docs/manual-checks.md`](docs/manual-checks.md)。
  - 無障礙檢查（2026-11-21，ui-ux-pro-max `--domain ux`）：對比度（`theme.rs` 單元測試）、狀態不只靠顏色（圖示＋文字）、純圖示按鈕都有 tooltip、錯誤訊息有處理方式、「減少動態效果」設定、F6 切換區塊並畫出焦點框，這些原本就符合。這次修正三點：
    - 右鍵選單原本只能用滑鼠開啟，裡面的複製名稱／雜湊值、分類、標籤等操作沒辦法用鍵盤完成（WCAG 2.1.1）。現在列表有焦點時按 Menu 鍵或 Shift+F10 會在目前列的下方開啟，用上下鍵與 Enter 操作。右鍵選單和選單列共用同一份項目資料（`menu_bar::entries(app, MenuId::Torrent)`）。
    - 選單裡鍵盤停留的項目原本只用 `bg_hover` 底色，跟背景的差異遠低於 3:1（WCAG 1.4.11），深色主題幾乎看不出來。改成跟列表游標列一樣的選取底色＋2px accent 焦點框。
    - 對話框裡可以用 Tab／Shift+Tab 在輸入框之間移動（iced 的輸入框不會自己處理 Tab）。
  - 無障礙的已知限制：iced 0.14 沒有螢幕閱讀器支援（沒有 AccessKit 整合），App 這一層補不了；iced 0.14 只有輸入框能取得鍵盤焦點，核取方塊、下拉選單、按鈕不能用 Tab 停留，只能靠快捷鍵與各區塊的方向鍵操作。
- [ ] **里程碑 4**（進行中，主要功能已完成並驗收）
  - 已驗收：`backend/engine.rs`（`LibrqbitBackend`，和 iced 共用 tokio runtime）、`backend/store.rs`（SQLite：分類、標籤、重新命名、新增／完成時間、累計啟用／做種時間、全域與替代速率、監聽埠）。可以新增（檔案、磁力連結、命令列參數）、開始、停止、移除（可選刪除檔案）、重新命名、設定分類與標籤、檔案「下載／不下載」、全域限速與替代速率；重新啟動後 torrent 與資料都會恢復。共 151 個單元測試（里程碑 4 完成時），其中兩個是不連網路的整合測試（本機產生 torrent → 檢查既有檔案 → 做種 → 各種操作 → 移除）。
  - 已用截圖確認（2026-11-17，Linux）：真正的引擎下，做種中／下載中的 torrent、一般與內容分頁、從續傳狀態恢復都正確顯示。
  - 2026-11-22 補齊原本停用的功能（fork 與 App 一起改）：
    - **個別 torrent 限速**：fork 的每個 torrent 有自己的限速器（`ManagedTorrent::set_ratelimits`，執行中立即生效、暫停再開始也保留）；限速低於一個區塊（16 KiB/s）時分次取得額度，原本會一直失敗。qbt-rs 存在 SQLite（資料庫第 4 版），啟動後再設定。連網測試發現限速在熱門的 swarm 上沒有作用（設 512 KiB/s，實際 4 MiB/s）：librqbit 在「送出請求」時扣額度，每個 peer 最多同時掛 128 個請求，限速前已經送出的幾十 MiB 要傳完才會慢下來。fork 改成「收到資料時」扣額度（同 libtorrent 讀 socket 前先取得頻寬），等額度時不讀 socket，TCP 自然讓對方慢下來；全域限速一起改。改完後實測 505 KiB/s。
    - **強制重新宣告**：fork 的 `Session::reannounce()`：所有 tracker 立刻宣告（不管最短間隔，同 qBittorrent 的 `force_reannounce(0, -1, ignore_min_interval)`），公開 torrent 另外查一次 DHT（`force_dht_announce`）。
    - **peer 的進度、旗標、相關性**：fork 的 peer 統計加上對方有幾個分塊、連線旗標（我方／對方感興趣、choke、連進來的、RC4／只加密握手）、來源（tracker、DHT、PEX、LSD）與相關性（我們缺的分塊對方有多少，同 qBittorrent `calcRelevance`）。旗標照 qBittorrent `PeerInfo::determineFlags` 顯示（D d U u K ? I H X L E e P），滑鼠停留顯示說明。librqbit 沒有 choke 演算法（握手後就 unchoke），所以沒有 O、S；沒有 NAT 打洞，所以沒有 h。
    - **累計下載／上傳量**：librqbit 每次開始都從 0 算；App 加總差額，存在 SQLite，重新啟動後延續。
    - **可用空間**：預設儲存路徑所在磁碟（Unix 用 statvfs 的 f_bavail，Windows 用 GetDiskFreeSpaceExW）。
    - **外部 IP**：fork 收集 peer 在擴充握手裡告訴我們的位址（BEP 10 的 `yourip`），區域網路的 peer 不算，取最多 peer 回報的值（同 libtorrent 的 ip_voter）。還沒有 peer 回報之前，狀態列不顯示外部 IP。
    - **國家／地區**（2026-11-22 補上，對照 qBittorrent 的 `base/net/geoipmanager`、`geoipdatabase`）：設定頁的「解析 peer 的國家／地區」，同原版預設關閉。開啟後讀資料資料夾的 `GeoDB/dbip-country-lite.mmdb`，沒有或過期（判斷照原版：建置的年月比今天早，而且今天不是 1 號）就下載 DB-IP 當月的免費資料庫（`dbip-country-lite-年-月.mmdb.gz`），比現有的新才換掉並存檔。MaxMind DB 格式自己讀（沒有多加套件），每次讀取都檢查邊界、限制巢狀深度與解碼量，壞掉的檔案不會讓程式當掉。「使用者」分頁第一欄顯示繁體中文的國家名稱（代碼清單同原版的 249 個），關閉時隱藏這一欄；qBittorrent 另外顯示國旗圖示，這裡沒有（國旗不能用 emoji，參考原始碼裡也沒有國旗圖檔）。DB-IP 資料庫的授權是 CC BY 4.0，「關於」對話框標示出處（同原版）。測試用程式組出的小型資料庫，還沒有用真的 DB-IP 檔案測過（要下載）。
  - **連網測試**（2026-11-22，預設略過，要另外指定才跑）：
    - `QBT_ONLINE_TORRENT=…/debian-13.8.0-amd64-netinst.iso.torrent cargo test --release online_public_torrent -- --ignored --nocapture`：UPnP 關閉、DHT 開啟，從真的 swarm 下載到 50 MiB（約 11 秒、40 個左右的 peer），檢查 peer 的進度與旗標、可用空間、外部 IP、個別限速（512 KiB/s）、強制重新宣告，最後移除並刪除檔案。加上 `QBT_GEOIP_GZ=…` 會一起查 peer 的國家（實測全部查得到）。
    - `cargo test online_feeds -- --ignored`：DistroWatch（RSS 2.0、torrent 連結）、kernel.org（RSS 2.0）、GitHub releases（Atom）與網站圖示；Debian 新聞是 RSS 1.0（RDF），同 qBittorrent 的 `rss_parser.cpp` 不支援，要回報格式錯誤。
    - `cargo test online_search_plugin -- --ignored`：從 qBittorrent 的外掛庫安裝 torrentscsv、用系統的 Python 搜尋、檢查更新。
    - `QBT_GEOIP_GZ=… cargo test --release real_dbip -- --ignored`、`cargo test real_download -- --ignored`：真的 DB-IP 資料庫與下載流程。用另外寫的 Python 讀取器交叉比對 2000 個隨機位址，結果完全相同。
    - 也找到並修正：tracker 的 HTTP 請求沒有逾時，連不上的 tracker 會一直停在「更新中」直到作業系統放棄連線；fork 改成 30 秒（libtorrent 的 `tracker_completion_timeout`）。Debian 的 tracker（bttracker.debian.org）測試當時從這裡連不上，peer 都是從 DHT 找到的。
- [x] **里程碑 5**（已驗收，2026-12-26）：在 rqbit fork 補功能，順序見 CLAUDE.md。
  - [x] 強制重新檢查：fork 新增 `Session::recheck()`（`torrent_state/mod.rs` 的 `reset_for_recheck`，清掉續傳的分塊紀錄後重新雜湊全部檔案；執行中的檢查完繼續，停止的檢查完維持停止，同 qBittorrent）。fork 的測試 `tests/e2e_recheck.rs`；qbt-rs 的整合測試弄壞一個分塊後重新檢查、修好後再檢查。
  - [x] 佇列與強制開始：依你的決定做在 qbt-rs 後端（`backend/queue.rs`，理由寫在 CLAUDE.md），不改 fork。規則照 qBittorrent `sessionimpl.cpp` 與 libtorrent `settings_pack.hpp`：預設關閉、3／3／5、-1 不限制、強制開始不佔名額、下載中的先分配名額。使用者的「停止」和佇列造成的暫停分開記錄（列表分別顯示「暫停」與「佇列中」），佇列位置、停止、強制開始都存在 SQLite（資料庫升到第 2 版，舊資料自動升級）。設定頁新增佇列區塊。簡化：做種的依加入時間排先後（libtorrent 用 seed rank），還沒有「不計算慢速 torrent」。
  - [x] 檔案優先度：librqbit 原本把檔案下載順序寫死成「依檔名」（上游留了 TODO）。fork 把順序改成可設定：`file_info::file_download_order()`（優先度高的先、同優先度維持檔名順序）、`ManagedTorrent::set_file_priorities()`（執行中立即生效，停止再開始後自動套回）、`Session::update_file_priorities()`。「不下載」仍用原本的 `only_files`。數值同 libtorrent／qBittorrent：0 不下載、1 一般、6 高、7 最高。librqbit 不保存優先度，所以 qbt-rs 存在 SQLite（資料庫第 3 版），啟動後再設定一次。fork 測試：排序函式、分塊挑選順序、`tests/e2e_file_priority.rs`；qbt-rs 整合測試涵蓋設定、只下載選取的檔案、重新啟動後恢復。
  - [x] 搬移儲存位置：fork 新增 `Session::move_storage()`。停止 torrent、關閉檔案後搬移（跨磁碟改用複製再刪除；目的地已有同名檔案時一個都不搬；中途失敗會把已搬的搬回去），搬完用續傳資料抽查後恢復原本的執行／停止狀態；多檔案 torrent 的內容資料夾跟著搬，搬空的舊資料夾會刪掉。搬移中 `is_moving()` 為真，列表顯示「搬移中」，開始／停止會被拒絕。`output_folder` 改成可變（`ManagedTorrent::output_folder()` 回傳 `PathBuf`），新增 `save_path()`（qBittorrent 的儲存路徑，不含內容資料夾）。fork 測試 `tests/e2e_move_storage.rs`。
  - [x] 修正里程碑 4 的問題：新增對話框一定會填「儲存到」，舊版把它當 librqbit 的 `output_folder`，多檔案 torrent 會直接散在下載資料夾裡。fork 新增 `AddTorrentOptions::save_path`（保留以 torrent 命名的子資料夾，同 qBittorrent 的「原始」內容配置），qbt-rs 改用它。
  - [x] Tracker 狀態與 scrape：fork 的 `tracker_comms` 新增 `TrackerStatuses`，每次宣告前後記錄狀態（更新中／運作中／Tracker 錯誤／沒有運作）、tracker 的訊息、種子／下載者／回傳的使用者數、下次宣告時間與最短間隔；宣告成功後每 30 分鐘最多 scrape 一次（HTTP 依 BEP 48、UDP 依 BEP 15 action 2，原本 UDP scrape 被註解掉、HTTP 沒有），取得「已下載次數」。librqbit 每個 torrent 保存一份（`ManagedTorrent::tracker_statuses()`）。qbt-rs 的 Tracker 分頁顯示這些資料，列表括號裡的 swarm 數量取各 tracker 的最大值；tracker 自己的訊息照原文顯示（同 qBittorrent），連不上時改成中文說明。測試用本機的假 HTTP／UDP tracker，不連外部網路。
  - [x] 協定加密（MSE/PE）：fork 新增 `mse.rs`，依 Vuze wiki 的 Message Stream Encryption 規格實作 768-bit Diffie-Hellman、RC4（丟棄前 1024 bytes）、雙方的交握（含 padding 後的同步點搜尋），以及加解密的讀寫層。`ConnectionOptions::encryption`（`EncryptionPolicy`：Disabled／Enabled／Required，librqbit 預設維持 Disabled）。連出去：Enabled 先試加密、失敗就重新以明文連線（同 libtorrent 的 pe_enabled），Required 失敗就放棄；連進來：看前 20 bytes 是不是明文的 BT 交握，不是就走加密交握，用 HASH('req2', info hash) 找出對應的 torrent。雙方都提供時選 RC4（整條連線加密）。qbt-rs 的設定頁新增「協定加密」：允許加密（預設，同 qBittorrent）／要求加密／停用加密，重新啟動後生效。測試：RC4 標準測試向量、DH 雙方算出同一把金鑰、完整交握與 100 KB 雙向傳輸、三種政策組合；fork 的 `tests/e2e_encryption.rs` 用兩個真的 session 傳檔（雙方要求加密、明文退回、要求加密時拒絕明文）；qbt-rs 的整合測試從要求加密的做種端下載（改成停用加密時確實下載不了）。
  - [x] web seed（HTTP 來源，BEP 19）：fork 新增 `web_seed.rs`（解析 .torrent 的 `url-list`、組網址、把分塊對應到各檔案的位元組範圍）與 `torrent_state/live/web_seed.rs`（下載迴圈）。每個來源一個工作：透過和使用者共用的 `PieceTracker` 預留分塊（用 RFC 6666 的 100::/64 假位址記錄擁有者），以 HTTP Range 下載，再交給和使用者資料相同的 `write_to_disk` 寫入與驗證，所以校驗、廣播 have、完成判斷都一樣。網址規則照 BEP 19 與 libtorrent `web_peer_connection.cpp`：多檔案時補斜線再接「名稱/路徑」，單檔且網址以斜線結尾時接檔名，每段都做百分比編碼；BEP 47 的填充檔不下載、直接補 0。數值用 libtorrent 預設：每個來源同時 5 個分塊、逾時 20 秒、失敗後 30 秒重試（伺服器有 Retry-After 時照它）、每個 torrent 同時最多 3 個來源；來源不會搶使用者的分塊，使用者可以搶慢的來源的分塊。下載的 bytes 計入速度與速率限制。qbt-rs 的詳細面板新增「HTTP 來源」分頁（Alt+B，位置同 qBittorrent：使用者之後、內容之前），列出網址、狀態（圖示＋文字）、已下載與錯誤說明（中文「發生什麼事＋怎麼處理」）。測試：網址組法、url-list 解析、分塊切割；fork 的 `tests/e2e_web_seed.rs` 用本機 HTTP 伺服器下載多檔案（含 503 後重試）、單檔（資料夾網址）、填充檔（不會請求 .pad）、不支援 Range 的伺服器（回報錯誤）；qbt-rs 的整合測試只靠 HTTP 來源下載中文檔名的檔案。2026-11-22 補上：HTTP 來源分頁可以新增、編輯、移除、複製網址（qBittorrent 用右鍵選單，這裡是表格上方的輸入列與每列的按鈕），執行中新增的來源馬上開始下載；改過的清單存在 SQLite，重新啟動後取代 .torrent 裡的 url-list。磁力連結的 `ws=` 也會變成 HTTP 來源。沒有做：BEP 17（libtorrent 2.0 也已移除）。
  - [x] BT v2（純 v2 的 .torrent 檔，BEP 52）：librqbit_core 新增 `file_tree.rs`（把巢狀的 `file tree` 攤平成檔案清單，順序同 libtorrent `extract_files2`）與 `merkle.rs`（SHA-256 Merkle 樹：16 KiB 區塊的雜湊為葉節點、不足補零；piece 的雜湊是它那棵子樹的根；`piece layers` 補上全零子樹的根後要等於檔案的 `pieces root`，演算法照 libtorrent `merkle.cpp`）。純 v2 torrent 的 info hash 是 info 字典的 SHA-256，握手、DHT、tracker 用截短成 20 bytes 的值；hybrid 照舊用 SHA-1 檢查，另外記下 v2 雜湊值。每個檔案在 v2 都從 piece 邊界開始，fork 在檔案之間補上不會寫到磁碟的填充檔，沿用 BEP 47 的處理，所以儲存、分塊預留、web seed 都不必改；檢查分塊時改用 Merkle 子樹（填充區不算在樹裡）。peer 協定加上 BEP 52 的 hash request／hashes／hash reject（21–23）：piece layer 以上的雜湊值照 libtorrent `merkle_tree::get_hashes` 的順序附上證明回覆，更低層（要讀磁碟）或不合法的請求回 hash reject。qbt-rs：一般分頁與欄位分別顯示 v1／v2 雜湊值（純 v2 沒有 v1），右鍵選單照 qBittorrent 加上「複製資訊雜湊值 v2」，各自在有該版本雜湊值時才能按。測試：用 libtorrent 測試套件的 v2 torrent 對照 info hash、pieces root 與 libtorrent 會拒絕的各種錯誤 torrent；fork 的 `tests/e2e_v2.rs` 依規格自己算出 Merkle 樹做成多檔案 v2 torrent，測做種端檢查磁碟、下載端完整下載、直接連線送 hash request、損壞的分塊會被找出來；qbt-rs 的整合測試加入純 v2 torrent 後直接是完成狀態、只有 v2 雜湊值。跟 libtorrent 2.1.1（Python 套件）的互傳測試放在 `tools/lt-interop/`。這個測試找到一個問題並已修正：純 v2 torrent 中，libtorrent 對檔案最後一個 piece 只請求到檔案結尾（不含填充），rqbit 原本會把這種請求當成不合法並斷線。
    - 2026-11-22 補上：
      - **純 v2 磁力連結**（只有 `btmh`）：用截短的 v2 雜湊值找 peer，metadata 用 SHA-256 檢查，再向同一個 peer 用 hash request 取得每個檔案的 piece layer，先對照檔案的 pieces root 才採用。
      - **hybrid torrent 接受用 v2 雜湊值連進來的 peer**，並用同一個雜湊值回應握手。
      - **rqbit 當下載端時不再請求填充**：純 v2 torrent 每個檔案最後一個區塊只請求到檔案結尾（同 libtorrent 的 `piece_size_for_req`），只有填充的區塊直接補 0。
      - **製作 torrent**（「工具 → 製作 torrent…」，對照 qBittorrent 的 Torrent 製作工具）：v1、v2、混合三種格式，piece 大小自動（libtorrent 的對照表）或 16 KiB～128 MiB，私人、忽略點開頭的檔案、tracker（空行分層）、web seed、註解、來源，製作後可以直接做種；混合格式在檔案前面補 `.pad/<大小>` 填充檔（同 libtorrent）。製作好的三種 torrent 都用 libtorrent 載入並檢查過檔案。
      - 互傳測試七個情境都通過（多了 libtorrent 做種、rqbit 用純 v2 磁力連結下載）。
- [x] **新增前選擇要下載的檔案**（使用者提出）：新增對話框可以先「讀取檔案清單」（或在來源欄按 Enter），列出每個檔案的路徑與大小、勾選要下載哪些，並顯示已勾選的數量與大小，同 qBittorrent 的「新增 torrent」對話框。`TorrentBackend::preview()` 回傳 future，GUI 用 `Task::perform` 在背景執行；真正的引擎用 librqbit 的 `list_only` 取得 metadata 但不加入（磁力連結最多等 90 秒），已經在清單裡的 torrent 會直接說明。新增時 `AddRequest::only_files` 傳給 librqbit 的 `only_files`；不讀取清單就下載全部。來源改了之後舊的讀取結果會被丟掉。
- [x] **通知區域（系統匣）圖示**（使用者提出）：Linux 用 ksni（純 Rust 的 StatusNotifierItem，經 D-Bus 註冊，KDE、COSMIC、裝了 AppIndicator 擴充的 GNOME 都看得到），不需要 GTK 或 libappindicator。選單照 qBittorrent `populateDesktopIntegrationMenu`：顯示／隱藏、新增 torrent 檔案、新增 torrent 連結、替代速率限制（勾選）、全域下載／上傳速率限制、全部開始、全部停止、結束；左鍵點圖示切換視窗；tooltip 顯示下載與上傳速度（每秒更新，有變才送）。設定頁新增「關閉視窗時縮到通知區域」（qBittorrent `CloseToTray`，預設開啟）。Wayland 不能隱藏視窗，所以 App 改用 iced 的 daemon 模式：縮到通知區域＝關掉視窗，再顯示時開一個新視窗（列表、篩選、選取等狀態都保留）。沒有通知區域可用時，關閉視窗照舊結束程式。圖示（藍底＋下載箭頭）在程式裡依 `theme.rs` 的顏色畫出 16～64px 六種大小，視窗圖示也用它。2026-11-22 補上 Windows：直接用 Win32 的 Shell_NotifyIconW（windows-sys，不多加套件），只收訊息的隱藏視窗在自己的執行緒處理圖示事件，選單與 tooltip 同 Linux 版。這台開發機沒有 Windows 的 C 編譯環境，整個 App 交叉編譯不了；Windows 的通知區域與可用空間程式碼只用 `cargo check --target x86_64-pc-windows-gnu` 做過型別檢查，還沒有在 Windows 上實際執行。2026-11-22 補上 macOS（tray_macos.rs），照 qBittorrent 在 macOS 的作法，不建立通知區域圖示：同一份選單設成 Dock 選單、點 Dock 圖示顯示視窗、關閉視窗縮到 Dock（`desktopintegration.cpp`）；選單列圖示的選單裡顯示「↓ 下載 · ↑ 上傳」（`macosstatusitem`）；Dock 徽章顯示速度（`macosdockbadge`，原版自己畫兩個色塊，這裡用系統的 badge 文字）。winit 擁有 NSApplication 的 delegate，所以和原版一樣用 objc runtime 在 delegate 的類別上換掉方法。只用 `cargo check --target aarch64-apple-darwin`（只含這個模組的暫存 crate）做過型別檢查，還沒有在 macOS 上實際執行。
- [x] **補上 qBittorrent 有、librqbit 沒有的引擎功能**（2026-11-22，使用者提出）：
  - [x] **挑 piece 的方式**（fork 的 `piece_picker.rs`，照 libtorrent `piece_picker.cpp`）：librqbit 原本永遠是「每個檔案先拿首尾 piece，再照順序」，等於一直開著循序下載。改成 libtorrent／qBittorrent 的預設 rarest-first：先比優先度，再挑有的 peer 最少的 piece，一樣稀有時用每個 torrent 固定的隨機順序（讓下載者分散在不同 piece）。fork 新記錄每個 piece 有幾個連線中的 peer 擁有（收到 bitfield／have 時加、peer 離開時減）。右鍵選單新增「依順序下載」「先下載第一和最後一塊」（同 qBittorrent，只在選取的 torrent 有還沒下載完的時候出現；qBittorrent 不一致時顯示半勾，這裡顯示沒勾）：循序時最高優先度的 piece 先，其他照順序（同 libtorrent）；首尾是每個檔案頭尾各「檔案大小 1% ÷ piece 大小，無條件進位」個 piece 設成最高優先度（同 qBittorrent `applyFirstLastPiecePriority`）。兩個設定存在 SQLite（資料庫第 5 版），重新啟動後再套用。web seed 維持檔案順序（HTTP 連續範圍）。列表的「可得性」改成 libtorrent 的 distributed copies，內容分頁的檔案可得性同 qBittorrent `fetchAvailableFileFractions`，原本都沒有資料。測試：fork 的 `tests/e2e_piece_picking.rs` 用低速限速從真的做種端下載，確認 rarest-first 的 piece 是分散的、循序是從頭照順序、首尾優先會先拿第一和最後一塊。
  - [x] **choke 演算法**（fork 的 `choker.rs`，照 libtorrent `choker.cpp`、`session_impl.cpp`）：librqbit 原本握手後就 unchoke 每個 peer。改成 qBittorrent 的預設：固定 slot、做種時給上傳最快的 peer；整個 session 20 個上傳 slot、每個 torrent 4 個（qBittorrent `MaxUploads`／`MaxUploadsPerTorrent`）。每 15 秒重排一次（先比上一輪從對方下載多少，再比上傳給對方多少），其中 max(1, slot÷5) 個是 optimistic unchoke，每 30 秒換給最久沒輪到的 peer；有空 slot 時對方一表示感興趣就立刻 unchoke；被 choke 的 peer 送來的請求不處理。使用者分頁的旗標因此有意義了（U／u），也多了 O（optimistic unchoke）。測試：`tests/e2e_choker.rs` 做種端只給 2 個 slot、3 個下載端同時下載，確認任何時候最多 2 個被 unchoke、optimistic slot 有輪替、3 個都下載完；libtorrent 互傳 7 個情境照樣通過。slot 數量在設定頁的「上傳名額」調整（-1 或 0 不限制，同 qBittorrent），存在 SQLite。
  - [x] **Fast extension（BEP 6）**（fork 的 `peer_binary_protocol` 與 `fast_extension.rs`，照 BEP 6 與 libtorrent `peer_connection.cpp`）：握手的保留位元、5 種新訊息。雙方都支援時：第一個訊息改用 have all／have none；被我方 choke 的 peer 的請求回 reject（也包括 choke 前已經排隊、還沒送出的），不合法的請求回 reject 而不是斷線；收到 reject 時把那個 piece 放回去給別人下載；對方 choke 時還能下載它允許的 piece（allowed fast）；我方在對方第一次表示感興趣時送出 5 個 allowed fast piece（libtorrent 的 `allowed_fast_set_size`，跳過對方已有的與做種者），被 choke 時每個 piece 最多給 3 倍 block 數。suggest piece 只接收、不採用（BEP 6 說是建議）。allowed fast 的算法用 BEP 6 的測試向量驗證（IPv4 取 /24，IPv6 照 libtorrent 用整個位址）。測試：`tests/e2e_fast_extension.rs` 確認被 choke 的下載端剛好拿到它的 allowed fast piece、choke 後排隊的請求都被 reject 並在 unchoke 後下載完（把 reject 處理拿掉時這個測試會失敗）；和 libtorrent 互傳時雙方都有交換 have all／have none／allowed fast。
  - [x] **超級做種（BEP 16）**（fork，照 libtorrent 的非 strict 模式）：開啟後新連線的 peer 先看到「什麼都沒有」，再一次給兩個最稀有、沒給過別人的 piece；對方下載完（送 have）就換下一個，10 秒不感興趣也換（由 choker 每輪檢查）；只接受給過的 piece 的請求；只在擁有全部 piece 時有效。開啟時已經連線的 peer 不受影響（libtorrent 這時會拒絕它們所有請求）；關閉時改送 have all（或逐一的 have）。右鍵選單新增「超級做種模式」（同 qBittorrent，選取的全部都下載完才顯示），設定存在 SQLite。順帶修正兩個 librqbit 的行為：不再省略「對方已經有」的 have（libtorrent 的 `send_redundant_have` 預設開啟；不然超級做種的一方不知道對方下載完了），以及 peer 宣告新 piece 時馬上叫醒下載迴圈（原本最多等 5 秒，測試從 77 秒變 9 秒）；peer 送「不感興趣」現在也會記錄（原本一直當成感興趣）。測試：`tests/e2e_super_seeding.rs`。
  - [x] **分類的分享限制與分類的右鍵選單**（對照 qBittorrent `CategoryFilterWidget`、`TorrentCategoryDialog`）：側欄的分類可以按右鍵（側欄有焦點時也可以按 Menu 鍵），項目照 qBittorrent：新增分類…、新增子分類…、編輯分類…、移除分類、移除未使用的分類，以及對列表上看得到的 torrent 開始、強制開始、停止、移除。新增／編輯分類的對話框有名稱（編輯時不能改，名稱規則同 `isValidCategoryName`）與分享限制，底下說明「預設」實際用的是父分類還是設定頁的值；個別 torrent 的「分享限制…」也改成說明它用的是所在分類的設定。分類的設定存在 SQLite（資料庫第 7 版）。順帶修正：移除分類時，裡面（含子分類）的 torrent 原本改成未分類，qBittorrent 其實是改到父分類，現在照 qBittorrent。和 qBittorrent 不同：分類對話框沒有儲存路徑（qbt-rs 的分類還沒有儲存路徑）。
  - [x] **NAT-PMP**（fork 的 `natpmp.rs`，RFC 6886，時間規則照 libtorrent `natpmp.cpp`）：向預設閘道要求 TCP 與 UDP 的對應，租期 3600 秒、過了 3/4 就續租，沒回應時 250 毫秒×次數重送 9 次，失敗 2 小時後再試；閘道回報的外部 IP 也算進狀態列的外部 IP。和 UPnP 用同一個設定（同 qBittorrent 的「使用 UPnP / NAT-PMP 連接埠轉發」）。預設閘道用 `netdev` crate（MIT）讀路由表。測試只對 127.0.0.1 上的假閘道（重送、錯誤碼、沒回應、續租）；讀路由表的測試是 `#[ignore]`，不送任何封包給路由器。
  - [x] **分享限制**（App 層，`model/share_limits.rs` 翻譯 qBittorrent `processTorrentShareLimits`、`effectiveShareLimits`）：分享率、做種時間、不活動做種時間，符合任一項或全部，達到後停止、移除、連內容移除或開啟超級做種；強制開始的不檢查。設定頁新增「做種限制」，右鍵選單新增「分享限制…」（每一項可選預設／不限制／設定為，模式與動作也有「預設」）；製作工具新增「這個 torrent 不套用分享限制」。「分享率上限」欄顯示生效的值；「最後活動」欄改成真的有資料（App 層記錄上次傳輸的時間，存在資料庫第 6 版）。上一層是分類（`category_limits`，翻譯 qBittorrent `categoryShareLimits`）：torrent 的「預設」用分類的設定，分類的「預設」再往上找父分類，最後是全域設定。數值欄一直可以輸入，輸入後自動改成「設定為」，因為選擇的按鈕不能用 Tab 移過去，這樣只用鍵盤也能設定。測試：規則本身、表單、對話框與選單、引擎整合（真的跑 librqbit：達到後開啟超級做種、停止、移除但保留檔案、重新啟動後設定還在）。
- [x] **連線與 BitTorrent 設定**（2026-11-22，使用者選的方向；對照 qBittorrent「選項 → 連線」「BitTorrent」）：
  - **設定對話框改成分頁**：同 qBittorrent 左邊是頁面清單（行為、下載、連線、速度、BitTorrent、RSS、搜尋、進階），Ctrl+Tab／Ctrl+Shift+Tab 換頁。
  - **監聽埠與 UPnP／NAT-PMP**：連接埠（有「隨機」，1024～65535）與連接埠轉發的開關，顯示目前使用的連接埠。下次啟動生效；命令列的 `--no-upnp`／`--no-dht`／`--no-lsd` 優先。
  - **DHT、PeX、LSD、匿名模式、同時檢查的 torrent 數**（預設同 qBittorrent：開、開、開、關、1）。fork 新增關閉 PeX（`SessionOptions::disable_pex`：不宣告、不傳送、不採用）與匿名模式（同 libtorrent `anonymous_mode`：擴充握手不帶用戶端版本，公開 torrent 的 tracker 與 HTTP 來源用通用的 User-Agent，私人 tracker 照舊）。下次啟動生效（qBittorrent 的 PeX 也要重新啟動）。
  - **連線數上限**：全部 500、每個 torrent 100（qBittorrent 預設）。fork 的 `connection_limit.rs` 讓上限可以隨時調整：調高馬上多出名額，調低時已經連上的不斷線，新連線等數量低於上限才建立。
  - **自動加 tracker 到新下載**：設定裡的清單，以及從網址下載的清單（每 24 小時更新，存在資料夾裡，同 qBittorrent）。fork 讓 `AddTorrentOptions::trackers` 也加到磁力連結、不加到私人 torrent。
  - **Proxy**：不使用／SOCKS5／HTTP、主機、連接埠、驗證（密碼同 qBittorrent 以未加密的方式儲存）、透過 proxy 查詢主機名稱；「用於 BitTorrent（tracker）」「peer 連線也用」「用於 RSS」「用於一般用途（搜尋外掛、tracker 清單、GeoIP）」（預設都關閉，同 qBittorrent）。fork 新增 HTTP proxy 的 CONNECT 通道（原本只有 SOCKS5）與只讓 tracker 走 proxy 的選項。搜尋外掛原本自己的 proxy 欄位移除了，改用這裡的「一般用途」（同 qBittorrent `applyProxySettings`；之前在搜尋設定填過的要重新設定）。和 qBittorrent 不同：沒有 SOCKS4；DHT 與 UDP tracker 不經過 proxy。
  - **IP 過濾**：.dat（eMule）、.p2p、.p2b（版本 1～3）三種格式，解析翻譯自 qBittorrent `filterparserthread.cpp`；手動封鎖的 IP 清單（不受開關影響）。fork 的封鎖清單改成可以隨時替換（`Session::set_ip_filter`），已經連上的被封鎖使用者會斷線；也修正 IPv4 對應的 IPv6 位址（`::ffff:a.b.c.d`，雙堆疊 socket 收到的）原本會躲過 IPv4 範圍的問題。和 qBittorrent 不同：沒有「套用到 tracker」。（使用者分頁的「永久封鎖」右鍵選單在 2026-11-26 補上，見下面。）
  - **測試**：fork 端對端測試（PeX 有／無、連線上限、IP 過濾中斷與擋住重連、HTTP proxy 與只用於 tracker、自訂 tracker 與私人 torrent、匿名模式的 User-Agent 與握手）；App 的設定表單、引擎整合（tracker 清單用本機 HTTP 伺服器、IP 過濾、設定保存與重新啟動）。截圖確認過深淺色主題。
  - **已知限制**：iced 0.14 只有輸入框能用 Tab 移過去，設定頁的分段按鈕（例如 proxy 類型）與核取方塊不能只用鍵盤操作，和設定頁其他既有的選項一樣。
- [x] **進階設定**（2026-12-26；對照 qBittorrent `gui/advancedsettings.cpp`、`Preferences`（`RecheckOnCompletion`、`TorrentFileSizeLimit`、`confirmTorrentRecheck`、`confirmRemoveAllTags`、`pythonExecutablePath`）、`TorrentImpl::handleTorrentFinished`、`TransferListWidget::recheckSelectedTorrents`、`confirmRemoveAllTagsForSelection`）：
  - **「設定 → 進階」**分成 Torrent、確認、介面、搜尋、網路五區，只放 qbt-rs 做得到的項目（libtorrent 的快取、執行緒、socket 等選項在 librqbit 沒有對應，沒有放）。
  - **完成時重新檢查 torrent**（預設關閉）：下載完成時先檢查一次，檢查完仍然完整才記完成時間、執行「完成時」的動作。同 qBittorrent 的 `m_unchecked`：只檢查上次檢查之後下載過的 torrent，所以只會檢查一次。
  - **.torrent 檔大小上限**（預設 100 MiB）：本機檔案、監視的資料夾在 App 檢查；網址下載的由 fork 在下載時檢查（`AddTorrentOptions::torrent_file_size_limit`，看 Content-Length，也邊讀邊算）。超過時說明大小與上限，以及到哪裡調高。
  - **確認重新檢查、確認移除所有標籤**（預設開啟）：重新檢查（含 Ctrl+R）與「移除所有標籤」先問一次；關掉就直接執行。
  - **自訂應用程式執行個體名稱**：接在視窗標題後面（「qbt-rs 版本 - 名稱」），最多 64 個字（qbt-rs 自訂的上限）。
  - **Python 執行檔路徑**：空白表示從 PATH 找 python3、python；指定了就只用那一個，按「完成」後馬上重新偵測，頁面上顯示目前用的是哪一個 Python。
  - App 的設定存在 `ui.json`；引擎相關的存在資料庫（`recheck_on_completion`、`torrent_file_size_limit_mib`）；Python 路徑存在 `SearchUI/settings.json`（`pythonExecutablePath`，同 qBittorrent 的鍵名）。
  - **測試**：fork（本機 HTTP 伺服器：有與沒有 Content-Length 都會擋、剛好等於上限可以）；App 的引擎整合（從加密做種端下載完成後重新檢查一次、檢查完才記完成時間）、大小上限（檔案、內容、預設值）、設定保存；介面（確認框、取消不移除、關掉確認直接執行、名稱上限與標題、數值檢查）。截圖確認過深淺色主題（`--dialog settings --settings-page advanced`、`--dialog confirm-recheck`）。
- [x] **μTP 的 LEDBAT 壅塞控制**（2026-12-26；對照 BEP 29、RFC 6817、libtorrent `utp_stream.cpp` 的 `do_ledbat`、`timestamp_history`）：
  - **為什麼**：`librqbit-utp 0.7.0`（crates.io）只有 CUBIC（原始碼的 TODO 寫著 LEDBAT）。CUBIC 會和 TCP 搶頻寬，μTP 存在的目的卻是「網路一塞就讓路」，所以 libtorrent、uTorrent 都用 LEDBAT。
  - **作法**：把 `librqbit-utp 0.7.0` 複製進 fork（`rqbit/crates/librqbit-utp`，Apache-2.0，每個改過的檔案都有修改說明），新增 `congestion/ledbat.rs`，並設成預設（`CongestionControllerKind::Ledbat`；CUBIC 保留，可以選）。
  - **規則照 libtorrent**：目標延遲 100 ms、gain 3000 bytes／RTT、遺失時視窗減半、逾時時降到 1 個 MSS 並重新 slow start；slow start 中延遲超過目標就結束 slow start；視窗不小於 1 個 MSS。基準延遲是 20 個一分鐘的格子取最小值（一分鐘內樣本超過 120 個才換格，處理時間戳記繞回）；採用的延遲是最近 3 個樣本的最小值，並且不超過 RTT。uTorrent 送來的 INT_MAX 樣本忽略。
  - **順帶修正**：原本的 `timestamp_difference` 在「送出時」用「現在 − 對方上次的時間戳記」計算，等於把我方的處理與排隊時間也算進去；改成 BEP 29 的定義，在「收到時」記下「我方收到的時間 − 對方送出的時間」，之後每個送出的封包都帶這個值。
  - **測試**：LEDBAT 的單元測試（繞回比較、基準延遲取最小值、舊的分鐘會被淘汰、低於目標時成長／高於目標時縮小／剛好在目標時不變、遺失減半與 1 MSS 下限、延遲不超過 RTT、遵守對方視窗）；`librqbit-utp` 原本的 83 個測試都通過（兩個以 CUBIC 的數字為準的重傳測試明確指定 CUBIC），其中包括和 C 版 libutp 的互傳；fork 的 `test_e2e_download_utp`（多個本機 session 只用 μTP 傳檔）通過。
  - **沒有實測**：公開網路上和 TCP 同時跑時是否真的讓路（需要連網與能製造壅塞的環境）。所以連線協定的預設仍然只用 TCP。
- [x] **重複加入時合併 tracker、匯出 .torrent**（2026-12-26；對照 qBittorrent `AddTorrentManager::handleDuplicateTorrent`、`GUIAddTorrentManager`、`TransferListWidget::exportTorrent`、`TorrentImpl::exportTorrent`）：
  - **設定**：「設定 → 下載 → 新增 torrent 時」：「合併 tracker 到已存在的 torrent」（預設關閉）、「手動加入的 torrent 已經存在時，詢問是否合併 tracker」（預設開啟，只有勾「顯示新增對話框」時可以勾），同 qBittorrent。
  - **重複加入**：照設定把新來源的 tracker 與 web seed 加到清單裡的那一個；私人 torrent 不合併。結果寫進執行紀錄（「偵測到重複加入的 torrent……結果：……」）；沒有合併時狀態列說明原因與怎麼開啟。合併後的 tracker 清單記進資料庫。監視資料夾、RSS、命令列（不顯示新增對話框時）照設定，不問。
  - **詢問**：從新增對話框加入時，「Torrent 已經存在」對話框問要不要合併；預設按鈕（Enter）跟著「合併 tracker」設定；私人 torrent 只告知不能合併。
  - **匯出 .torrent**：torrent 列表右鍵選單最後一項「匯出 .torrent…」（要有 metadata），輸入資料夾後每個選取的 torrent 存成「名稱.torrent」，已經有同名的加「 (1)」「 (2)」…；名稱裡不能當檔名的字元換成「_」（`toValidFileName`）。內容是目前的 tracker 與 web seed（同 qBittorrent，不一定和原本的檔案相同），info 原封不動，所以雜湊值相同。失敗的寫進執行紀錄。
  - **fork**：`AddTorrentOptions::merge_trackers_on_duplicate`、`Session::merge_trackers_into`、`ManagedTorrent::export_torrent_bytes`；加入時先找重複的 torrent（原本磁力連結要先向 peer 拿完 metadata 才發現重複）。
  - **和 qBittorrent 不同**：選資料夾用輸入路徑（App 沒有系統的檔案對話框，同「搬移儲存位置」）；tracker 沒有分層（tier），匯出時每個 tracker 自成一層。
  - **測試**：fork（不連網路：先認出重複、合併與不合併、自訂 tracker 不合併、私人不合併、匯出後雜湊值相同、tracker 與 web seed）；App 的引擎整合（預設不合併的說明、詢問、回答「是」後合併並記進資料庫、執行紀錄、匯出與同名檔案、資料夾不存在）、詢問框（Enter 的預設按鈕、否、私人）、設定保存與表單。截圖確認過深淺色主題（`--dialog merge-trackers`）。
- [x] **預先配置、.!qB 副檔名、.unwanted 資料夾**（2026-12-26；對照 qBittorrent「選項 → 下載」的 `checkPreallocateAll`、`checkAppendqB`、`checkUnwantedFolder`，`TorrentImpl::makeActualPath`、`handleFileCompleted`、`manageActualFilePaths`）：
  - **設定**：「設定 → 下載 → 磁碟上的檔案」三個選項，預設都關閉（同 qBittorrent）。存在資料庫的設定（`preallocation`、`append_extension`、`unwanted_folder`），啟動時交給引擎（`SessionOptions::disk`）。
  - **.!qB**：還沒下載完的檔案在磁碟上叫「名稱.!qB」，檔案一下載完就改回原本的名稱（同 qBittorrent：大小 0 的檔案不加）。
  - **.unwanted**：沒勾選下載的檔案放在同一個資料夾底下的「.unwanted」裡；之後勾選就搬回來，資料夾空了就刪掉。
  - **馬上生效**：按「完成」後，副檔名和 .unwanted 的改變馬上套用到所有 torrent 的檔案（同 qBittorrent）。預先配置在下次開始 torrent 或勾選檔案時生效。
  - **fork**（`storage::DiskOptions`、`FileNaming`）：`TorrentStorage` 多了 `set_file_naming`（檔案開著也能改名）與 `preallocate`。檔案系統的儲存開啟時找四種可能的名稱，所以重新啟動後接著用；搬移儲存位置與「刪除檔案」也會處理四種名稱和 .unwanted 資料夾。預先配置在 Linux 用 `posix_fallocate`（參考 libtorrent `file.cpp`），其他平台設定檔案長度；Windows 不標記稀疏檔。
  - **和 qBittorrent 不同**：不下載的檔案 librqbit 仍會建立成 0 bytes 的空檔案（只是放在 .unwanted 裡）。
  - **測試**：fork 端對端測試（兩個本機 session：名稱、預先配置的區塊數、完成後去掉副檔名、切換開關、搬移儲存位置、勾選原本不下載的檔案、刪除檔案）；App 的引擎整合（從資料庫讀設定、加入停止的 torrent、關掉後改回原名）、設定保存、設定表單。截圖確認過深淺色主題。
- [x] **在標題列顯示速度、鎖定介面**（2026-12-02；對照 qBittorrent「檢視 → 在標題列顯示速度」「檢視 → 鎖定 qBittorrent」、`MainWindow::refreshWindowTitle`、`defineUILockPassword`／`unlockUI`、`base/utils/password.cpp`）：
  - **標題列**：勾選後標題是「[下載 12.4 MiB/s，上傳 1.2 MiB/s] qbt-rs 版本」（預設關閉，同 qBittorrent），單位跟著設定。
  - **鎖定**：「檢視 → 鎖定 qbt-rs」、Ctrl+L、工具列的鎖頭。還沒有密碼時先要求設定（至少 3 個字元，太短時在輸入框底下說明），設好就鎖。鎖住時整個視窗換成鎖定畫面（看不到列表與任何操作），有通知區域時縮進去（同 qBittorrent 藏起視窗）；快捷鍵都不作用，通知區域選單只剩「顯示」；開著的對話框保留，解鎖後還在；下載與做種照常。密碼錯時在輸入框底下說明並清掉輸入。兩個密碼欄都有「顯示密碼」。「檢視 → 鎖定密碼」可以設定新密碼或清除（清除的確認對話框預設按鈕是「取消」）。
  - **密碼**（`password.rs`，翻譯自 `password.cpp`）：PBKDF2-HMAC-SHA512、100000 次、16 位元組隨機 salt，存成「base64(salt):base64(key)」，格式同 qBittorrent 的 `Locking/password_PBKDF2`；比對用固定時間的比較。用 aws-lc-rs（已經是 TLS 的依賴，不用另外下載）。密碼雜湊與「鎖著」存在 `ui.json`，重新啟動仍然鎖著（同 qBittorrent `Locking/locked`）。
  - **和 qBittorrent 不同**：qBittorrent 只有在有通知區域時才能鎖（鎖了就藏起視窗）；這裡沒有通知區域也能鎖，視窗顯示鎖定畫面。鎖著時關閉視窗：有通知區域就縮進去，沒有就結束程式（qBittorrent 的「結束」要先輸入密碼）。
  - **測試**：雜湊與比對（和用 Python `hashlib` 另外算出的值比對）；App：還沒有密碼時先設定、太短不送出、不存明文、鎖住時快捷鍵與通知區域選單不作用、密碼錯／對、對話框保留、換密碼、清除時 Enter 是取消；通知區域選單鎖住時只剩「顯示」；標題列的速度。截圖確認過深淺色主題（`--dialog locked`、`--dialog lock-password`）。
- [x] **記錄檔**（2026-12-01；對照 qBittorrent「選項 → 行為 → 記錄檔」、`app/filelogger.cpp`、`Application` 的 FileLogger 設定）：
  - **設定**：「設定 → 行為 → 記錄檔」：把執行紀錄寫進檔案（預設開啟，同 qBittorrent）、資料夾（預設 `logs`，相對路徑放在資料目錄底下，頁面上顯示實際寫入的位置）、記錄檔超過幾 KiB 時改存成備份（預設 65，1～1024000）、刪除超過幾天／個月／年的備份（預設 1 個月，1～365）。存在 `ui.json`。用得到的欄位填錯時在底下說明，按「完成」也會擋下；停用的欄位不檢查。
  - **寫入**（`file_logger.rs`）：檔名 `qbt-rs.log`，一行一則「(I) 2026-12-01T10:00:00 - 訊息」（N／I／W／C 四種，本機時間，同 qBittorrent 的格式）；開啟時先寫入目前已有的紀錄；每秒（Tick）與結束前寫到磁碟（qBittorrent 是 2 秒）；檔案權限只有自己能讀寫。超過大小就改名成 `qbt-rs.log.bak`、`.bak1`…再開新的。勾著「刪除」時，啟動與每次按「完成」都從最舊的備份刪起，遇到還沒過期的就停。
  - **錯誤**：資料夾建不起來或檔案開不了時，執行紀錄寫一則嚴重錯誤（說明換一個資料夾），之後不寫檔案；寫入失敗（例如磁碟滿了）也一樣停止並說明（qBittorrent 不檢查寫入結果）。
  - **和 qBittorrent 不同**：檔名是 `qbt-rs.log`；mock 模式沒有資料目錄，不寫檔案。
  - **測試**：一行的格式、設定的 JSON 與範圍、寫入與備份、重新開啟接著寫、檔案權限、資料夾建不起來、只刪過期的備份（天／年／月）、全域的開啟／換資料夾／關閉；App 的設定表單（填錯不送出、停用的欄位不擋、存進 ui.json）。截圖確認過深淺色主題。App 測試時不開全域的記錄檔（其他測試同時在寫紀錄）。
- [x] **下載完成時寄電子郵件通知**（2026-11-30；對照 qBittorrent「選項 → 下載 → 電子郵件通知」、`Application::sendNotificationEmail`、`Net::SMTPClient`）：
  - **設定**：寄件人、收件人（「;」分開的各寄一封，「,」分開的同一封，同 qBittorrent）、SMTP 伺服器（「主機:連接埠」，沒寫連接埠用 25／STARTTLS 587／SMTPS 465）、加密（不加密／STARTTLS／SMTPS，預設 SMTPS 同 qBittorrent）、需要驗證（使用者名稱、密碼，可勾「顯示密碼」）。存在資料庫的設定；密碼同 qBittorrent 以未加密的方式儲存，設定頁有提醒。開啟時按「完成」會先檢查地址與伺服器格式。
  - **寄信**（`mail.rs`，翻譯自 `smtpclient.cpp`）：EHLO（不行再 HELO）、STARTTLS（伺服器沒有提供就不寄）、AUTH PLAIN／LOGIN、MAIL FROM／RCPT TO／DATA；標頭的中文用 `=?utf-8?b?…?=`、內文用 base64。TLS 用 rustls 加系統憑證（同 reqwest），沒有新增要下載的 crate（`tokio-rustls`、`rustls-platform-verifier`、`base64`、`gethostname` 都已經在 lockfile 裡）。在背景寄，結果寫進執行紀錄。
  - **內容**：同 qBittorrent：名稱、大小（要下載的部分）、儲存路徑（完成後要搬移的是搬移後的路徑）、下載花了多久。
  - **傳送測試郵件**：用設定頁上目前填的值寄（qBittorrent 用已套用的設定），寄送中按鈕停用，結果顯示在狀態列。
  - **和 qBittorrent 不同**：沒有 CRAM-MD5（伺服器只提供它時說明無法登入）；伺服器不支援我們的驗證方式時直接停止（qBittorrent 會略過驗證繼續）；內文 base64 每 76 字元換行（RFC 2045）；每封最多等 60 秒。
  - **測試**：本機假 SMTP 伺服器：分組寄送、標頭與內文、PLAIN／LOGIN、只有 CRAM-MD5、收件人被拒、要求 STARTTLS 但沒有提供、連不上、SMTPS 連到不加密的伺服器；引擎整合（真的下載完成後寄出，內容是搬移後的路徑）；App 的設定表單與測試郵件流程；設定保存。截圖確認過深淺色主題。
  - **沒有實測**：真的郵件服務（需要帳號密碼）與 TLS 成功的路徑（沒有本機憑證可以測；STARTTLS／SMTPS 的錯誤路徑有測）。
- [x] **自動從資料夾加入 torrent**（2026-11-29；對照 qBittorrent「選項 → 下載」的監視資料夾、`TorrentFilesWatcher`）：
  - **設定**：「設定 → 下載」可以加多個資料夾，每個有儲存到（留空用預設儲存路徑）、分類、包含子資料夾；存在資料庫的設定（JSON，qBittorrent 是 `watched_folders.json`）。路徑空白、不是完整路徑、重複、資料夾不存在時，該列底下即時說明，按「完成」也會擋下（同 qBittorrent `doSetWatchedFolder` 的檢查）。
  - **檢查**（`watch.rs`，翻譯自 `torrentfileswatcher.cpp`）：每 10 秒在背景執行緒看一次（`WATCH_INTERVAL`）。`.torrent` 讀得懂就直接加入（不顯示新增對話框）並刪除檔案；讀不懂的（可能還在寫入）之後再試，5 次以後改名成 `.qbt_rejected`。`.magnet` 一行一個磁力連結（最大 100 MiB），讀完刪除，看不懂的行寫進執行紀錄。包含子資料夾時，子資料夾裡的存到「儲存路徑／相對路徑」；本身也是監視資料夾的子資料夾跳過。
  - **新增來源**：新增 `AddSource::Bytes`（已經讀進來的 .torrent 內容）。檔案讀完就刪，引擎還在啟動、新增要排隊時也不必再讀一次檔案。
  - **和 qBittorrent 不同**：一律定時檢查（qBittorrent 本機資料夾用 `QFileSystemWatcher` 立刻知道）；每個資料夾只有儲存到、分類、包含子資料夾三個選項（qBittorrent 可以設定完整的新增參數）。
  - **測試**：掃描（加入並刪除、壞掉的 torrent 重試後改名、子資料夾與巢狀的監視資料夾）、檢查規則、JSON；App 的設定表單、每 10 秒一次、找到的直接加入並套用分類；引擎的設定保存與 bytes 來源。截圖確認過深淺色主題。
  - **已知限制**：同設定頁其他選項，iced 0.14 只有輸入框能用 Tab 移過去，「移除」「新增資料夾」按鈕與核取方塊要用滑鼠。
- [x] **下載完成後的動作**（2026-11-29；對照 qBittorrent「工具 → 下載完成後」、`Application::allTorrentsFinished`、`ShutdownConfirmDialog`、`Utils::OS::shutdownComputer`）：
  - **選項**：不做任何事、結束 qbt-rs、讓電腦睡眠、休眠、重新開機、關機（macOS 沒有休眠，同 qBittorrent）。選擇存在 `ui.json`。
  - **時機**：有 torrent 剛下載完，而且沒有其他還沒完成的（停止的、錯誤的不算），同 qBittorrent `hasUnfinishedTorrents`。
  - **確認**：倒數 15 秒的確認對話框，時間到就執行；預設按鈕是「取消」（Enter 是取消，不會因為按錯鍵就關機）；原本開著的對話框先收起來、取消後放回去；縮到通知區域時會把視窗打開。只有「結束」可以勾「不要再顯示」。電腦的動作做完一次就改回「不做任何事」，「結束」會保留（同 qBittorrent）。
  - **執行**（`power.rs`）：先保存介面設定、統計、累計時間，再交給系統：Linux 用 `systemctl suspend／hibernate／reboot／poweroff`（同樣經過 logind；qBittorrent 直接用 D-Bus），macOS 用 `osascript` 叫 System Events，Windows 用 `shutdown.exe` 與 `rundll32 powrprof.dll`（關機、重新開機前等 10 秒，同 qBittorrent），然後結束程式。系統不允許時，在狀態列與執行紀錄說明。
  - **安全**：測試時不會真的執行（`cfg(test)` 只記下來）；截圖用的 `--dialog auto-confirm` 是預覽，不倒數、按鈕也不會執行。
  - **沒有實測**：真的讓電腦睡眠、休眠、重新開機、關機（會影響這台開發機）；Windows、macOS 的命令只照文件寫，沒有執行過。
  - **測試**：各平台的命令、「還沒完成」的判斷；App 的選單、不做任何事時不確認、Enter 取消並放回原本的對話框、倒數結束後執行並改回不做任何事、「結束」的不再確認、預覽不會執行；設定的保存。截圖確認過深淺色主題。
- [x] **統計**（2026-11-27；對照 qBittorrent `StatsDialog`）：「檢視 → 統計…」（Ctrl+I，同 qBittorrent），每次輪詢更新。
  - **使用者統計**：歷來上傳量、歷來下載量（跨重新啟動累加，存在資料庫的設定，每 30 秒與結束程式前寫入，同 qBittorrent 的 AlltimeUL／AlltimeDL）、歷來分享率（兩者都有資料才算）、這次浪費的量、連線中的使用者。**Tracker 統計**：正在宣告的 tracker。
  - **浪費的量**：fork 新增 session 的 `wasted_bytes` 計數：取消後才收到的區塊、別的使用者已經完成的分塊的區塊，以及沒通過雜湊檢查的整個分塊（同 libtorrent 的 recv_redundant_bytes + recv_failed_bytes）。
  - **和 qBittorrent 不同**：沒有「快取統計」與「效能統計」（來自 libtorrent 的磁碟快取，librqbit 沒有）；歷來的量只計算 torrent 的資料，不含通訊協定的額外流量；「正在宣告的 tracker」是正在更新中的 tracker 數，不是 libtorrent 的宣告佇列。
  - **測試**：fork 的 `tests/e2e_wasted.rs`（做種端的檔案在檢查後被改壞，下載端的分塊沒通過雜湊檢查，算進浪費的量）；引擎整合（歷來的量從資料庫讀回來）；App 的選單、Ctrl+I、Enter 關閉。截圖確認過深淺色主題。
- [x] **Torrent 選項**（2026-11-27；對照 qBittorrent `TorrentOptionsDialog`）：torrent 列表右鍵選單的「Torrent 選項…」（在分類、標籤之後，同 qBittorrent），一次改一個或多個 torrent。
  - **欄位**：儲存到、「未完成的 torrent 放在另一個路徑」、分類、上傳／下載速率限制（KiB/s，0 不限制）、分享限制（同「分享限制…」對話框）、這個 torrent 停用 DHT／PeX／LSD、依順序下載、先下載第一和最後一塊。
  - **多選**：選取的 torrent 值都一樣的欄位才預先填，不一樣的留空、核取方塊標「（不一致）」；按「確定」時只套用改過的欄位（同 qBittorrent `m_initialValues`）。私人 torrent 不能改 DHT／PeX／LSD。
  - **位置**：新指令一次設定儲存路徑與未完成的路徑：還沒下載完而且有另一個路徑的放在那裡、完成後搬到儲存路徑（qBittorrent `adjustStorageLocation`），其他的搬到儲存路徑。
  - **DHT／PeX／LSD**：fork 的 `Session::set_peer_discovery`（開關放在 `PeerSources`），執行中也生效：停用時 DHT／LSD 的查詢在下一個使用者出現時結束、PeX 的訊息不再處理；恢復時另外開始查詢。設定存在 SQLite（資料庫第 10 版），重新啟動後再套用。
  - **和 qBittorrent 不同**：沒有「自動 torrent 管理」（qbt-rs 的分類沒有儲存路徑）；速率限制是輸入框，沒有滑桿。
  - **測試**：fork 的 PeX 端對端測試加上「只對這個 torrent 停用」；`PeerSources` 的開關；引擎整合（停用 DHT／PeX 存進快照、已下載完的直接搬到儲存路徑、相對路徑錯誤）；App 的不一致欄位、只套用改過的、位置的檢查、選單項目。DHT 與 LSD 在這台沒有測試環境，沒有端對端測試。截圖確認過深淺色主題。
- [x] **內容配置與停止條件**（2026-11-27；對照 qBittorrent `TorrentContentLayout`、`Torrent::StopCondition`）：新增對話框多了「內容配置」與「停止條件」，預設值在「設定 → 下載」。
  - **內容配置**：原始（多檔案的 torrent 放在以它命名的資料夾）、建立子資料夾（單一檔案的也放進資料夾，名稱是檔名去掉副檔名，同 qBittorrent `addRootFolder`）、不建立子資料夾（多檔案的直接放在儲存路徑）。fork 新增 `AddTorrentOptions::content_layout`；`ManagedTorrent::content_root` 從實際的位置判斷 torrent 自己的資料夾，所以儲存路徑的顯示與「搬移儲存位置」在三種配置下都正確，重新啟動後也是。
  - **停止條件**：無、收到 metadata 時、檔案檢查完成時。「收到 metadata 時」：librqbit 新增磁力連結時會先拿到 metadata 才加入，所以等於加入後不要開始；.torrent 檔沒有這個選項（同 qBittorrent：已經有 metadata 時拿掉，預設是它的話改成不開始）。「檔案檢查完成時」：第一次檢查完就停止，並寫進執行紀錄。「加入後立即開始」沒勾時停止條件停用。
  - **順帶修正**：單一檔案的 torrent（和不建立子資料夾的）儲存路徑原本會多一個結尾的斜線（`…/下載/`）。
  - **和 qBittorrent 不同**：資料夾名稱只去掉最後一個副檔名（`a.tar.gz` 變 `a.tar`；qBittorrent 用 MIME 資料庫，會變 `a`）。「檔案檢查完成時」等待中的狀態只在這次執行有效，重新啟動前還沒檢查完的不會停止。如果儲存路徑剛好以單一檔案的檔名（去掉副檔名）結尾，會被當成「建立子資料夾」。
  - **測試**：fork 的 `tests/e2e_content_layout.rs`（單一／多檔案 × 三種配置的位置與儲存路徑、兩種配置的搬移）；引擎整合（不建立子資料夾、檢查完就停止、.torrent 檔的「收到 metadata 時」）；設定的存取；新增對話框的預設值與送出。截圖確認過深淺色主題。
- [x] **Tracker 分頁的編輯**（2026-11-26；對照 qBittorrent `TrackerListWidget`、`TrackersAdditionDialog`）：
  - **選取**：Tracker 分頁的列可以選取（點一下、Ctrl／Shift 多選）；分頁有焦點時 ↑↓／Home／End 移動、Shift 延伸（←→ 照樣切換分頁）。使用者分頁和 Tracker 分頁共用同一套選取邏輯（`ListSelection`）。
  - **選單**（右鍵或 Menu 鍵／Shift+F10）：「新增 tracker…」；有選取時「編輯 tracker 網址…」（F2）、「移除 tracker」（Delete，同 qBittorrent 不另外確認）、「複製 tracker 網址」（Ctrl+C）；torrent 沒有停止時「對選取的 tracker 強制重新宣告」與「對全部強制重新宣告」。沒有 tracker 的 torrent 也可以按右鍵新增。
  - **新增 tracker**：一行一個，也可以輸入網址下載 µTorrent 相容的清單（用「一般用途」的 proxy 設定），接在現有內容後面。只接受 http://、https://、udp://（引擎支援的），已經有的不重複加入。**編輯**：新網址已經在清單裡時不改（同 qBittorrent）。
  - **引擎**：fork 新增 `Session::set_trackers`、`reannounce_trackers` 與 `ManagedTorrent::trackers`。執行中新增的 tracker 馬上開始宣告（原本沒有 tracker 的 torrent 也會另外開始），移除的在下一次宣告前停止、馬上從清單消失；重新宣告可以只針對選取的 tracker。
  - **保存**：librqbit 重新啟動時用 torrent 檔裡的 tracker，所以改過的清單存在 SQLite（資料庫第 9 版），啟動後再設定一次（同 HTTP 來源）。改動也寫進執行紀錄。
  - **和 qBittorrent 不同**：引擎不分層級（qBittorrent 用空行分層級），新增的都在同一層；沒有 DHT／PeX／LSD 那三列。重新啟動後，原本 torrent 檔裡、已經被移除的 tracker 在改回清單前可能先宣告一次。
  - **測試**：fork 的 `tests/e2e_edit_trackers.rs`（本機假 tracker：執行中新增並靠它下載完成、再新增一個、只對選取的重新宣告、移除後不再宣告、加回來）；引擎整合（新增、格式錯誤、編輯成重複的、移除，重新啟動後還是改過的清單）；App 的選取、鍵盤、選單內容（停止時沒有重新宣告）、F2 編輯、Delete 移除、新增對話框的驗證與下載清單。截圖確認過深淺色主題。
- [x] **保存介面設定**（2026-11-26；對照 qBittorrent 存在 qBittorrent.ini 的介面設定）：原本主題、單位、工具列等每次啟動都回到預設，現在存在資料資料夾的 `ui.json`（`ui_state.rs`），下次啟動還原。
  - **保存的項目**：主題、大小單位、減少動態效果、工具列／狀態列／篩選側欄／詳細面板的顯示、關閉視窗縮到通知區域、執行紀錄的「顯示」與訊息類型、列表的欄寬與顯示的欄、排序（主要與次要）、列表與詳細面板的比例、詳細面板的分頁、視窗大小、記錄檔的設定（2026-12-01）、在標題列顯示速度與鎖定密碼（2026-12-02）。
  - **時機**：每秒檢查一次，有變才寫；結束程式前也會寫。先寫暫存檔再改名，不會留下寫到一半的檔案。
  - **讀取**：每一項各自檢查，缺少、看不懂或超出範圍的用預設值（例如太窄的欄改成最小寬度、名稱欄一定顯示、太小的視窗不採用），壞掉的檔案當作沒有。
  - **命令列優先**：`--theme`、`--size`、`--tab` 有指定時蓋過保存的值。mock 模式（`--seed`、`--mock-count`）不讀也不存，截圖不受影響。
  - **和 qBittorrent 不同**：只存視窗大小、不存位置（Wayland 不能指定視窗位置）；欄位的順序不能調整，所以也不存順序；側欄寬度是固定的。
  - **測試**：存取、壞掉或超出範圍的值、檔案讀寫；App 改設定 → 每秒保存 → 「重新啟動」讀回來、結束前保存、命令列主題優先。
- [x] **執行紀錄**（2026-11-26；對照 qBittorrent `base/logger`、`gui/executionlogwidget`、`gui/log/`）：
  - **紀錄**（`log.rs`，翻譯 `Logger`）：一般、資訊、警告、嚴重四類，以及被擋下或封鎖的 IP，各自保留最近 20000 筆（`MAX_LOG_MESSAGES`）。
  - **記下的事**（對照 qBittorrent 的 `LogMsg`）：
    - 啟動時的設定（DHT、LSD、PeX、匿名模式、加密、UPnP、監聽埠）；
    - 新增、開始、停止、移除、下載完成、搬移（含完成後搬到儲存路徑）；
    - 執行外部程式（實際的命令）、分享限制達到後的動作；
    - IP 過濾檔的讀取結果、手動封鎖、自動新增 tracker 清單的更新；
    - RSS 的下載與解析結果、符合自動下載規則的文章；
    - 所有顯示給使用者的引擎錯誤（警告）。
  - **封鎖的 IP**：fork 新增 `Session::take_blocked_peers`（對應 libtorrent 的 `peer_blocked_alert`），回報被 IP 過濾擋下的連入、連出，以及換了過濾規則後被中斷的連線。
  - **分頁**：「檢視 → 執行紀錄 → 顯示」開啟（預設關閉，同 qBittorrent），Alt+4 切換過去；同一個子選單勾選要顯示的訊息類型。分頁裡有「一般」與「封鎖的 IP」，最新的在最上面，只畫看得見的列。類型用圖示＋文字＋顏色（警告琥珀、嚴重紅）。
  - **操作**：點選、Ctrl／Shift 多選，↑↓／Home／End／PageUp／PageDown 移動，←→ 換分頁；右鍵或 Menu 鍵開選單：「複製」（Ctrl+C，有選取時才有）與「清除」（只清掉畫面上的，同 qBittorrent）。
  - **和 qBittorrent 不同**：時間、類型、訊息分三欄（qBittorrent 是「時間 - 訊息」一行）；寫到檔案見上面的「記錄檔」（2026-12-01）。「顯示」與勾選的類型會保存（2026-11-26 起，見下面的「保存介面設定」）。mock 會放幾則示範紀錄。
  - **測試**：紀錄的編號與上限、類型篩選、選取與複製；fork 的 IP 過濾端對端測試加上三種回報；引擎整合測試檢查新增、完成、搬移、外部程式、封鎖都有寫進紀錄；App 的開關、Alt+4、篩選、鍵盤、選單、清除。截圖確認過深淺色主題。
- [x] **使用者分頁的右鍵選單**（2026-11-26；對照 qBittorrent `PeerListWidget::showPeerListMenu`、`PeersAdditionDialog`）：
  - **選取**：使用者分頁的列可以選取（點一下、Ctrl 加選、Shift 範圍，同 qBittorrent 的多選）；分頁有焦點時 ↑↓／Home／End 移動選取、Shift 延伸（←→ 照樣切換分頁）。換 torrent 或換分頁時清掉選取。
  - **選單**（右鍵，或 Menu 鍵／Shift+F10）：「新增使用者…」「複製 IP:連接埠」（Ctrl+C）、「永久封鎖使用者…」（Delete）。快捷鍵同 qBittorrent。
  - **新增使用者**：一行一個「IPv4:連接埠」或「[IPv6]:連接埠」（解析照 qBittorrent `PeerAddress::parse`），格式錯誤時說明哪一行不對。私人、檢查中、佇列中的 torrent 不能新增（同 qBittorrent）；另外已停止的也不行（引擎要在執行中才能連線）。fork 新增 `ManagedTorrent::connect_peer`（同 libtorrent 的 `connect_peer`）。
  - **永久封鎖**：確認後加到「設定 → 連線 → 手動封鎖的 IP 位址」，已經連上的馬上斷線（沿用 IP 過濾的 `Session::set_ip_filter`）。
  - **複製**：照列表順序一行一個，IPv6 加中括號（同 qBittorrent）。
  - **和 qBittorrent 不同**：已經看過的位址（例如連線過又斷線的）不會再連一次，librqbit 只連新的位址；選單項目停用時沒有說明原因的 tooltip（從選單選「新增使用者…」時會在狀態列說明）；用鍵盤開啟的選單位置是依版面估計的。
  - **測試**：位址解析；fork 的 `tests/e2e_connect_peer.rs`（沒有 tracker 與 DHT，只靠 `connect_peer` 下載完成；已知的位址、停止的 torrent）；引擎整合（新增使用者、封鎖不重複、停止後不能新增）；App 的選取、鍵盤、選單、封鎖確認、新增對話框的驗證。截圖確認過深淺色主題。另外修正 fork 的 `test_session_limit_can_skip_lan_peers` 在整套測試一起跑時偶爾失敗（限速器一開始的突發量落在量測區間裡）：先等 1 秒再量。
- [x] **下載設定**（2026-11-24；對照 qBittorrent「選項 → 下載」）：設定頁新增「下載」頁（在行為之後，`--settings-page downloads`）。
  - **新增 torrent 時**：「開啟 .torrent 檔或連結時顯示新增對話框」（預設開啟，同 qBittorrent；命令列帶進來的多個檔案逐一顯示，原本是直接加入）、「加入後不要開始下載」、「加入後刪除 .torrent 檔」與「取消加入的也刪除」（qBittorrent `TorrentFileGuard` 的三種模式；只刪副檔名是 .torrent 的檔案，取消時只刪開啟的那個檔案，使用者改過路徑就不刪）。
  - **儲存位置**：預設儲存路徑可以在設定裡改（原本只能用 `--download-dir`；改過之後以設定為準），狀態列的可用空間跟著它。「未完成的 torrent 放在另一個路徑」（預設是儲存路徑底下的 temp，同 qBittorrent）：下載中放在那裡，第一次下載完成時用 fork 的 `move_storage` 搬到儲存路徑（資料庫第 8 版記住要搬去哪裡，重新啟動後照樣搬）；列表的「儲存路徑」顯示完成後的位置、「未完成的路徑」顯示目前的位置。
  - **排除的檔名**（翻譯 qBittorrent `applyFilenameFilter`）：萬用字元一行一個、不分大小寫，比對檔名和上層的資料夾名稱（含多檔案 torrent 自己的資料夾）；「沒有副檔名的檔案也不下載」。同 qBittorrent 只在沒有指定檔案時套用：在新增對話框讀取了檔案清單的，以勾選的為準。fork 新增 `AddTorrentOptions::excluded_file_names`，磁力連結拿到 metadata 後才套用。
  - **執行外部程式**（`autorun.rs`，翻譯 qBittorrent `runExternalProgram`）：新增時、下載完成時（搬到儲存路徑之後才執行）。變數 %N %L %G %F %R %D %C %Z %T %I %J %K %M 同 qBittorrent；命令列先切成參數再代換變數，不經過 shell，torrent 名稱不會造成命令注入。
  - **和 qBittorrent 不同**：沒有自動監視資料夾、完成時寄送電子郵件、預先配置磁碟空間、未完成的檔案加 .!qB 副檔名、「.unwanted」資料夾、內容配置與停止條件、重複加入時合併 tracker、備份 .torrent 檔（這些之後都補上了，見上面；qBittorrent 新版已經拿掉「複製 .torrent 檔到資料夾」，改成右鍵「匯出 .torrent」）；外部程式在 Windows 也用同一套切法，沒有「顯示主控台視窗」。不下載的檔案 librqbit 仍會建立成 0 bytes 的空檔案（原本「不下載」就是這樣），qBittorrent 不會建立。未完成的路徑開啟時，儲存路徑裡已經有的檔案不會被找到（qBittorrent 兩個地方都會找）。
  - **測試**：外部程式的切法與變數代換（含 `%%N` 與名稱裡的 shell 符號）、真的執行；fork 的 `tests/e2e_excluded_files.rs`（大小寫、資料夾、沒有副檔名、明確的檔案清單優先、全部排除）；引擎整合測試用真的 librqbit 走過「放在未完成的資料夾 → 完成 → 搬到儲存路徑 → 執行外部程式」、加入後刪除 .torrent 檔、排除的檔案沒有資料；設定的存取、設定頁表單、命令列開啟的檔案逐一顯示對話框與取消時刪除。截圖確認過深淺色主題。
- [x] **速度設定**（2026-11-24；對照 qBittorrent「選項 → 速度」）：設定頁新增「速度」頁（在連線之後，`--settings-page speed`）。
  - **全域與替代速率限制**：上傳、下載各一組，單位 KiB/s，0 表示不限制（原本只能從狀態列輸入）。
  - **排程替代速率限制**（`model/speed_schedule.rs`，翻譯 qBittorrent `bandwidthscheduler.cpp`）：從、到（24 小時制）、哪幾天（每天、平日、週末、星期一～日，存檔值同 qBittorrent 的 `Scheduler::Days`）；預設 08:00～20:00、每天、關閉。結束早於開始表示跨過午夜，算在開始的那一天。只在進出時段時切換，中間在狀態列手動切換的會保留到下一次進出；剛開啟排程時馬上依目前的時段設定一次（同原版的 `start()`）。引擎每次輪詢時用當地時間檢查（原版每 30 秒）。
  - **速率限制的套用範圍**：「套用到 μTP 連線」「套用到區域網路的 peer」（預設都開啟，同 qBittorrent）。fork 新增 `Session::set_rate_limit_scope`，關閉時這些 peer 的上傳與下載不受全域限制（個別 torrent 的限制照樣有效）；區域網路的範圍照 libtorrent `is_local`（10/8、172.16/12、192.168/16、100.64/10、169.254/16、loopback、IPv6 的 fe80::/10、fec0::/10、fc00::/7）。
  - **和 qBittorrent 不同**：沒有「速率限制包含傳輸的額外負擔」，因為引擎只計算 torrent 的資料。
  - **測試**：排程規則（白天、跨午夜、星期、只在進出時切換）、設定的存取、設定頁表單（格式錯誤不送出）；fork 的 `is_local_network` 單元測試與端對端測試（全域上傳限 32 KiB/s 時，區域網路的 peer 改成不受限制後幾秒內下載完）。截圖確認過深淺色主題。
- [x] **里程碑 6**（已驗收，2026-12-26）：RSS、搜尋。
  - [x] RSS 閱讀器與自動下載的核心（`app/src/rss/`，對照翻譯 qBittorrent `src/base/rss`，各檔頭保留原作者版權）：
    - **解析**（`parser.rs`）：RSS 2.0 與 Atom，規則照 `rss_parser.cpp`，例如種子網址的取法、文章識別碼的順序、lastBuildDate 沒變就不重讀；RFC 2822 日期解析照原版（移植自 KDElibs）。XHTML 具名實體表由原版轉出。用 quick-xml 依 XML 宣告解碼，Big5、GB2312 的 feed 也讀得懂。
    - **feed 與資料夾**（`session.rs`）：以反斜線分隔的路徑、名稱還是網址時抓到標題自動改名、每個 feed 最多保留 N 篇（預設 50）、沒有日期的文章補時間，都照 `rss_feed.cpp`／`rss_session.cpp`。
    - **自動下載規則**（`rule.rs`）：比對順序照 `rss_autodownloadrule.cpp`：忽略天數 → 必須包含 → 不能包含 → 集數篩選（`1x2;8-15;20-;`）→ 智慧集數篩選（含 REPACK／PROPER）。萬用字元轉換照 Qt 的 `wildcardToRegularExpression`；Qt 原始碼不在 ref 裡，依文件重寫並寫測試。正規表示式改用 Rust 的 regex crate，不支援回溯參照與環視的樣式會當成不符合。
    - **排程與下載**（`mod.rs`、`fetch.rs`）：預設每 30 分鐘更新，每個 feed 可以另設間隔；同一個網站的兩次抓取至少間隔 2 秒；用 reqwest（rustls）下載，上限 10 MiB。下載失敗的原因寫成「發生什麼事＋怎麼處理」。
    - **存放**（`store.rs`）：資料資料夾的 `rss.sqlite`，和 torrent 的資料庫分開，mock 模式不存檔。
    - **預設值**：照 qBittorrent，RSS 分頁、定時抓取、自動下載預設都是關閉的。
  - [x] RSS 分頁（`ui/rss.rs`、`app/rss_page.rs`）：
    - **開啟與切換**：「檢視 → RSS 閱讀器」開啟後，主視窗多一列分頁（傳輸／RSS，Alt+1／Alt+3）。
    - **版面**：照 `rsswidget.ui`：上排按鈕，左邊 feed 樹（固定的「全部」「未讀」、未讀數、更新中／失敗的圖示與原因），中間文章列表（未讀有圓點＋Medium 字重、標題篩選），右邊文章內容。文章的 HTML 轉成純文字顯示，不執行腳本、不載入外部資源。
    - **操作**：換文章時把前一篇標為已讀；雙擊或 Enter 開啟「新增 torrent 連結」對話框並填好網址。feed 與文章都有右鍵選單，項目照 qBittorrent，也能用 Menu 鍵／Shift+F10 開啟。F6 切換兩個列表的焦點，F2 重新命名、Delete 刪除（先確認）。F5 更新是本專案加的。
    - **設定**：設定頁新增 RSS 區塊（抓取、間隔、文章數、自動下載、REPACK），內容變多後改成可以捲動。
    - **測試**：解析、日期、規則、合併、存放、排程、下載（本機 HTTP 伺服器）、介面操作，共 38 個測試。截圖確認過深淺色主題與兩個右鍵選單的位置。
  - [x] RSS 下載器（自動下載規則編輯器，`ui/rss_rules.rs`、`app/rss_rules.rs`）：
    - **開啟**：RSS 分頁的「RSS 下載器…」按鈕，或「工具 → RSS 下載器…」（選單是本專案加的，鍵盤用 Alt+T 也開得到）。
    - **版面**：照 `automatedrssdownloader.ui`。左邊是規則清單（勾選＝啟用，新增、刪除、改名、複製）；中間是規則內容：優先度、正規表示式、必須包含／不能包含、集數篩選、智慧集數篩選、略過天數、上次符合、清除已下載的集數，以及 Torrent 參數（分類、儲存位置、加入後開始或停止）；再來是「套用到這些 feed」；右邊即時預覽「符合的 RSS 文章」。
    - **欄位說明與檢查**：原版的 tooltip 說明改成直接顯示在欄位下面。樣式或集數格式有誤時，欄位下面顯示警告圖示＋說明。
    - **存檔時機**：同原版，換規則、新增／刪除／改名／複製、關閉時存檔，存檔後馬上對未讀文章重新套用規則。複製的規則預設停用，並清掉已下載的集數與上次符合的時間。
    - **鍵盤**（輸入框以外）：↑↓ 移動、←→ 切換規則清單與 feed 清單（焦點框）、空白鍵勾選、F2 改名、Delete 刪除；Ctrl+N 新增是本專案加的。
    - **多選**：Ctrl＋按、Shift+↑↓、Ctrl+A；選了多條時可以一起刪除、清除已下載的集數、匯出，內容不能編輯（同原版）。
    - **匯入／匯出**：qBittorrent 的 JSON 格式（`exportRules`／`importRulesFromJSON` 的鍵名，同名規則會被取代）；舊的 .rssrules 二進位格式不支援。路徑直接打在對話框底部（iced 沒有檔案對話框）。
    - **和原版的差異**：名稱輸入與刪除確認放在對話框裡的一列；開啟時先選第一條規則。
    - **測試**：新增、同名檢查、預覽、關閉時存檔與自動下載、複製／改名／刪除、鍵盤操作；截圖確認過深淺色主題。
  - [x] 2026-11-22 補上：
    - **Feed 選項**（feed 的右鍵選單，對照 qBittorrent 的 RSSFeedDialog）：網址與這個 feed 自己的更新間隔（秒，0＝用設定裡的預設），改間隔時下次更新時間跟著調整（同 `Session` 的 refreshIntervalChanged）。
    - **網站圖示**：同 qBittorrent `Feed::downloadIcon`，feed 第一次更新成功後下載 `網站/favicon.ico`，存成資料資料夾 `rss-icons/<uid>.ico`。iced 的點陣圖要另外開 image 功能，這裡自己解碼 ICO（PNG 或 1／4／8／24／32 位元 BMP）與 PNG，縮成 16×16 再轉成 SVG 顯示。
    - **搬移 feed**：qBittorrent 用拖放；iced 沒有拖放，改成右鍵選單的「移到資料夾…」（鍵盤也能用）。
  - [x] 搜尋引擎（`app/src/search/`、`app/search_page.rs`、`ui/search.rs`、`ui/search_plugins.rs`，對照 qBittorrent `src/base/search` 與 `src/gui/search`）：
    - **nova3**：qBittorrent 的 Python 腳本不翻譯，原封不動內嵌在執行檔（`app/assets/nova3`，BSD 授權），啟動時寫到資料資料夾的 `nova3/`，磁碟上的版本比較舊才覆蓋。需要 Python 3.13 以上（同 qBittorrent）；找不到或版本太舊時，搜尋分頁會說明原因。
    - **搜尋**：`python -I -Xutf8=1 nova2.py <外掛> <分類> <關鍵字…>`，逐行解析結果（`SearchHandler::parseSearchResult`），三分鐘逾時；停止或關閉分頁時結束 Python 程序。
    - **下載結果**：磁力連結直接開啟「新增 torrent 連結」對話框；其他網址先用外掛的 `nova2dl.py` 下載 .torrent，再開啟「新增 torrent 檔案」對話框。
    - **搜尋分頁**：「檢視 → 搜尋引擎」開啟（Alt+2），上方是關鍵字、分類、外掛、搜尋／停止、搜尋外掛…，每次搜尋一個結果分頁（Ctrl+W 關閉）。篩選照 `SearchSortModel`：只看名稱符合的、種子下限、大小範圍；點表頭排序。鍵盤：Ctrl+F 跳到關鍵字、Enter 搜尋、↑↓ 選結果、Enter 下載。
    - **搜尋外掛對話框**：「搜尋外掛…」或「工具 → 搜尋外掛…」開啟。可以啟用／停用、移除，或從網址、本機 .py 檔安裝；同名而且版本不比較新時不安裝，nova2 認不得的外掛不保留。也有著作權提醒與外掛網站連結。
    - **測試**：結果行、`--capabilities` XML、版本比較、篩選與排序，以及用假外掛實際執行 nova2.py、nova2dl.py 的端對端測試（這台的 Python 3.14）；介面的切換、鍵盤、無法搜尋時的說明。截圖確認過深淺色主題。
    - **2026-11-22 補上**：
      - **搜尋紀錄**：同 qBittorrent 的 `SearchUI/History.txt`，預設 50 筆；qBittorrent 是輸入框的自動完成，iced 沒有，改成輸入框旁的下拉選單。
      - **保存分頁**（`Session.json` 與每個分頁的結果檔）：同原版預設關閉，在設定頁開啟。
      - **檢查外掛更新**：外掛對話框的「檢查更新」，下載外掛網站的 versions.txt，有新版就直接重新安裝（同 PluginSelectDialog）。
      - **proxy**：設定頁可以填搜尋外掛用的 proxy，HTTP 給 `http_proxy`／`https_proxy`，SOCKS 給 nova3 的 `qbt_socks_proxy`（同 `applyProxySettings`；qbt-rs 還沒有全域 proxy 設定）。
      - **鍵盤**：Ctrl+↑↓ 換分類、Ctrl+Shift+↑↓ 換外掛（iced 的下拉選單不能用鍵盤操作）。
    - **沒有實測**：真正的公開搜尋外掛（需要連網並安裝第三方外掛）。

### 已查證、和原始計畫不同的地方

- **表格元件**：`iced_table 0.14.0` 與 `iced_table2 0.14.2` 都會為每一列建立元件，沒有只畫可見列的機制（已讀兩者的 `src/lib.rs`）。因此 torrent 列表改為自行實作（`ui/torrent_table.rs`），只建立可見範圍內的列。
- **系統主題**：iced 0.14 內建 `iced::system::theme()` 與 `theme_changes()`，可以跟隨系統深淺色，不需要另外的 crate。
- **等寬數字**：iced 0.14 的 `Font` 沒有 OpenType feature 欄位，無法啟用 Noto Sans TC 的 tabular figures，數字欄改用 JetBrains Mono。
- **省略號**：iced 0.14 的文字元件沒有省略號功能，改用字元寬度估計來截斷（`ui/widgets.rs` 的 `ellipsize`），這是估計值，不是精確量測。
- **選單列**：`iced_aw 0.14.1` 的 `MenuBar` 會在每次重建介面時，把「有下拉選單的項目」的狀態樹整個重設（`menu_tree.rs` 的 `Item::diff`），根項目的文字大多數時候畫不出來（用最小範例實測確認）。改為自行實作（`ui/menu_bar.rs`）：選單內容是資料，下拉選單疊在最上層，並支援 Alt+F／E／V／T／H、方向鍵、Enter、Esc。右鍵選單仍用 `iced_aw::ContextMenu`（它的 `diff` 寫法正確，但還沒實際點過確認）。
- **librqbit 新增 torrent 的編號衝突（已在 fork 修正）**：開啟續傳保存（JSON persistence）時，新 torrent 的編號是「已保存的最大編號 + 1」，兩個新增同時進行時會拿到同一個編號，第二個被誤判為 `AlreadyManaged`（「已經在清單裡」）而沒有加入。fork 的 `crates/librqbit/src/session.rs` 改成用原子計數器配號（檔頭有 Apache-2.0 §4 的修改說明），`backend/engine.rs` 的 `concurrent_adds_get_distinct_ids` 是回歸測試（拿掉修正會失敗）。
- **速率顯示**（使用者回報「速率上下差距過大」後查證）：librqbit 每 100 毫秒取一次單一 torrent 的速率樣本，但 `SpeedEstimator` 只留 5 筆，等於只平均 0.5 秒。改成在 qbt-rs 後端照 libtorrent `stat_channel::second_tick` 的算法自己算（`backend/rate.rs`）：每秒取一次累計位元組的差，指數移動平均（平均 × 4/5 + 這一秒 × 1/5），單一 torrent、整個 session 與剩餘時間都用它。
- **連線協定預設只用 TCP**：和 qBittorrent 的預設（TCP 和 μTP）不同。librqbit 的 uTP 還是實驗性的，上游 rqbit 的預設也只開 TCP，fork 已經把 `librqbit-utp` 改成 LEDBAT（見上面），但還沒有在公開網路上長時間實測。設定頁可以改成「TCP 和 μTP」，重新啟動後生效。另外，開發時用的 `cargo run` 是沒有最佳化的 debug 版本，實際使用請用 `cargo run --release`。
- **不做 Web UI**（2026-12-27 決定）：qBittorrent 的「選項 → Web UI」（遠端操作的網頁介面與 WebUI API）不實作，rqbit 內建的 web UI 也不開啟。qbt-rs 只做桌面程式。
- **對話框的 Esc**：輸入框有焦點時會吃掉 Esc（只用來取消焦點），`keyboard::listen` 收不到；對話框開著時另外用 `event::listen_with` 監聽所有 Esc，按一次就能關閉。
- **鍵盤焦點**：iced 0.14 只有 `text_input` 可以取得鍵盤焦點（按鈕不行）。鍵盤操作改由應用程式層處理：F6 在側欄／列表／詳細面板之間切換，有焦點的區塊與列會畫 2px 的 accent 焦點框。
