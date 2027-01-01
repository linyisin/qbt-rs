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
      try
        set out to out & (role of e) & " | " & (description of e) & " | " & (name of e) & linefeed
        if (item 2 of argv) is not "" and (description of e & name of e) contains (item 2 of argv) then
          click e
          return "pressed " & (description of e)
        end if
      on error m
        set out to out & "? " & m & linefeed
      end try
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
ask "⌘O" || ask "Alt+O" || true
ask "設定" || true
sleep 2
ask "" | grep -c CheckBox
