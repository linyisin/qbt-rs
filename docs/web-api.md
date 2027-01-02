# 網頁介面與 WebUI API

網頁介面，以及和 [qBittorrent WebUI API v2](https://github.com/qbittorrent/qBittorrent/wiki/WebUI-API-(qBittorrent-5.0)) 相容的 HTTP 介面（給 Sonarr、Radarr 之類的工具使用）。格式照 2.17.0，`app/version` 回報對應的 qBittorrent 版本；qbt-rs 自己的版本在 `app/buildInfo` 的 `qbt_rs`。

## 開啟

預設不開啟。在「設定 → 網頁介面」勾選「啟用網頁介面」、設定密碼（至少 8 個字），按「完成」就會馬上開啟，不用重新啟動。

| 設定 | 說明 |
|---|---|
| 連接埠 | 預設 8080 |
| 讓其他電腦連線 | 預設不勾選，只有這台電腦能用（127.0.0.1）。勾選後聽所有的 IPv4 位址，在其他電腦開啟 `http://<這台電腦的 IP>:8080/`。防火牆可能要另外允許；不會在路由器上開連接埠 |
| HTTPS | 選擇自己準備的憑證與私鑰（PEM）。沒有使用時，同一個網路上的人可能看得到密碼 |
| API 金鑰 | 給工具用，不用帳號密碼。產生時只顯示一次，保存的是雜湊 |
| 可以使用的主機名稱 | 用 IP 位址或 `localhost` 以外的名稱開啟時要列在這裡 |

設定存在資料資料夾的 `web.json`，只有自己能讀；密碼用 PBKDF2、金鑰用 SHA-256 存雜湊。

不想從網際網路直接連進來的話，不要在路由器上轉送這個連接埠；要在外面使用時，建議用 VPN。

臨時使用：`qbt-rs --webui 8080` 只在這次執行開啟，只聽這台電腦，帳號是 `admin`，密碼寫在終端機（stderr）。

## 網頁

版面和桌面相同：側欄篩選、列表、詳細面板（一般、Tracker、使用者、HTTP 來源、內容、速度）、狀態列。窄的螢幕改成卡片，側欄收起來。欄位、寬度、排序、主題記在瀏覽器裡。

上面的分頁切換傳輸、搜尋與 RSS；齒輪是程式選單：設定、製作 torrent、統計、選擇欄位、登出。

- **傳輸**：新增（檔案、連結、把 .torrent 拖進來）、開始、停止、移除、重新命名、搬移、分類、標籤、限速、佇列、檢查、改檔案優先度、增減 tracker、使用者與 HTTP 來源、複製、匯出，以及 torrent 選項、分享限制與分類的設定（側欄分類旁的鉛筆）。「一般」分頁有分塊圖。窄的畫面用列表上面的選單排序。
- **搜尋**：和桌面的搜尋分頁是同一份，在執行 qbt-rs 的電腦上搜尋。可以加入 Torznab 伺服器、匯入設定檔、啟用與停用來源。
- **RSS**：訂閱、資料夾、文章、自動下載規則（可以匯入、匯出）。文章只顯示文字，不載入圖片。桌面上開著「RSS 下載器」時不能從網頁改規則。
- **設定**：下載、連線、速度、BitTorrent、RSS、搜尋、進階。按「完成」才送出，只改有動過的。
- **製作 torrent**：來源是執行 qbt-rs 的電腦上的檔案；做好後可以下載，也可以存在那台電腦，不會蓋掉已經有的檔案。
- 路徑的輸入框打到一個資料夾時，會列出裡面的項目可以選。
- 鍵盤：方向鍵移動，Shift 選取範圍，Ctrl 移動或切換，Ctrl+A 全選，Delete 移除，F2 重新命名，選單鍵開啟操作選單，Ctrl+F 篩選名稱；在欄位標題上按 Shift＋左右鍵調整寬度。
- 複製到剪貼簿只有在 https 或本機的網址能用（瀏覽器的規定），其他情況會顯示文字讓你自己複製。

## 安全

- 每個功能都要先登入（`auth/login`，cookie），沒有「本機不用登入」的選項。
- 只接受 IP 位址、`localhost` 與設定裡列出的主機名稱。這擋住 DNS rebinding：惡意網頁把自己的網域指到 127.0.0.1，冒充同一個網站。qBittorrent 預設接受所有名稱。
- 別的網站送來的要求不理會（`Sec-Fetch-Site`、`Origin`、`Referer`，同 qBittorrent）；會改變東西的功能只接受 POST。
- 同一個位址（IPv6 是同一個 /64）登入錯 5 次就封鎖 1 小時，一次只驗證一個登入。
- 換了網頁介面的任何設定，所有人都要重新登入。使用 HTTPS 時，cookie 只在加密的連線送出。
- 沒有登入的人只能送登入的帳號密碼（64 KiB 以內），其他內容不會讀；連線數、標頭與整個要求都有上限。
- 不能從 API 改「執行外部程式」與網頁介面自己的設定，拿到網頁密碼的人不能直接在這台電腦上執行程式。但是登入的人可以列出資料夾的內容、把檔案下載到這個帳號能寫入的任何資料夾（同 qBittorrent），所以密碼還是要當成這台電腦的密碼來保護。
- 不給 proxy、電子郵件的密碼與搜尋來源的金鑰，只說有沒有設定。換了 proxy 或郵件伺服器、郵件改成不加密時，存著的密碼會清掉，要重新輸入：不然可以把它送到別人的伺服器。
- `search/downloadTorrent` 只能下載搜尋結果裡有的；匯入搜尋來源只接受網址或上傳的檔案，不讀這台電腦的路徑。文章與搜尋結果的連結只有 http(s) 的才能點。

## 支援的功能

| 範圍 | 有 | 沒有 |
|---|---|---|
| `auth` | `login`、`logout` | |
| `app` | `version`、`webapiVersion`、`buildInfo`、`defaultSavePath`、`getFreeSpaceAtPath`、`preferences`、`setPreferences`、`getDirectoryContent`、`shutdown` | `cookies`、`sendTestEmail`、網路介面、API 金鑰的管理（在桌面的設定頁） |
| `log` | `main`、`peers` | |
| `sync` | `maindata`、`torrentPeers` | |
| `transfer` | 全部的限速、`info`、`banPeers` | `pauseSession`、`resumeSession` |
| `torrents` | 列表、內容、新增、開始與停止、移除、檢查、宣告、路徑、自動管理、分類、標籤、tracker、peer、HTTP 來源、檔案優先度、限速、分享限制、佇列、`export`，另外有 `setPeerDiscovery`（`hashes`、`dhtDisabled`、`pexDisabled`、`lsdDisabled`） | `renameFile`、`renameFolder`、`setComment`、`fetchMetadata`、`parseMetadata`、`pieceHashes`、`pieceAvailability`、`downloadFile`、SSL |
| `rss` | 全部 | |
| `search` | 全部，另外有 `addTorznab`（`name`、`url`、`apiKey`）、`testPlugin`（`name`） | `updatePlugins` |
| `torrentcreator` | 全部 | |
| `clientdata` | | 全部 |

沒有的功能回 404。

## 和 qBittorrent 不同

- `auth/login` 成功時回 `200 Ok.`（新版的 qBittorrent 回 204）：新舊工具都看得懂。
- `app/setPreferences` 有一項不正確時全部都不改，並回 400；型別不對的項目不理會，不會變成 0。
- `torrents/add`：`filePriorities`、`addToTopOfQueue`、`downloadPath`、`seedMode` 還不支援（第一個會回錯誤，其他的不理會）；`urls` 只接受磁力連結與 http(s) 網址。
- `torrents/editTracker` 不能改 `tier`。
- `torrents/pieceStates` 沒有「正在下載」（1），只有 0 與 2。
- 分享限制的參數可以只給前三個（舊的工具不會給後兩個）。
- `app/preferences` 沒有密碼，改成 `proxy_password_set`、`mail_notification_password_set`；監視的資料夾是 `watched_folders`（陣列），不是 `scan_dirs`。
- `getDirectoryContent` 沒有 `withMetadata`，最多 5000 個。
- `rss/items` 的 feed 多了 `error`；規則或網址的格式不正確時回 409，不會存起來。
- `search`：「外掛」是 qbt-rs 的[搜尋來源](usage.md#搜尋引擎)，`name` 是它的代碼；`status` 多了 `message`。
- `torrentcreator/addTask`：沒有給 `torrentFilePath` 時不寫檔，內容留在記憶體；給的檔名一定是 .torrent 結尾。一次做一個，最多 10 個在排隊。

## 程式

網頁在 `web/`（建置方式見[開發者說明](development.md#網頁介面)）。伺服器在 `app/src/web/`：`mod.rs` 是連線與回應，`settings.rs` 是保存的設定與憑證，`guard.rs` 決定誰可以進來，`view.rs` 是後端資料的唯讀副本，`sync.rs` 算差別，`pages.rs` 是內嵌的網頁檔，`desktop.rs` 把 RSS 與搜尋的要求交給桌面程式的執行緒（資料在那裡），`api/` 是每個功能，`api/mod.rs` 的 `ACTIONS` 列出全部。測試（`web/tests.rs`）真的開連線，用假資料與真的引擎各走一遍；另外用 Python 的 [qbittorrent-api](https://pypi.org/project/qbittorrent-api/) 2026.12.1 實際操作過 36 個功能，全部正常（2027-01-01）。搜尋、RSS 與製作 torrent 另外用真的引擎與本機的假伺服器走過一遍（2027-01-02）。沒有用 Sonarr、Radarr 實測過。
