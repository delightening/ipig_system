#!/usr/bin/env bash
# 在空白資料庫驗證退回檔：每一號退回後的結構要與更新前相同，並能從最新連續退到 029 再更新回來。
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

up "$BASE"
last="$BASE"
fail=0

# 每一號各自往返：更新前的結構 → 更新 → 退回，前後要相同，再更新一次接著測下一號。
# 逐號比對而非全部退完才比，才不會讓某一號無法還原的部分（例如列舉值）算到更早的編號上。
for name in "${downs[@]}"; do
  v=$((10#${name%%_*}))
  dump before
  up "$v"
  psql "$URL" -Xq -f "$MIG/down/$name"
  dump after
  if diff -u "$TMP/before" "$TMP/after" > "$TMP/diff"; then
    echo "✅ $name 退回後結構與更新前相同"
  elif grep -q '^-- 結構無法完全還原：.' "$MIG/down/$name"; then
    echo "⚠️  $name 已聲明無法完全還原，差異如下："; cat "$TMP/diff"
  else
    echo "::error::$name 退回後結構與更新前不同"; cat "$TMP/diff"; fail=1
  fi
  up "$v"
  last="$v"
done
dump latest

# 實際退版的走法：從最新一號連續退到底，再重新更新到最新
for ((i = ${#downs[@]} - 1; i >= 0; i--)); do
  psql "$URL" -Xq -f "$MIG/down/${downs[i]}"
done
echo "✅ 從第 $last 號連續退回到第 $BASE 號"

up "$last"; dump after
if diff -u "$TMP/latest" "$TMP/after"; then
  echo "✅ 退回後重新更新到第 $last 號，結構相同"
else
  echo "::error::退回後重新更新，結構與原本的第 $last 號不同"; fail=1
fi
exit "$fail"
