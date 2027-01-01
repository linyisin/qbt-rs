# qbt-rs

[![CI](https://github.com/linyisin/qbt-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/linyisin/qbt-rs/actions/workflows/ci.yml)

用 Rust 寫的原生桌面 BitTorrent 用戶端，介面與功能對齊 [qBittorrent](https://www.qbittorrent.org/)。

- 介面：[iced](https://iced.rs/) 0.14
- 引擎：[librqbit](https://github.com/ikatson/rqbit) 的 fork，補上了 qBittorrent／libtorrent 有、librqbit 原本沒有的功能
- 授權：[GPL-3.0-or-later](LICENSE)

![qbt-rs 主視窗（深色主題，假資料）](docs/images/main-dark.png)

<details>
<summary>淺色主題</summary>

![qbt-rs 主視窗（淺色主題，假資料）](docs/images/main-light.png)

</details>

## 功能

**介面**（版面照 qBittorrent：選單列、工具列、側欄篩選、torrent 列表、詳細面板、狀態列）

- 側欄依狀態、分類（含子分類）、標籤、tracker 篩選；每一區都有右鍵選單。
- torrent 列表有 qBittorrent 的 38 個欄位，可以排序、調整欄寬、隱藏欄位；只畫看得見的列，上千個 torrent 也不卡。
- 詳細面板：一般（含分塊圖）、Tracker、使用者、HTTP 來源、內容（檔案樹、優先度）、速度圖。
- 深色、淺色主題（預設跟隨系統）；內嵌繁體中文字型（Noto Sans TC）。
- 狀態同時用顏色、圖示與文字表示；對比度符合 WCAG AA；主要操作都能用鍵盤完成（快捷鍵沿用 qBittorrent）。
- 通知區域（系統匣）圖示、標題列顯示速度、介面鎖定密碼、執行紀錄與記錄檔、統計。

**下載**

- .torrent 檔、磁力連結、網址；新增前可以先選要下載的檔案。沒選的檔案不會建立在磁碟上（同 libtorrent 的 part file）。
- BitTorrent v1、v2、hybrid（BEP 52），包括純 v2 的磁力連結。
- 檔案優先度、依順序下載、先下載第一塊和最後一塊、內容配置、停止條件。
- 佇列與強制開始、分享限制（分享率、做種時間）、個別與全域限速、替代速率與排程。
- 強制重新檢查、搬移儲存位置、重新命名、分類、標籤、匯出 .torrent。
- 自動從資料夾加入、下載完成後執行外部程式、寄電子郵件通知、下載完成後關機／睡眠。
- 製作 torrent（v1、v2、hybrid）。

**網路**

- DHT、PeX、LSD、UDP／HTTP tracker（含 scrape 與 tracker 狀態）、web seed（BEP 19）。
- 協定加密（MSE/PE）、IPv6、UPnP／NAT-PMP、μTP（LEDBAT 壅塞控制）。
- SOCKS5／HTTP proxy、IP 過濾（.dat、.p2p、.p2b）、匿名模式、連線數上限。
- 顯示 peer 的國家／地區（DB-IP 免費資料庫）。

**遠端操作**

- 網頁介面（預設關閉）：用瀏覽器或手機操作，版面同桌面；相容 qBittorrent WebUI API v2，可以接支援它的工具。

**RSS 與搜尋**

- RSS 閱讀器（RSS 2.0、Atom）與自動下載規則，規則可以和 qBittorrent 互相匯入／匯出。
- 搜尋引擎：內建 Internet Archive，可以接 Jackett、Prowlarr（Torznab），或用 JSON 設定檔加入網站；不需要 Python。

## 狀態

qbt-rs 還在開發中。Windows、macOS、Linux 的執行檔在 [Releases](https://github.com/linyisin/qbt-rs/releases) 下載。

| 平台 | 狀態 |
|---|---|
| Linux | 主要的開發與測試平台（Wayland，CachyOS／COSMIC） |
| Windows、macOS 11 以後 | 每次修改都由 CI 在真的系統上建置、測試、安裝並開啟視窗；通知區域、右鍵選單等要用滑鼠的部分還沒有人實際操作過 |

自動測試涵蓋大部分功能，另外有一份要用滑鼠或真的網路才能確認的[手動檢查清單](docs/manual-checks.md)。各功能的進度與已知限制見[開發紀錄](docs/progress.md)。

## 安裝

從 [Releases](https://github.com/linyisin/qbt-rs/releases) 下載（執行檔沒有數位簽章，Windows 與 macOS 第一次開啟的步驟見[使用說明](docs/usage.md#安裝)）：

- **Windows**：`qbt-rs-<版本>-windows-x86_64.zip`，解壓縮後點兩下 `install.cmd`。
- **macOS**：`qbt-rs-<版本>-macos-universal.dmg`，把 qbt-rs 拖到「應用程式」。
- **Linux x86_64**：`qbt-rs-<版本>-linux-x86_64.tar.gz`，解壓縮後執行：

```sh
tar xf qbt-rs-<版本>-linux-x86_64.tar.gz
qbt-rs-<版本>-linux-x86_64/qbt-rs --install
```

**從原始碼建置**：需要 Rust 1.95 以上。Linux 不需要額外的系統套件；Windows 要 Visual Studio Build Tools 的 C++ 工作負載；macOS 要 Xcode Command Line Tools。

```sh
git clone --recurse-submodules https://github.com/linyisin/qbt-rs
cd qbt-rs
cargo build --release
target/release/qbt-rs --install
```

`--install` 會把 qbt-rs 裝到使用者自己的資料夾（不需要系統管理員權限），加上應用程式選單項目與圖示，並設成 .torrent 檔與磁力連結的預設程式（加 `--no-default` 就不改預設程式）。移除用 `qbt-rs --uninstall`，下載的檔案與資料都會保留。

## 使用

```sh
qbt-rs                               # 開啟主視窗
qbt-rs 某個.torrent "magnet:?xt=…"   # 啟動後直接加入
qbt-rs --help                        # 所有命令列選項
```

操作方式和 qBittorrent 相同。安裝的細節、預設值、命令列選項、資料存放的位置，見[使用說明](docs/usage.md)。

## 和 qBittorrent 的差異

- **網頁介面比較精簡**：可以從瀏覽器或 Sonarr 之類的工具操作 torrent，但網頁上還不能改程式的設定，也沒有 RSS 與搜尋（見[說明](docs/web-api.md)）。
- **拖放文字只支援 Wayland**：檔案在每個平台都可以拖進視窗；直接拖磁力連結或網址，在 Windows、macOS、X11 上還不行。
- **搜尋外掛不相容**：不能使用 qBittorrent 的 Python 外掛，改用 Torznab 與 JSON 設定檔（見[使用說明](docs/usage.md#搜尋引擎)）。

其他細節上的差異寫在[開發紀錄](docs/progress.md)各功能的「和 qBittorrent 不同」。

## 文件

| 文件 | 內容 |
|---|---|
| [docs/usage.md](docs/usage.md) | 使用說明：安裝、啟動、命令列選項、資料存放位置 |
| [docs/web-api.md](docs/web-api.md) | 網頁介面與 WebUI API：開啟方式、安全、支援的功能 |
| [docs/development.md](docs/development.md) | 開發者說明：架構、建置與測試、程式碼規範、授權規則、fork 維護、發佈檢查清單 |
| [docs/progress.md](docs/progress.md) | 開發紀錄：每個功能的做法、對照的原始碼、測試與已知限制 |
| [docs/manual-checks.md](docs/manual-checks.md) | 手動檢查清單 |
| [CLAUDE.md](CLAUDE.md) | 專案規範與設計系統 |
| [tools/lt-interop/README.md](tools/lt-interop/README.md) | 和 libtorrent 的互傳測試 |
| [tools/engine-bench/README.md](tools/engine-bench/README.md) | 和 libtorrent 比較引擎的效能 |

## 參與開發

見 [CONTRIBUTING.md](CONTRIBUTING.md) 與[開發者說明](docs/development.md)。

## 授權與致謝

qbt-rs 以 [GNU General Public License v3.0 或更新版本](LICENSE)釋出。

qbt-rs 參考或使用了下列作品，詳細的授權與用途見 [NOTICE](NOTICE)：

- [qBittorrent](https://github.com/qbittorrent/qBittorrent)（GPL-2.0-or-later）：介面與行為的規格；參考它改寫的檔案保留原作者的版權聲明。
- [libtorrent](https://github.com/arvidn/libtorrent)（BSD 3-Clause）：引擎功能的參考實作。
- [rqbit / librqbit](https://github.com/ikatson/rqbit)（Apache-2.0）：引擎骨架；fork 在 [linyisin/rqbit](https://github.com/linyisin/rqbit)，修改過的檔案都有修改說明。
- [Noto Sans TC](https://github.com/notofonts/noto-cjk)、[JetBrains Mono](https://github.com/JetBrains/JetBrainsMono)（SIL OFL 1.1）、[Lucide](https://github.com/lucide-icons/lucide) 圖示（ISC）。
- [DB-IP](https://db-ip.com/) 的 IP to Country Lite 資料庫（CC BY 4.0），執行時下載。

編進執行檔的 693 個 Rust 套件的授權全文收在 [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)。

qbt-rs 是獨立的專案，和 qBittorrent 專案沒有關係，也沒有得到它的認可。
