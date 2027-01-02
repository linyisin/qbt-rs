# 使用說明

這份說明介紹 qbt-rs 怎麼安裝、怎麼啟動、命令列選項，以及資料存放的位置。介面的操作和 qBittorrent 相同；qbt-rs 和 qBittorrent 不同的地方見 [README](../README.md#和-qbittorrent-的差異)。

## 安裝

三個平台都是把 qbt-rs 裝到使用者自己的資料夾，不需要系統管理員權限；執行檔在 [Releases](https://github.com/linyisin/qbt-rs/releases) 下載（Windows 與 macOS 從 v0.2.0 開始提供）。

### Windows

1. 下載 `qbt-rs-<版本>-windows-x86_64.zip`，解壓縮。
2. 點兩下 `install.cmd`（等於執行 `qbt-rs.exe --install`）。之後從開始選單開啟。

- 執行檔沒有數位簽章，Windows 可能顯示「Windows 已保護您的電腦」；確認檔案是從上面的網址下載的，再按「其他資訊 → 仍要執行」。
- 裝在 `%LOCALAPPDATA%\Programs\qbt-rs`。.torrent 檔與磁力連結的關聯寫在登錄檔的 `HKEY_CURRENT_USER`；已經有別的預設程式時，Windows 只允許使用者自己到「設定 → 應用程式 → 預設應用程式」改。
- 移除：「設定 → 應用程式」裡的 qbt-rs，或執行 `qbt-rs.exe --uninstall`。

### macOS（11 以後，Intel 與 Apple 晶片）

1. 下載 `qbt-rs-<版本>-macos-universal.dmg`，打開後把 qbt-rs 拖到「應用程式」。
2. 執行檔沒有 Apple 開發者簽章，第一次開啟會被擋下來：到「系統設定 → 隱私權與安全性」，在 qbt-rs 那一列按「強制打開」。

- 從原始碼建置的話，執行 `target/release/qbt-rs --install` 會裝到 `~/Applications/qbt-rs.app`；用 `--uninstall` 移除。
- 要把 .torrent 檔的預設程式改成 qbt-rs：在 Finder 對檔案按右鍵，選「取得資訊 → 開啟檔案的應用程式」。
- 快捷鍵的 Ctrl 換成 ⌘；移除是 delete 鍵，連檔案一起移除是 ⌘delete（同 qBittorrent）。

### Linux

**用發佈的執行檔**：下載 `qbt-rs-<版本>-linux-x86_64.tar.gz` 與 `SHA256SUMS`（glibc 2.35 以後的 x86_64 發行版都能執行）：

```sh
sha256sum -c SHA256SUMS --ignore-missing
tar xf qbt-rs-<版本>-linux-x86_64.tar.gz
qbt-rs-<版本>-linux-x86_64/qbt-rs --install
```

「瀏覽…」用的是桌面環境的檔案對話框（xdg-desktop-portal，GNOME、KDE、COSMIC 都有；沒有時用 zenity）。兩個都沒有的話，直接在欄位輸入路徑。

**從原始碼建置**（見 [development.md](development.md#建置)）：

```sh
cargo build --release
target/release/qbt-rs --install                # 安裝，並設成 .torrent 檔與磁力連結的預設程式
target/release/qbt-rs --install --no-default   # 安裝，但不改預設程式
```

安裝的檔案：

| 檔案 | 位置 |
|---|---|
| 執行檔 | `~/.local/bin/qbt-rs` |
| 應用程式選單項目 | `~/.local/share/applications/qbt-rs.desktop`（欄位照 qBittorrent 的 .desktop 檔，`Exec` 是安裝後的完整路徑） |
| 圖示 | `~/.local/share/icons/hicolor/<n>x<n>/apps/qbt-rs.png`（16～256 px） |
| 授權文件 | `~/.local/share/doc/qbt-rs/`（`LICENSE`、`NOTICE`、`THIRD_PARTY_LICENSES.md`） |
| 預設程式 | `~/.config/mimeapps.list`（照 freedesktop 規格寫入，移除時只拿掉 qbt-rs 的項目） |

- 安裝位置可以用 `PREFIX`（預設 `~/.local`）、`XDG_DATA_HOME`、`XDG_CONFIG_HOME` 改。
- 安裝的是執行 `--install` 的那一個執行檔，所以不一定要在專案資料夾裡執行。
- 視窗的 app_id（Wayland）／WM_CLASS（X11）是 `qbt-rs`，和 .desktop 檔同名，工作列才認得出是哪個程式。
- `~/.local/bin` 不在 `PATH` 裡時，安裝程式會提醒；從應用程式選單開啟不受影響。

**更新**：下載新版（或重新建置）後，用新的執行檔再執行一次 `--install`。qbt-rs 正在執行時也可以安裝，重新開啟後就是新版。

**移除**：`qbt-rs --uninstall`。下載的檔案與 qbt-rs 的資料（見下方「資料存放位置」）都會保留，不需要的話請自己刪除。

## 啟動

```sh
qbt-rs                                 # 開啟主視窗
qbt-rs 某個.torrent "magnet:?xt=…"     # 啟動後直接加入（同 qBittorrent）
```

- 同一個資料夾只會有一份 qbt-rs 在執行（同 qBittorrent）。已經有一份在執行時，再開一次會把命令列上的 .torrent 檔與磁力連結交給它；沒有參數的話就把它的視窗叫出來，然後結束。檔案管理員用 `file://` 網址傳來的檔案會轉成本機路徑。
- 用不同的 `--data-dir` 可以同時開兩份。
- 通知區域（系統匣）會顯示圖示。關閉視窗時縮到通知區域，繼續在背景下載（同 qBittorrent 的預設）；要結束請用「檔案 → 結束」或通知區域選單的「結束」。
- 結束時會等引擎把續傳資料寫完，請不要直接強制結束程式，否則最近下載的部分可能要重新檢查。

## 拖放

| 拖什麼 | 放在哪裡 | 結果 |
|---|---|---|
| .torrent 檔（可以多個） | 視窗的任何地方 | 新增 torrent，照設定逐一顯示新增對話框 |
| 磁力連結、網址，或含有它們的一段文字 | 視窗的任何地方 | 同上 |
| 其他檔案或資料夾 | 視窗的任何地方 | 開啟「製作 torrent」，用它當來源；有好幾個時只用第一個 |
| 任何檔案或資料夾 | 開著的「製作 torrent」對話框 | 換成這個來源 |
| RSS 的 feed 或資料夾 | 資料夾上；空白處或「全部」是最上層 | 搬到那裡。Esc 取消；也可以用右鍵選單的「移到資料夾…」 |

## 鍵盤

| 按鍵 | 做什麼 |
|---|---|
| Tab、Shift+Tab | 下一個、上一個按鈕、輸入框或選項；對話框開著時只在對話框裡移動 |
| 方向鍵、Home、End | 在同一組裡移動：工具列、分頁、表頭、選項、檔案清單 |
| Enter、空白鍵 | 按下按鈕；空白鍵勾選核取方塊，Enter 在對話框裡是預設按鈕 |
| ↑、↓ | 在下拉選單上：換成上一個、下一個選項（「內容」分頁的優先度用 ←、→，↑、↓ 換檔案） |
| 空白鍵、Alt+↓、F4 | 打開下拉選單的清單；↑、↓ 移動，Enter 選擇，Esc 關閉 |
| F6、Shift+F6 | 切換側欄、列表、詳細面板 |
| Esc | 離開按鈕，回到列表；在對話框裡是關閉 |
| Menu 鍵、Shift+F10 | 開啟右鍵選單 |

其他快捷鍵寫在選單與按鈕的說明文字上，大多和 qBittorrent 相同。

## 螢幕閱讀器

支援 NVDA、朗讀程式（Windows）、VoiceOver（macOS）與 Orca（Linux），不用另外設定；沒有在用時不會多花資源。

- 列表的每一列讀出名稱、狀態、進度、速率與剩餘時間；其他欄位在詳細面板。
- 速度圖讀出目前、最高與平均的速度。

## 預設值

| 項目 | 預設 | 怎麼改 |
|---|---|---|
| 下載資料夾 | 系統的「下載」資料夾（Linux 讀 XDG user-dirs） | `--download-dir`，或「設定 → 下載 → 預設儲存路徑」 |
| 監聽埠 | 第一次執行時隨機挑一個並記住；被占用時換一個再試（最多 5 次） | `--port`，或「設定 → 連線」。指定的埠被占用時不換，直接說明原因 |
| UPnP／NAT-PMP、DHT、LSD | 開啟 | `--no-upnp`、`--no-dht`、`--no-lsd`，或「設定 → 連線」「設定 → BitTorrent」 |
| 和 peer 連線用的協定 | TCP 和 μTP（同 qBittorrent） | 「設定 → 連線」改成「只用 TCP」，重新啟動後生效 |
| 協定加密（MSE/PE） | 允許加密（同 qBittorrent） | 「設定 → BitTorrent → 協定加密」，重新啟動後生效 |
| 通知區域圖示 | 顯示 | `--no-tray`：不顯示圖示，關閉視窗就結束 |

## 命令列選項

`qbt-rs --help` 會列出全部選項。

| 選項 | 說明 |
|---|---|
| `--download-dir <資料夾>` | 預設下載資料夾（設定頁改過預設儲存路徑之後，以設定為準） |
| `--data-dir <資料夾>` | qbt-rs 的資料庫與續傳狀態放在哪裡 |
| `--port <埠>` | 監聽外來連線的埠 |
| `--no-upnp`、`--no-dht`、`--no-lsd` | 這次執行不用 UPnP、DHT、區域網路使用者探索（優先於設定） |
| `--no-tray` | 不在通知區域顯示圖示 |
| `--theme <system\|light\|dark>` | 主題（預設用上次的設定，第一次是跟隨系統） |
| `--size <寬x高>` | 視窗大小，例如 `1280x800` |
| `--install [--no-default]`、`--uninstall` | 安裝、移除，見上方 |
| `--export-app <資料夾>` | （macOS）在資料夾裡產生 `qbt-rs.app` |
| `--skip-dialog` | 直接加入命令列上的 torrent，不顯示新增對話框 |
| `--add-stopped` | 命令列上的 torrent 加入後不要開始 |
| `--` | 後面的都是要加入的 torrent，不是選項 |
| `--export-icons <資料夾>` | 把應用程式圖示寫成 PNG 後結束（打包用） |
| `-h`、`--help` | 顯示說明 |

開發與截圖用的選項（`--backend mock`、`--seed`、`--screenshot` 等）見 [development.md](development.md#截圖與除錯用的啟動參數)。

## 資料存放位置

| 平台 | 位置 |
|---|---|
| Linux | `~/.local/share/qbt-rs`（`XDG_DATA_HOME`） |
| Windows | `%APPDATA%\qbt-rs` |
| macOS | `~/Library/Application Support/qbt-rs` |

裡面的內容：

| 檔案或資料夾 | 內容 |
|---|---|
| `qbt-rs.sqlite` | 分類、標籤、新增／完成時間、累計傳輸量、各種設定 |
| `session/` | librqbit 的續傳狀態（每個 torrent 的 .torrent 與已驗證的分塊） |
| `dht.json` | DHT 的路由表 |
| `ui.json` | 介面設定與版面（主題、欄寬、視窗大小等） |
| `web.json` | 網頁介面的設定（密碼與金鑰只存雜湊） |
| `logs/` | 記錄檔（「設定 → 行為 → 記錄檔」） |
| `GeoDB/` | IP 地理位置資料庫（開啟「解析 peer 的國家／地區」才會下載） |
| `search/`、`SearchUI/` | 搜尋來源（`sources.json`，含 Torznab 的 API 金鑰）與搜尋紀錄 |
| RSS 相關 | feed、文章、自動下載規則與網站圖示 |

下載資料夾裡，只選部分檔案的 torrent 會多一個隱藏檔 `.<info hash>.parts`：沒選的檔案不會建立，但它們和選了的檔案共用的 piece 資料存在這裡（格式同 libtorrent 的 part file）。之後勾選那些檔案時，資料會搬進檔案裡。

## 網頁介面

在「設定 → 網頁介面」設定密碼並啟用之後，可以用瀏覽器開啟 `http://127.0.0.1:8080/` 操作，也能接 Sonarr、Radarr 之類支援 qBittorrent 的工具。預設關閉，而且只有這台電腦能用；要從手機或其他電腦使用時，再勾選「讓其他電腦連線」。細節見[網頁介面說明](web-api.md)。

## 搜尋引擎

用「檢視 → 搜尋引擎」開啟搜尋分頁。搜尋不需要安裝 Python 或其他程式。

搜尋哪些網站由「搜尋來源」決定（搜尋分頁右上角的「搜尋來源…」，或「工具 → 搜尋來源…」）：

- **內建**：[Internet Archive](https://archive.org)（公共領域與授權公開的書籍、影片、音樂、軟體）。
- **Jackett、Prowlarr**：這兩個工具能搜尋數百個網站，用 Torznab 介面和 qbt-rs 連接。先安裝並設定好其中一個，把 Torznab 網址與 API 金鑰貼到「加入 Torznab 伺服器」，按「測試並加入」。
  - Jackett：每個索引的「Copy Torznab Feed」；要一次搜尋全部，用 `http://127.0.0.1:9117/api/v2.0/indexers/all/results/torznab/`。
  - Prowlarr：每個索引詳細資料裡的 Torznab 網址，例如 `http://127.0.0.1:9696/1/api`。
- **設定檔**：用一個 JSON 檔描述網站的搜尋網址與結果的位置，寫法見 [search-sources.md](search-sources.md)。設定檔不能執行程式。

**和 qBittorrent 的差異**：不能使用 qBittorrent 的 Python 搜尋外掛（.py 檔）。0.2.0 以前裝的外掛在資料資料夾的 `nova3/engines/`，不會再用到，也不會自動刪除。

