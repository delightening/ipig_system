#!/usr/bin/env bash
# 在空白資料庫逐號更新到最新，再逐號退回到 029，每退一號就比對結構，最後重新更新到最新。
# 需要 sqlx、psql、pg_dump。用法：test-migration-down.sh <連線字串>
# ⚠️ 資料庫必須是空的；已有任何 migration 紀錄或資料表就拒絕執行。
set -euo pipefail

URL="${1:?用法：test-migration-down.sh <空白資料庫的連線字串>}"
BASE=29 # 030 起才有退回檔
MIG="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../backend/migrations" && pwd)"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

[ "$(psql "$URL" -XAtc "SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")" = 0 ] \
  || { echo "資料庫不是空的，拒絕執行" >&2; exit 1; }

up() { sqlx migrate run --source "$MIG" --database-url "$URL" --target-version "$1" > /dev/null; }
# \restrict 的代碼每次不同，須濾掉
dump() { pg_dump "$URL" --schema-only --no-owner | grep -vE '^\\(un)?restrict ' > "$TMP/$1"; }

downs=()
for f in "$MIG"/[0-9]*_*.sql; do
  name="$(basename "$f")"
  [ $((10#${name%%_*})) -le "$BASE" ] || downs+=("$name")
done

up "$BASE"; dump "$BASE"
for name in "${downs[@]}"; do
  v=$((10#${name%%_*}))
  up "$v"; dump "$v"
done
last=$v

fail=0
for ((i = ${#downs[@]} - 1; i >= 0; i--)); do
  name="${downs[i]}"
  v=$((10#${name%%_*}))
  psql "$URL" -Xq -f "$MIG/down/$name"
  dump after
  if diff -u "$TMP/$((v - 1))" "$TMP/after" > "$TMP/diff"; then
    echo "✅ $name 退回後與第 $((v - 1)) 號結構相同"
  elif grep -q '^-- 結構無法完全還原：.' "$MIG/down/$name"; then
    echo "⚠️  $name 已聲明無法完全還原，差異如下："; cat "$TMP/diff"
  else
    echo "::error::$name 退回後與第 $((v - 1)) 號結構不同"; cat "$TMP/diff"; fail=1
  fi
done

up "$last"; dump after
if diff -u "$TMP/$last" "$TMP/after"; then
  echo "✅ 退回後重新更新到第 $last 號，結構相同"
else
  echo "::error::退回後重新更新，結構與原本的第 $last 號不同"; fail=1
fi
exit "$fail"
