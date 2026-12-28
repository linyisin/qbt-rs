# libtorrent 互傳測試

用 libtorrent 官方的 Python 套件，在本機跟 rqbit fork 互傳，檢查 BitTorrent v2（BEP 52）和 hybrid torrent 的相容性。這個測試要手動執行，不屬於 `cargo test`。

## 情境

| 名稱 | 做種端 | 下載端 | 加入方式 |
|---|---|---|---|
| `only-some-files-lt-to-rqbit` | libtorrent | rqbit | v1 .torrent，只選部分檔案（`-r`）：選的檔案逐 byte 相同、沒選的檔案不存在、有 `.<info hash>.parts` |
| `v2-lt-to-rqbit` | libtorrent | rqbit | 純 v2 .torrent |
| `v2-lt-to-rqbit-magnet` | libtorrent | rqbit | 純 v2 磁力連結（`btmh`）：rqbit 用 ut_metadata 取得 metadata（SHA-256 檢查），再用雜湊請求取得 piece layers |
| `v2-rqbit-to-lt` | rqbit | libtorrent | 純 v2 .torrent |
| `v2-rqbit-to-lt-magnet` | rqbit | libtorrent | 純 v2 磁力連結（`btmh`）：libtorrent 會用雜湊請求向 rqbit 取得 piece layers |
| `hybrid-lt-to-rqbit` | libtorrent | rqbit | hybrid .torrent |
| `hybrid-rqbit-to-lt` | rqbit | libtorrent | hybrid .torrent |
| `hybrid-rqbit-to-lt-magnet-v1` | rqbit | libtorrent | v1 磁力連結（`btih`） |

torrent 由 libtorrent 建立。內容有多個檔案：長度不是 piece 的整數倍的檔案、子資料夾、空檔案。下載完會逐 byte 比對內容。

連線只走 127.0.0.1，DHT、LSD、UPnP、NAT-PMP、tracker 全部關閉。

## 準備

libtorrent 2.1.1 在 PyPI 上只有到 Python 3.13 的 wheel。系統的 Python 比較新的話，可以用 uv 另外裝一份 3.13，不會動到系統：

```bash
python3 -m venv /tmp/lt-tools
```

```bash
/tmp/lt-tools/bin/pip install uv
```

```bash
/tmp/lt-tools/bin/uv venv --python 3.13 /tmp/lt313
```

```bash
/tmp/lt-tools/bin/uv pip install --python /tmp/lt313/bin/python libtorrent==2.1.1
```

編譯 rqbit CLI（不含需要 npm 的 webui）：

```bash
cargo build --manifest-path rqbit/Cargo.toml -p rqbit --no-default-features --features default-tls
```

## 執行

在專案根目錄執行。工作資料夾會先被刪掉再重建，不要指到有東西的地方。

```bash
/tmp/lt313/bin/python -I -W ignore tools/lt-interop/interop.py rqbit/target/debug/rqbit /tmp/lt-interop-work
```

後面可以加上情境名稱，只跑其中幾個。加上 `LT_ALL=1` 會把 libtorrent 的所有 alert 寫進工作資料夾的 `lt-alerts.log`；rqbit 的紀錄在同一個資料夾的 `*-rqbit-*.log`，可以用 `RUST_LOG` 調整詳細程度。

## 2026-11-21 結果（libtorrent 2.1.1）

六個情境全部通過。這個測試找到並修正了一個問題：

- **現象**：純 v2 torrent 由 rqbit 做種時，libtorrent 下載到一半就被斷線。
- **原因**：純 v2 torrent 中，檔案最後一個 piece 只有實際資料，libtorrent 請求的長度到檔案結尾為止，不含對齊用的填充（`torrent_info::piece_size_for_req` → `file_storage::piece_size2`）。rqbit 原本把填充也算進 piece 長度，判定這種請求不合法並斷線。
- **修正**：rqbit 改為接受這種較短的請求（`Lengths::chunk_info_from_received_data_v2`）。

反方向沒有這個問題：rqbit 當下載端時，請求的區塊包含填充，libtorrent 用完整的 `piece_size` 檢查請求，所以仍然接受。

## 2026-11-22 結果（libtorrent 2.1.1）

七個情境全部通過。這次的變更：

- rqbit 當下載端時，純 v2 torrent 每個檔案最後一個區塊的請求長度只到檔案結尾（同 libtorrent 的 `piece_size_for_req`），只有填充的區塊不再請求、直接補 0。
- 新增 `v2-lt-to-rqbit-magnet`：rqbit 支援純 v2 磁力連結。
- rqbit 製作的 v1、v2、混合 torrent 也交給 libtorrent 載入並檢查檔案，三種都通過（`cargo test -p librqbit -- --ignored write_torrents_for_interop` 產生 torrent，再用 libtorrent 的 `torrent_info` 加入、等它檢查完成）。

## 2026-12-29 結果（libtorrent 2.1.1）

八個情境全部通過。新增 `only-some-files-lt-to-rqbit`：fork 照 libtorrent 不建立沒選的檔案之後（`storage/filesystem/part_file.rs`），確認只選部分檔案時，選的檔案逐 byte 相同、沒選的檔案不存在，邊界 piece 的資料在 `.<info hash>.parts`。
