#!/usr/bin/env bash
# 030 以後的每一支 migration 都必須附同名的退回檔（規範見 backend/migrations/down/README.md）。
# 檢查整個目錄而非只看本次新增的檔案：不依賴 diff 基準，也擋得住退回檔事後被刪除或改名。
# 用法：check-migration-down.sh [migrations 目錄]
set -euo pipefail

FIRST=30 # 001-029 早於本規範，不回補
DIR="${1:-backend/migrations}"
bad=0
checked=0
err() { echo "::error::$*"; bad=1; }

for up in "$DIR"/[0-9]*_*.sql; do
  [ -f "$up" ] || { err "$DIR 沒有任何 migration"; break; }
  name="$(basename "$up")"
  version=$((10#${name%%_*}))
  [ "$version" -ge "$FIRST" ] || continue
  checked=$((checked + 1))
  down="$DIR/down/$name"
  if [ ! -f "$down" ]; then
    err "$name 缺少退回檔 $down（範本：$DIR/down/TEMPLATE.sql）"
    continue
  fi
  grep -qxF '\set ON_ERROR_STOP on' "$down" || err "$down 缺少 \\set ON_ERROR_STOP on"
  grep -qx 'BEGIN;' "$down" || err "$down 缺少 BEGIN;"
  grep -qx 'COMMIT;' "$down" || err "$down 缺少 COMMIT;"
  grep -q '^-- 會失去的資料：.' "$down" || err "$down 檔頭沒有寫「會失去的資料」"
  grep -qE "IS DISTINCT FROM $version THEN" "$down" || err "$down 沒有確認資料庫目前在第 $version 號"
  grep -qxE "DELETE FROM public\._sqlx_migrations WHERE version = $version;" "$down" \
    || err "$down 沒有刪除第 $version 號的更新紀錄"
done

for down in "$DIR"/down/[0-9]*.sql; do
  [ -f "$down" ] || continue
  [ -f "$DIR/$(basename "$down")" ] || err "$down 沒有對應的 migration"
done

[ "$bad" -eq 0 ] || exit 1
echo "✅ 030 以後的 $checked 支 migration 都有退回檔"
