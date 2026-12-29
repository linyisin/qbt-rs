#!/bin/bash
# qbt-rs — 在真的 macOS 上安裝、從 Finder 的途徑開啟 torrent、結束、移除（CI 用）。
# SPDX-License-Identifier: GPL-3.0-or-later
#
#   packaging/macos/smoke-test.sh target/debug/qbt-rs
#
# 會裝到 ~/Applications 再移除。引擎用暫存的資料夾，不連 DHT、UPnP、LSD，加入的 torrent 都是停止的。
set -euo pipefail

exe=$1
repo=$(cd "$(dirname "$0")/../.." && pwd)
out=$repo/smoke-test
work=$(mktemp -d)
app=$HOME/Applications/qbt-rs.app
torrents=$repo/rqbit/crates/librqbit/resources
engine=(--data-dir "$work/data" --download-dir "$work/downloads" --no-dht --no-upnp --no-lsd)
mkdir -p "$out" "$work/downloads"

fail() {
  echo "失敗：$1" >&2
  cp -R "$work/data/logs" "$out/logs" 2>/dev/null || true
  cat "$out"/app.* >&2 2>/dev/null || true
  pkill -x qbt-rs || true
  exit 1
}
# wait_until <秒數> <命令…>：命令成功就繼續。
wait_until() {
  local n=$1
  shift
  for _ in $(seq "$n"); do
    if "$@"; then return 0; fi
    sleep 1
  done
  return 1
}
added() { [ "$(find "$work/data/session" -name '*.torrent' | wc -l)" -eq "$1" ]; }
running() { pgrep -x qbt-rs >/dev/null; }
stopped() { ! running; }

echo "── 安裝"
"$exe" --install
codesign --verify --strict "$app"
plutil -lint "$app/Contents/Info.plist"
sips -g pixelWidth "$app/Contents/Resources/qbt-rs.icns"

echo "── 開視窗（假資料）"
"$app/Contents/MacOS/qbt-rs" --seed 1 --screenshot "$out/macos.png"
test -s "$out/macos.png"

echo "── 引擎能啟動與正常結束"
"$app/Contents/MacOS/qbt-rs" "${engine[@]}" --screenshot "$out/macos-engine.png"
# 直接加入、不顯示對話框、加入後不開始。
python3 - "$work/data/qbt-rs.sqlite" <<'PY'
import sqlite3, sys
db = sqlite3.connect(sys.argv[1])
db.executemany("INSERT OR REPLACE INTO settings VALUES (?, ?)", [("show_add_dialog", "0"), ("add_stopped", "1")])
db.commit()
PY

echo "── 程式沒開時，從 Finder 開啟 .torrent 檔"
open -a "$app" --stdout "$out/app.out" --stderr "$out/app.err" "$torrents/ubuntu-21.04-desktop-amd64.iso.torrent" --args "${engine[@]}"
wait_until 30 added 1 || fail "啟動時開啟的 torrent 沒有加入"

echo "── 程式開著時再開一個"
open -a "$app" "$torrents/ubuntu-21.04-live-server-amd64.iso.torrent"
wait_until 15 added 2 || fail "執行中開啟的 torrent 沒有加入"
[ "$(pgrep -x qbt-rs | wc -l)" -eq 1 ] || fail "不應該有第二份"

echo "── 結束（同 ⌘Q）"
osascript -e 'tell application id "io.github.linyisin.qbt-rs" to quit' || true
wait_until 30 stopped || fail "選了結束之後程式還在執行"

echo "── 移除"
"$exe" --uninstall
[ ! -e "$app" ] || fail "沒有移除"
echo "全部通過"
