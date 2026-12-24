#!/bin/bash
# iPig 上傳附件備份：增量、逐檔加密。由 pg_backup.sh 在資料庫備份完成後呼叫，也可單獨執行。
#
# $BACKUP_DIR/uploads/objects/<前兩碼>/<sha256>[.gpg]   檔案內容，相同內容只存一份
# $BACKUP_DIR/uploads/manifests/uploads_<時間>.txt[.gpg]  當次的完整清單：<sha256>  <相對路徑>
#
# 附件寫入後不會再改，所以每天只需處理新檔；每份清單仍可還原當天的完整狀態。
# 還原見 uploads_restore.sh。

set -euo pipefail

UPLOADS_DIR="${UPLOADS_DIR:-/uploads}"
ROOT="${BACKUP_DIR:-/backups}/uploads"
OBJECTS="$ROOT/objects"
MANIFESTS="$ROOT/manifests"
COUNT_FILE="$ROOT/last_count"
RETENTION_DAYS="${RETENTION_DAYS:-30}"
RECIPIENT="${BACKUP_GPG_RECIPIENT:-}"

fail() {
    echo "ERROR: 附件備份失敗：$*" >&2
    exit 1
}

[ -d "$UPLOADS_DIR" ] || fail "找不到附件目錄 $UPLOADS_DIR（檢查 UPLOAD_VOLUME 掛載）"
if [ "${BACKUP_REQUIRE_ENCRYPTION:-}" = "true" ] && [ -z "$RECIPIENT" ]; then
    fail "BACKUP_REQUIRE_ENCRYPTION=true 但 BACKUP_GPG_RECIPIENT 未設定"
fi

mkdir -p "$OBJECTS" "$MANIFESTS"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

SUFFIX=""
[ -n "$RECIPIENT" ] && SUFFIX=".gpg"

# store <來源> <目的>：依設定加密，先寫暫存檔再改名，中斷時不會留下半份檔案
store() {
    rm -f "$2.tmp"
    if [ -n "$RECIPIENT" ]; then
        gpg --batch --yes --quiet --encrypt --recipient "$RECIPIENT" -o "$2.tmp" "$1" || return 1
    else
        cp "$1" "$2.tmp" || return 1
    fi
    mv "$2.tmp" "$2"
}

hash_of() { sha256sum < "$1" | cut -d' ' -f1; }

echo "[$(date -Iseconds)] Starting uploads backup of ${UPLOADS_DIR}..."
find "$UPLOADS_DIR" -type f -print0 > "$WORK/files"
: > "$WORK/manifest"
TOTAL=0
ADDED=0
while IFS= read -r -d '' file; do
    rel="${file#"$UPLOADS_DIR"/}"
    case "$rel" in *$'\n'*) fail "檔名含換行，無法記入清單：$rel" ;; esac

    if ! hash="$(hash_of "$file")"; then
        # 列出清單後才被使用者刪除的檔案不算錯誤
        [ -e "$file" ] || continue
        fail "無法讀取 $rel"
    fi
    if [ ! -f "$OBJECTS/${hash:0:2}/$hash$SUFFIX" ]; then
        # 先複製再重算：檔案可能正在寫入，必須保證物件名稱與內容一致
        if ! cp "$file" "$WORK/copy"; then
            [ -e "$file" ] || continue
            fail "無法讀取 $rel"
        fi
        hash="$(hash_of "$WORK/copy")"
        mkdir -p "$OBJECTS/${hash:0:2}"
        store "$WORK/copy" "$OBJECTS/${hash:0:2}/$hash$SUFFIX" || fail "無法寫入 $rel 的備份"
        ADDED=$((ADDED + 1))
    fi
    # 更新時間代表「這一天仍在使用」，下方的清理以此判斷
    touch "$OBJECTS/${hash:0:2}/$hash$SUFFIX"
    printf '%s  %s\n' "$hash" "$rel" >> "$WORK/manifest"
    TOTAL=$((TOTAL + 1))
done < "$WORK/files"

# 掛載點失效時 Docker 會給一個空目錄，看起來像「使用者刪光了附件」
LAST=0
[ -f "$COUNT_FILE" ] && LAST="$(cat "$COUNT_FILE")"
if [ "$TOTAL" -eq 0 ] && [ "$LAST" -gt 0 ]; then
    fail "附件目錄是空的，但上次有 $LAST 個檔案（檢查 UPLOAD_VOLUME 掛載；確實已清空時請刪除 $COUNT_FILE）"
fi

NAME="uploads_$(date +%Y%m%d_%H%M%S).txt$SUFFIX"
store "$WORK/manifest" "$MANIFESTS/$NAME" || fail "無法寫入清單"
(cd "$MANIFESTS" && sha256sum "$NAME" > "$NAME.sha256")
echo "$TOTAL" > "$COUNT_FILE"

# 物件多留一天，確保任何還在的清單都找得到它的檔案
find "$MANIFESTS" -type f -name 'uploads_*' -mtime "+$RETENTION_DAYS" -delete
find "$OBJECTS" -type f -mtime "+$((RETENTION_DAYS + 1))" -delete

if [ -n "${BACKUP_RCLONE_REMOTES:-}" ]; then
    IFS=',' read -r -a REMOTES <<< "$BACKUP_RCLONE_REMOTES"
    for remote in "${REMOTES[@]}"; do
        echo "  → 附件上傳到 ${remote}/uploads/..."
        # 先傳內容再傳清單：異地看得到的清單，內容必定已經到齊。
        # 遠端少了任何物件（例如被生命週期規則刪除）都會在這裡補回。
        rclone copy "$OBJECTS" "$remote/uploads/objects" --size-only --exclude '*.tmp' \
            || fail "上傳內容到 $remote 失敗，本機備份仍保留"
        rclone copy "$MANIFESTS" "$remote/uploads/manifests" --include "$NAME" --include "$NAME.sha256" \
            || fail "上傳清單到 $remote 失敗，本機備份仍保留"
    done
fi

echo "[$(date -Iseconds)] Uploads backup complete: $NAME（共 $TOTAL 個檔案，新增 $ADDED 個）"
