#!/bin/bash
# qbt-rs — 像 VoiceOver 一樣用系統的無障礙介面讀視窗，再透過它按下一個按鈕（CI 用）。
# SPDX-License-Identifier: GPL-3.0-or-later
#
#   packaging/macos/read-window.sh target/debug/qbt-rs
#
# 只用假資料。執行的程式要有「輔助使用」的權限（GitHub 的 runner 已經有）。
set -euo pipefail
"$1" --seed 5 --no-tray &
pid=$!
trap 'kill $pid 2>/dev/null || true' EXIT
ask() {
  osascript - "$pid" "$1" <<'S'
on run argv
  tell application "System Events"
    set p to first process whose unix id is ((item 1 of argv) as integer)
    set out to ""
    set everything to entire contents of window 1 of p
    repeat with e in everything
      set words to ""
      repeat with a in {"AXRole", "AXTitle", "AXDescription", "AXValue"}
        try
          set words to words & (value of attribute a of e as text) & " | "
        end try
      end repeat
      set out to out & words & linefeed
      if (item 2 of argv) is not "" and words contains "AXButton" and words contains (item 2 of argv) then
        perform action "AXPress" of e
        return "pressed " & words
      end if
    end repeat
    return out
  end tell
end run
S
}
for _ in $(seq 20); do
  sleep 1
  text=$(ask "" 2>&1) || true
  [[ $text == *ubuntu* ]] && break
done
echo "$text" | head -80
[[ $text == *ubuntu* ]] || { echo "讀不到 torrent"; exit 1; }
ask "設定"
sleep 2
boxes=$(ask "" | grep -c AXCheckBox) || { echo "設定沒有打開"; exit 1; }
echo "好：設定裡有 $boxes 個核取方塊"
