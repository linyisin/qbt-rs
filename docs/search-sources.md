# 搜尋來源的設定檔

用一個 JSON 檔告訴 qbt-rs 怎麼搜尋一個網站：開哪個網址、結果在回應的哪裡。設定檔只有資料，不會執行程式。

在「搜尋來源…」的「匯入設定檔」輸入檔案路徑或網址即可使用；再匯入一次相同 `id` 的設定檔就是更新。匯入後按來源右邊的重新整理圖示，會用「linux」試搜尋一次。

網站本身提供 Torznab，或是 Jackett、Prowlarr 已經支援的話，不需要寫設定檔，見[使用說明](usage.md#搜尋引擎)。請只加入你有權利使用的網站，並遵守它的使用條款。

## 範例：JSON API

內建的 Internet Archive 就是這樣寫的（[完整內容](../app/assets/search/internet-archive.json)）：

```json
{
  "format": 1,
  "id": "internet-archive",
  "name": "Internet Archive",
  "url": "https://archive.org",
  "categories": { "all": "", "movies": " AND mediatype:movies" },
  "search": {
    "url": "https://archive.org/advancedsearch.php?q=title%3A({query}){category}&rows=100&page={page}&output=json"
  },
  "results": {
    "type": "json",
    "rows": "response/docs",
    "name": "{title}",
    "link": "https://archive.org/download/{identifier}/{identifier}_archive.torrent",
    "description": "https://archive.org/details/{identifier}",
    "size": "{item_size}",
    "date": "{publicdate}"
  }
}
```

## 範例：網頁

```json
{
  "format": 1,
  "id": "example",
  "name": "範例網站",
  "url": "https://example.org",
  "categories": { "all": "0", "movies": "201" },
  "search": {
    "url": "https://example.org/search?q={query}&cat={category}&page={page}",
    "first_page": 1,
    "pages": 2
  },
  "results": {
    "type": "html",
    "rows": "table#results tr.item",
    "name": "{td.name a}",
    "link": "{td.name a@href}",
    "description": "{td.name a@href}",
    "size": "{td:nth-child(3)}",
    "seeders": "{td.seeds}",
    "leechers": "{td.peers}",
    "date": "{td.date}",
    "date_format": "%d/%m/%Y"
  },
  "download": "{a[href^=\"magnet:\"]@href}"
}
```

## 欄位

| 欄位 | 必填 | 說明 |
|---|---|---|
| `format` | 是 | 格式版本，目前是 `1` |
| `id` | 是 | 代碼：英文字母、數字、`-`、`_`，最多 64 個字 |
| `name`、`url` | 是 | 顯示的名稱與網站首頁；結果裡的相對連結以 `url` 為準 |
| `categories` | 否 | 分類代碼 → 網站自己的寫法。可以用 `all`、`anime`、`books`、`games`、`movies`、`music`、`pictures`、`software`、`tv`；沒有列出的分類不會搜尋這個網站 |
| `search.url` | 是 | 搜尋的網址。`{query}` 是關鍵字、`{category}` 是上面對應的值、`{page}` 是頁碼，都會自動編碼 |
| `search.first_page`、`search.pages` | 否 | 第一頁的頁碼（預設 1）與最多讀幾頁（預設 1，上限 10） |
| `results.type` | 是 | `json` 或 `html` |
| `results.rows` | html 必填 | 每一筆結果：JSON 的路徑（`response/docs`；整個回應就是清單時不用寫），或 CSS 選擇器 |
| `results.name`、`results.link` | 是 | 名稱，以及 .torrent、磁力連結或說明頁的網址 |
| `results.description`、`size`、`seeders`、`leechers`、`date` | 否 | 說明頁、大小（`1.4 GiB`、`700MB` 或位元組數）、種子、下載者、日期 |
| `results.date_format` | 否 | [日期格式](https://docs.rs/chrono/latest/chrono/format/strftime/index.html)。沒有寫時自動判斷 Unix 時間、ISO 8601、RFC 2822 與 `年-月-日` |
| `download` | 否 | 列表頁沒有下載連結時：`results.link` 是說明頁，下載時到那一頁（HTML）用這個找連結 |

`results` 與 `download` 的值是文字，裡面的 `{…}` 會換成那一筆的資料，前後可以加別的文字：

- **json**：`{欄位}`，深一層用 `/` 分開，例如 `{files/0/size}`。
- **html**：`{選擇器}` 是文字，`{選擇器@屬性}` 是屬性值，`{@屬性}` 是那一列自己的屬性。

名稱或連結找不到的那一筆會跳過；連結只接受 http、https 與磁力連結。

## 限制

不支援需要登入、需要執行 JavaScript 才有內容，或有人機驗證的網站。這類網站請用 Jackett 或 Prowlarr。
