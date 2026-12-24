#!/bin/bash
# pg_restore.sh 的測試：對真的 PostgreSQL 跑備份 → 還原，涵蓋成功與失敗路徑。
#
# 需要 PostgreSQL 16 client、gpg，以及可建立資料庫的連線（PGHOST / PGPORT / PGUSER / PGPASSWORD）。
# 只會建立並刪除名稱以 restore_test_ 開頭的資料庫。
# 用法: PGHOST=localhost PGUSER=postgres bash scripts/backup/test_pg_restore.sh

set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC="restore_test_src_$$"
DST="restore_test_dst_$$"
WORK="$(mktemp -d)"
export GNUPGHOME="$WORK/gnupg" DB_HOST="${PGHOST:-localhost}" DB_USER="${PGUSER:-postgres}" DB_PASSWORD="${PGPASSWORD:-}"
unset POSTGRES_PASSWORD_FILE
mkdir -m 700 "$GNUPGHOME"
FAILED=0

cleanup() {
    dropdb --if-exists "$SRC"; dropdb --if-exists "$DST"
    gpgconf --kill gpg-agent 2>/dev/null
    rm -rf "$WORK"
}
trap cleanup EXIT

sql() { psql -X -q -tA -v ON_ERROR_STOP=1 -d "$1" -c "$2"; }
fresh_dst() { dropdb --if-exists "$DST" 2>/dev/null; createdb "$DST"; }

# check <說明> <預期 ok|fail> <輸出必含文字> <備份檔> [環境變數...]
check() {
    local name="$1" want="$2" text="$3" file="$4" out rc got; shift 4
    out="$(echo yes | env POSTGRES_DB="$DST" "$@" bash "$HERE/pg_restore.sh" "$file" 2>&1)"; rc=$?
    [ "$rc" -eq 0 ] && got=ok || got=fail
    if [ "$got" = "$want" ] && [[ "$out" == *"$text"* ]]; then
        echo "✅ $name"
    else
        echo "❌ $name（exit=$rc）"; echo "$out"; FAILED=1
    fi
}
expect() {
    if [ "$2" = "$3" ]; then echo "✅ $1"; else echo "❌ $1：預期 $2，實際 $3"; FAILED=1; fi
}

set -e
createdb "$SRC"
sql "$SRC" "CREATE TABLE t(id int PRIMARY KEY); INSERT INTO t VALUES (1),(2);
  CREATE TABLE part(id int PRIMARY KEY) PARTITION BY RANGE (id);
  CREATE TABLE part_1 PARTITION OF part FOR VALUES FROM (0) TO (10);"
gpg --batch --quiet --passphrase '' --quick-gen-key restore-test@example.invalid rsa2048 encrypt never
pg_dump -Fc "$SRC" | gzip > "$WORK/b.sql.gz"
gpg --batch --quiet --trust-model always -r restore-test@example.invalid -o "$WORK/b.sql.gz.gpg" -e "$WORK/b.sql.gz"
pg_dump "$SRC" | gzip > "$WORK/plain.sql.gz"
{ pg_dump "$SRC"; echo "SELECT no_such_function();"; } | gzip > "$WORK/badplain.sql.gz"
head -c 200 "$WORK/b.sql.gz" > "$WORK/truncated.sql.gz"
set +e

for f in b.sql.gz.gpg b.sql.gz plain.sql.gz; do
    fresh_dst
    check "還原 $f 到空資料庫" ok "還原完成" "$WORK/$f"
    expect "  $f 資料筆數" 2 "$(sql "$DST" 'SELECT count(*) FROM t')"
done

sql "$DST" "INSERT INTO t VALUES (3)"
check "覆蓋既有資料" ok "還原完成" "$WORK/b.sql.gz.gpg"
expect "  回到備份時的筆數" 2 "$(sql "$DST" 'SELECT count(*) FROM t')"

sql "$DST" "INSERT INTO t VALUES (3); CREATE VIEW newer AS SELECT * FROM t"
check "目標比備份新時仍可還原" ok "還原完成" "$WORK/b.sql.gz"
expect "  備份沒有的物件已移除" 0 "$(sql "$DST" "SELECT count(*) FROM pg_views WHERE viewname='newer'")"

sql "$DST" "INSERT INTO t VALUES (3)"
check "還原中途出錯時失敗" fail "還原失敗" "$WORK/badplain.sql.gz"
expect "  失敗後資料維持原狀" 3 "$(sql "$DST" 'SELECT count(*) FROM t')"

check "連不上資料庫時失敗" fail "無法連線" "$WORK/b.sql.gz" DB_HOST=/nonexistent
check "備份檔損毀時失敗" fail "解壓縮失敗" "$WORK/truncated.sql.gz"
mkdir -m 700 "$WORK/nokey"
check "沒有私鑰時失敗" fail "GPG 解密失敗" "$WORK/b.sql.gz.gpg" GNUPGHOME="$WORK/nokey"

[ "$FAILED" -eq 0 ] && echo "全部通過"
exit "$FAILED"
