#!/usr/bin/env bash
# check-migration-down.sh 的回歸測試：該擋的要擋，不該擋的不擋。
set -euo pipefail

CHECK="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/check-migration-down.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
fail=0

reset() {
  rm -rf "${TMP:?}/m"
  mkdir -p "$TMP/m/down"
  touch "$TMP/m/029_old.sql" "$TMP/m/030_new.sql"
  cat > "$TMP/m/down/030_new.sql" <<'SQL'
-- 會失去的資料：無
\set ON_ERROR_STOP on
BEGIN;
    IF v IS DISTINCT FROM 30 THEN
DELETE FROM public._sqlx_migrations WHERE version = 30;
COMMIT;
SQL
}
expect() { # <0|1> <說明>
  local rc=0
  bash "$CHECK" "$TMP/m" > /dev/null 2>&1 || rc=$?
  if [ "$rc" -eq "$1" ]; then echo "  ok   $2"; else echo "  FAIL $2（exit $rc，預期 $1）"; fail=1; fi
}

reset; expect 0 "有退回檔就通過，029 以前不要求"
reset; rm "$TMP/m/down/030_new.sql"; expect 1 "缺退回檔"
reset; touch "$TMP/m/031_next.sql"; expect 1 "只有部分有退回檔"
reset; mv "$TMP/m/down/030_new.sql" "$TMP/m/down/030_other.sql"; expect 1 "檔名不同"
reset; touch "$TMP/m/down/028_gone.sql"; expect 1 "退回檔沒有對應的 migration"
reset; : > "$TMP/m/down/030_new.sql"; expect 1 "空的退回檔"
for line in '會失去的資料' 'ON_ERROR_STOP' 'BEGIN;' 'IS DISTINCT' 'DELETE FROM' 'COMMIT;'; do
  reset; sed -i "/$line/d" "$TMP/m/down/030_new.sql"; expect 1 "缺少 $line"
done
reset; sed -i 's/version = 30/version = 31/' "$TMP/m/down/030_new.sql"; expect 1 "刪錯版本號"
rm -rf "${TMP:?}/m"; mkdir "$TMP/m"; expect 1 "目錄沒有任何 migration"

[ "$fail" -eq 0 ] && echo "全部通過"
exit "$fail"
