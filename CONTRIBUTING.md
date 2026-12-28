# 參與開發

感謝你願意幫忙！動手前請先讀[開發者說明](docs/development.md)與 [CLAUDE.md](CLAUDE.md)（專案規範與設計系統）。

## 回報問題

請寫清楚：

- 做了什麼（操作步驟，或命令列參數）；
- 看到什麼（附上截圖，或執行紀錄裡的訊息）；
- 預期是什麼（qBittorrent 在同樣情況下怎麼做，更好）；
- 平台、qbt-rs 的版本或 commit。

請不要在 issue 裡貼出密碼、私人 tracker 的 passkey、或含有私人資料的 .torrent 檔。

## 送出修改

1. 從 `main` 開一個分支。
2. 修改時遵守 [docs/development.md](docs/development.md) 的「程式碼規範」與「授權與檔頭」：
   - 註解與介面文字用繁體中文，錯誤訊息寫「發生什麼事＋怎麼處理」；
   - 色值與尺寸只放在 `app/src/theme.rs`；
   - 參考 qBittorrent／libtorrent 的程式碼要保留原作者的版權聲明；
   - 修改 `rqbit/` 的檔案要加上 Apache-2.0 第 4 條的修改說明。
3. 送出前確認：

   ```sh
   cargo build && cargo test && cargo clippy --all-targets && cargo fmt --all --check
   cargo run -p third-party-licenses -- --check   # 改了 Cargo.lock 時，先不加 --check 重新產生
   ```

   改到 `rqbit/` 時，也要在 `rqbit/` 裡跑 `cargo test --workspace --exclude rqbit-desktop` 與 clippy。
4. 開 PR，說明改了什麼、為什麼，以及怎麼測試；介面的改動請附上深淺兩套主題的截圖（用 `--seed` 的假資料）。

送出的貢獻以本專案的授權（GPL-3.0-or-later）釋出；`rqbit/` 裡的修改以 Apache-2.0 釋出，同 rqbit。
