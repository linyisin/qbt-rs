# nova3（qBittorrent 的搜尋引擎腳本）

這個資料夾的五個檔案原封不動複製自 qBittorrent `src/searchengine/nova3`（commit `d9aae7f7a4f696274e03c735e2c5869da1ea0bf7`，2026-11-17），qbt-rs 把它們內嵌在執行檔裡，啟動時寫到資料資料夾的 `nova3/`，搜尋時用 Python 執行。

| 檔案 | 版本 | 授權 |
|---|---|---|
| `nova2.py` | 1.55 | BSD 3-Clause（Fabien Devaux 等，見檔頭） |
| `nova2dl.py` | 1.28 | BSD 3-Clause（見檔頭） |
| `helpers.py` | 1.61 | BSD 3-Clause（見檔頭） |
| `novaprinter.py` | 1.56 | BSD 3-Clause（見檔頭） |
| `socks.py` | 1.00 | BSD 3-Clause（SocksiPy，Copyright 2006 Dan-Haim，見檔頭） |

不要修改這些檔案；要更新時從 qBittorrent 重新複製，並更新上面的版本與 commit。
