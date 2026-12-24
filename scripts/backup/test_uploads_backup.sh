#!/bin/bash
# 附件備份與還原的測試。不需要資料庫；需要 gpg，有 rclone 時一併測異地上傳。
# 用法: bash scripts/backup/test_uploads_backup.sh

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
W="$(mktemp -d)"
export GNUPGHOME="$W/gnupg" UPLOADS_DIR="$W/src" BACKUP_DIR="$W/b"
export BACKUP_GPG_RECIPIENT="uploads-test@example.invalid" BACKUP_REQUIRE_ENCRYPTION=true
unset BACKUP_RCLONE_REMOTES OBJECTS_DIR
mkdir -m 700 "$GNUPGHOME"
trap 'gpgconf --kill gpg-agent 2>/dev/null; rm -rf "$W"' EXIT
FAILED=0

ok() { if [ "$2" = "$3" ]; then echo "✅ $1"; else echo "❌ $1：預期 $2，實際 $3"; cat "$W/log"; FAILED=1; fi; }
backup() { bash "$HERE/uploads_backup.sh" > "$W/log" 2>&1; echo $?; }
restore() { bash "$HERE/uploads_restore.sh" "$1" "$2" > "$W/log" 2>&1; echo $?; }
objects() { find "$W/b/uploads/objects" -type f | wc -l | tr -d ' '; }
latest() { find "$W/b/uploads/manifests" -name '*.txt*' ! -name '*.sha256' | sort | tail -1; }
same() { diff -r "$1" "$2" > "$W/log" 2>&1; echo $?; }

gpg --batch --quiet --passphrase '' --quick-gen-key "$BACKUP_GPG_RECIPIENT" rsa2048 encrypt never || exit 1
mkdir -p "$W/src/animals/a 1" "$W/src/protocols"
echo photo > "$W/src/animals/a 1/照片 1.jpg"
echo photo > "$W/src/animals/same.jpg"
echo report > "$W/src/protocols/r.pdf"
: > "$W/src/protocols/empty.txt"

ok "首次備份" 0 "$(backup)"
ok "  相同內容只存一份" 3 "$(objects)"
ok "  備份內沒有明文" 1 "$(grep -rqE 'photo|report|jpg' "$W/b/uploads"; echo $?)"
FIRST="$(latest)"
ok "還原" 0 "$(restore "$FIRST" "$W/r1")"
ok "  內容與路徑相同" 0 "$(same "$W/src" "$W/r1")"
ok "不覆蓋非空目錄" 1 "$(restore "$FIRST" "$W/r1")"

cp -R "$W/src" "$W/day1"
rm "$W/src/protocols/r.pdf"; echo new > "$W/src/animals/new.jpg"; sleep 1
ok "第二次備份" 0 "$(backup)"
ok "  只新增一份內容" 4 "$(objects)"
ok "還原第二天" 0 "$(restore "$(latest)" "$W/r2")"
ok "  已刪除的檔案不會出現" 0 "$(same "$W/src" "$W/r2")"
ok "還原第一天" 0 "$(restore "$FIRST" "$W/r3")"
ok "  找得回之後刪除的檔案" 0 "$(same "$W/day1" "$W/r3")"

find "$W/b/uploads" -type f -exec touch -t "$(date -d "@$(($(date +%s) - 40 * 86400))" +%Y%m%d%H%M)" {} +
sleep 1
ok "超過保留期後備份" 0 "$(backup)"
ok "  清掉不再使用的內容，保留使用中的" 3 "$(objects)"
ok "  清掉舊清單" 1 "$(find "$W/b/uploads/manifests" -name '*.sha256' | wc -l | tr -d ' ')"
ok "清理後仍可還原" 0 "$(restore "$(latest)" "$W/r4")"
ok "  內容相同" 0 "$(same "$W/src" "$W/r4")"

if command -v rclone > /dev/null; then
    export BACKUP_RCLONE_REMOTES="$W/remote1,$W/remote2"
    sleep 1
    ok "異地上傳" 0 "$(backup)"
    rm -rf "$W/remote2/uploads/objects"; sleep 1
    ok "異地內容遺失後重新備份" 0 "$(backup)"
    R="$W/remote2/uploads/manifests/$(basename "$(latest)")"
    ok "從異地副本還原" 0 "$(restore "$R" "$W/r5")"
    ok "  內容相同" 0 "$(same "$W/src" "$W/r5")"
    BACKUP_RCLONE_REMOTES="nosuchremote:x"; sleep 1
    ok "異地上傳失敗要報錯" 1 "$(backup)"
    unset BACKUP_RCLONE_REMOTES
else
    echo "⏭  沒有 rclone，略過異地上傳"
fi

M="$(latest)"
OBJ="$(find "$W/b/uploads/objects" -type f | head -1)"
mv "$OBJ" "$W/kept"
ok "少一份內容時還原要報錯" 1 "$(restore "$M" "$W/r6")"
echo broken > "$OBJ"
ok "內容損毀時還原要報錯" 1 "$(restore "$M" "$W/r7")"
mv "$W/kept" "$OBJ"
mkdir -m 700 "$W/nokey"
ok "沒有私鑰時還原要報錯" 1 "$(GNUPGHOME="$W/nokey" restore "$M" "$W/r8")"
mkdir -p "$W/evil/manifests" "$W/evil/objects"
echo "$(printf 'a%.0s' {1..64})  ../../out" > "$W/evil/manifests/m.txt"
ok "清單含 .. 時要拒絕" 1 "$(restore "$W/evil/manifests/m.txt" "$W/r9")"

ok "要求加密卻沒設定收件者時報錯" 1 "$(BACKUP_GPG_RECIPIENT="" backup)"
mv "$W/src" "$W/src.bak"; mkdir "$W/src"
ok "附件目錄突然變空時報錯" 1 "$(backup)"
rmdir "$W/src"
ok "附件目錄不存在時報錯" 1 "$(backup)"

[ "$FAILED" -eq 0 ] && echo "全部通過"
exit "$FAILED"
