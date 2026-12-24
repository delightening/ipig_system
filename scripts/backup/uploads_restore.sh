#!/bin/bash
# iPig 上傳附件還原：依某一天的清單，把附件還原到新的空目錄，並逐檔核對內容。
#
# 用法: ./uploads_restore.sh <清單檔> <目的目錄>
# 範例: ./uploads_restore.sh backup/uploads/manifests/uploads_20261225_020001.txt.gpg restored
#
# 清單檔須留在 uploads/manifests/ 內，內容從同層的 uploads/objects/ 讀取（可用 OBJECTS_DIR 指定）。
# 加密備份須在已匯入 GPG 私鑰的環境執行。
# 不會寫入既有附件目錄；確認結果後再由人工換上。

set -euo pipefail

fail() {
    echo "錯誤: $*" >&2
    exit 1
}

[ "$#" -eq 2 ] || fail "用法: $0 <清單檔> <目的目錄>"
MANIFEST="$1"
DEST="$2"
[ -f "$MANIFEST" ] || fail "清單檔不存在: $MANIFEST"
OBJECTS="${OBJECTS_DIR:-$(cd "$(dirname "$MANIFEST")/.." && pwd)/objects}"
[ -d "$OBJECTS" ] || fail "找不到備份內容目錄: $OBJECTS"
if [ -e "$DEST" ] && [ -n "$(ls -A "$DEST")" ]; then
    fail "目的目錄不是空的，為避免覆蓋已停止: $DEST"
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

if [ -f "$MANIFEST.sha256" ]; then
    want="$(cut -d' ' -f1 < "$MANIFEST.sha256")"
    [ "$(sha256sum < "$MANIFEST" | cut -d' ' -f1)" = "$want" ] || fail "清單的 SHA256 不符，檔案可能損毀"
fi

# fetch <來源> <目的>
fetch() {
    case "$1" in
        *.gpg) gpg --quiet --yes --decrypt -o "$2" "$1" < /dev/null ;;
        *) cp "$1" "$2" ;;
    esac
}

fetch "$MANIFEST" "$WORK/manifest" || fail "無法讀取清單。加密備份須先匯入 GPG 私鑰"
mkdir -p "$DEST"

OK=0
BAD=0
while IFS= read -r line; do
    hash="${line%%  *}"
    rel="${line#*  }"
    case "/$rel/" in */../* | //*) fail "清單含不安全的路徑: $rel" ;; esac

    # 換過加密設定時，同一份備份裡會同時有加密與未加密的內容
    object="$OBJECTS/${hash:0:2}/$hash"
    [ -f "$object.gpg" ] && object="$object.gpg"
    if [ ! -f "$object" ]; then
        echo "✗ 備份中找不到內容: $rel" >&2
        BAD=$((BAD + 1))
    elif ! fetch "$object" "$WORK/out" || [ "$(sha256sum < "$WORK/out" | cut -d' ' -f1)" != "$hash" ]; then
        echo "✗ 無法解密或內容不符: $rel" >&2
        BAD=$((BAD + 1))
    else
        mkdir -p "$(dirname "$DEST/$rel")"
        cp "$WORK/out" "$DEST/$rel"
        OK=$((OK + 1))
    fi
done < "$WORK/manifest"

echo "已還原 $OK 個檔案到 $DEST"
[ "$BAD" -eq 0 ] || fail "$BAD 個檔案無法還原，見上方清單"
