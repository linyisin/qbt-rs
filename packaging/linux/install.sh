#!/bin/sh
# qbt-rs — Linux 安裝腳本：裝到自己的家目錄，不需要 sudo。
# SPDX-License-Identifier: GPL-3.0-or-later
#
# 用法（在專案根目錄）：
#   cargo build --release --manifest-path app/Cargo.toml
#   packaging/linux/install.sh               安裝，並設成 .torrent 與磁力連結的預設程式
#   packaging/linux/install.sh --no-default  安裝，但不改預設程式
#   packaging/linux/install.sh --uninstall   移除（不會刪下載的檔案與 qbt-rs 的資料）
#
# 裝到哪裡（都可以用環境變數改）：
#   執行檔   $PREFIX/bin/qbt-rs（PREFIX 預設 ~/.local）
#   選單項目 $XDG_DATA_HOME/applications/qbt-rs.desktop（XDG_DATA_HOME 預設 ~/.local/share）
#   圖示     $XDG_DATA_HOME/icons/hicolor/<n>x<n>/apps/qbt-rs.png（16～256 px，由程式自己畫）

set -eu

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
PREFIX=${PREFIX:-$HOME/.local}
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}
BIN_DIR=$PREFIX/bin
APP_DIR=$DATA/applications
ICON_DIR=$DATA/icons/hicolor
DESKTOP=qbt-rs.desktop
MIME_TYPES="application/x-bittorrent x-scheme-handler/magnet"

say() { printf '%s\n' "$*"; }
fail() { printf 'qbt-rs 安裝：%s\n' "$*" >&2; exit 1; }

# 選單項目、圖示有變時通知桌面環境（沒有這些工具也沒關係，重新登入就會更新）。
refresh_desktop() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$APP_DIR" 2>/dev/null || true
    fi
    # 只更新已經有快取的圖示資料夾；沒有快取時 GTK 會直接讀檔案，不要多建一份會過期的快取。
    if [ -f "$ICON_DIR/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$ICON_DIR" 2>/dev/null || true
    fi
    touch "$ICON_DIR" 2>/dev/null || true
}

install_app() {
    set_default=$1
    src="$ROOT/target/release/qbt-rs"
    [ -x "$src" ] || fail "找不到 $src，請先在專案根目錄執行：cargo build --release --manifest-path app/Cargo.toml"
    case "$BIN_DIR" in
        *'"'* | *'`'* | *'$'* | *'\'*) fail "安裝路徑「$BIN_DIR」裡有 \" \` \$ \\ 這類字元，選單項目沒辦法正確啟動，請用 PREFIX 指定別的路徑" ;;
    esac

    # install 會先刪掉舊檔再寫入，qbt-rs 正在執行也可以更新。
    install -D -m 755 "$src" "$BIN_DIR/qbt-rs"
    say "執行檔：$BIN_DIR/qbt-rs"

    "$BIN_DIR/qbt-rs" --export-icons "$ICON_DIR" >/dev/null
    say "圖示：$ICON_DIR/<n>x<n>/apps/qbt-rs.png"

    mkdir -p "$APP_DIR"
    # desktop-file-validate 要求副檔名是 .desktop，所以放在暫存資料夾裡用同一個檔名。
    tmpdir=$(mktemp -d)
    tmp="$tmpdir/$DESKTOP"
    sed "s|^Exec=qbt-rs |Exec=\"$BIN_DIR/qbt-rs\" |" "$ROOT/packaging/linux/$DESKTOP" >"$tmp"
    if command -v desktop-file-validate >/dev/null 2>&1; then
        desktop-file-validate "$tmp" || { rm -rf "$tmpdir"; fail "產生的選單項目格式不對，請回報這個問題"; }
    fi
    install -m 644 "$tmp" "$APP_DIR/$DESKTOP"
    rm -rf "$tmpdir"
    say "選單項目：$APP_DIR/$DESKTOP"

    if [ "$set_default" = yes ]; then
        if command -v xdg-mime >/dev/null 2>&1; then
            for type in $MIME_TYPES; do
                xdg-mime default "$DESKTOP" "$type"
            done
            say "已設成 .torrent 檔與磁力連結的預設程式（$CONFIG/mimeapps.list）"
        else
            say "沒有 xdg-mime，沒有設定預設程式；可以在檔案管理員的「開啟方式」選 qbt-rs"
        fi
    fi

    refresh_desktop

    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *) say "提醒：$BIN_DIR 不在 PATH 裡，終端機要打完整路徑；從應用程式選單開啟不受影響" ;;
    esac
    say "完成。qbt-rs 的資料在 ${XDG_DATA_HOME:-$HOME/.local/share}/qbt-rs"
}

uninstall_app() {
    rm -f "$BIN_DIR/qbt-rs" "$APP_DIR/$DESKTOP"
    for icon in "$ICON_DIR"/*/apps/qbt-rs.png; do
        [ -e "$icon" ] && rm -f "$icon"
    done
    # 從預設程式的清單拿掉 qbt-rs（其他程式的設定不動）。
    list="$CONFIG/mimeapps.list"
    if [ -f "$list" ]; then
        tmp=$(mktemp)
        # 只拿掉完整的「qbt-rs.desktop」項目（前面是 = 或 ;），拿掉後變成空的那一行整行刪除。
        if sed -e 's/\([=;]\)qbt-rs\.desktop;\{0,1\}/\1/g' -e '/^[^=]*=$/d' "$list" >"$tmp"; then
            cat "$tmp" >"$list"
        else
            say "無法更新 $list，請自己刪掉裡面的 qbt-rs.desktop"
        fi
        rm -f "$tmp"
    fi
    refresh_desktop
    say "已移除 qbt-rs。下載的檔案與 ${XDG_DATA_HOME:-$HOME/.local/share}/qbt-rs 裡的資料都還在，不需要的話請自己刪除"
}

case "${1:-}" in
    "") install_app yes ;;
    --no-default) install_app no ;;
    --uninstall) uninstall_app ;;
    -h | --help) sed -n '5,15p' "$0" | sed 's/^# \{0,1\}//' ;;
    *) fail "不認得「$1」，請用 --help 查看用法" ;;
esac
