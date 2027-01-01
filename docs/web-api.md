# 網頁介面與 WebUI API

網頁介面，以及和 [qBittorrent WebUI API v2](https://github.com/qbittorrent/qBittorrent/wiki/WebUI-API-(qBittorrent-5.0)) 相容的 HTTP 介面（給 Sonarr、Radarr 之類的工具使用）。格式照 2.17.0，`app/version` 回報對應的 qBittorrent 版本；qbt-rs 自己的版本在 `app/buildInfo` 的 `qbt_rs`。

**還在開發**：設定頁還沒有做，目前只能用命令列開啟，而且只聽這台電腦：

```sh
qbt-rs --webui 8080
```

用瀏覽器開啟 `http://127.0.0.1:8080/`。帳號是 `admin`，密碼每次執行都不同，會寫在終端機（stderr）。預設不開啟。

## 網頁

版面和桌面相同：側欄篩選、列表、詳細面板（一般、Tracker、使用者、HTTP 來源、內容、速度）、狀態列。窄的螢幕改成卡片，側欄收起來。欄位、寬度、排序、主題記在瀏覽器裡。

- 可以新增（檔案、連結、把 .torrent 拖進來）、開始、停止、移除、重新命名、搬移、分類、標籤、限速、佇列、檢查、改檔案優先度、增減 tracker、使用者與 HTTP 來源、複製、匯出。
- 鍵盤：方向鍵移動，Shift 選取範圍，Ctrl 移動或切換，Ctrl+A 全選，Delete 移除，F2 重新命名，選單鍵開啟操作選單，Ctrl+F 篩選名稱；在欄位標題上按 Shift＋左右鍵調整寬度。
- 還沒有：設定頁、分享限制、torrent 選項、分塊圖、RSS、搜尋、製作 torrent、統計。窄的螢幕不能改排序。
- 複製到剪貼簿只有在 https 或本機的網址能用（瀏覽器的規定），其他情況會顯示文字讓你自己複製。

## 安全

- 每個功能都要先登入（`auth/login`，cookie），沒有「本機不用登入」的選項。
- 只接受 IP 位址、`localhost` 與設定裡列出的主機名稱。這擋住 DNS rebinding：惡意網頁把自己的網域指到 127.0.0.1，冒充同一個網站。qBittorrent 預設接受所有名稱。
- 別的網站送來的要求不理會（`Sec-Fetch-Site`、`Origin`、`Referer`，同 qBittorrent）；會改變東西的功能只接受 POST。
- 同一個位址（IPv6 是同一個 /64）登入錯 5 次就封鎖 1 小時，一次只驗證一個登入。
- 沒有登入的人只能送登入的帳號密碼（64 KiB 以內），其他內容不會讀；連線數、標頭與整個要求都有上限。
- 不能從 API 改「執行外部程式」的設定，也不給 proxy 與電子郵件的密碼，拿到網頁密碼的人不能直接在這台電腦上執行程式。但是登入的人可以把檔案下載到這個帳號能寫入的任何資料夾（同 qBittorrent），所以密碼還是要當成這台電腦的密碼來保護。

## 支援的功能

| 範圍 | 有 | 沒有 |
|---|---|---|
| `auth` | `login`、`logout` | |
| `app` | `version`、`webapiVersion`、`buildInfo`、`defaultSavePath`、`getFreeSpaceAtPath`、`preferences`、`setPreferences`、`shutdown` | `getDirectoryContent`、`cookies`、`sendTestEmail`、網路介面、API 金鑰的管理 |
| `log` | `main`、`peers` | |
| `sync` | `maindata`、`torrentPeers` | |
| `transfer` | 全部的限速、`info`、`banPeers` | `pauseSession`、`resumeSession` |
| `torrents` | 列表、內容、新增、開始與停止、移除、檢查、宣告、路徑、自動管理、分類、標籤、tracker、peer、HTTP 來源、檔案優先度、限速、分享限制、佇列、`export` | `renameFile`、`renameFolder`、`setComment`、`fetchMetadata`、`parseMetadata`、`pieceHashes`、`pieceAvailability`、`downloadFile`、SSL |
| `rss`、`search`、`torrentcreator`、`clientdata` | | 全部 |

沒有的功能回 404。

## 和 qBittorrent 不同

- `auth/login` 成功時回 `200 Ok.`（新版的 qBittorrent 回 204）：新舊工具都看得懂。
- `app/setPreferences` 有一項不正確時全部都不改，並回 400；型別不對的項目不理會，不會變成 0。
- `torrents/add`：`filePriorities`、`addToTopOfQueue`、`downloadPath`、`seedMode` 還不支援（第一個會回錯誤，其他的不理會）；`urls` 只接受磁力連結與 http(s) 網址。
- `torrents/editTracker` 不能改 `tier`。
- `torrents/pieceStates` 沒有「正在下載」（1），只有 0 與 2。
- 分享限制的參數可以只給前三個（舊的工具不會給後兩個）。

## 程式

網頁在 `web/`（建置方式見[開發者說明](development.md#網頁介面)）。伺服器在 `app/src/web/`：`mod.rs` 是連線與回應，`guard.rs` 決定誰可以進來，`view.rs` 是後端資料的唯讀副本，`sync.rs` 算差別，`pages.rs` 是內嵌的網頁檔，`api/` 是每個功能，`api/mod.rs` 的 `ACTIONS` 列出全部。測試（`web/tests.rs`）真的開連線，用假資料與真的引擎各走一遍；另外用 Python 的 [qbittorrent-api](https://pypi.org/project/qbittorrent-api/) 2026.12.1 實際操作過 36 個功能，全部正常（2027-01-01）。沒有用 Sonarr、Radarr 實測過。
