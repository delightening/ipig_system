#!/bin/bash
# iPig 資料庫還原腳本（P1-R4-10）
# 用法: ./pg_restore.sh <備份檔案路徑>
# 範例: ./pg_restore.sh /backups/ipig_20260228_020000.sql.gz.gpg
#
# 還原在單一交易內執行：任何一步失敗就整批回滾、以非零結束，目標資料庫維持原狀。

set -euo pipefail

BACKUP_FILE="${1:-}"
DB_HOST="${DB_HOST:-db}"
DB_USER="${DB_USER:-postgres}"
DB_NAME="${POSTGRES_DB:-${DB_NAME:-ipig_db}}"

# 與 pg_backup.sh 相同：優先讀 Docker Secret 檔
if [[ -n "${POSTGRES_PASSWORD_FILE:-}" && -f "$POSTGRES_PASSWORD_FILE" ]]; then
    PGPASSWORD="$(cat "$POSTGRES_PASSWORD_FILE")"
    export PGPASSWORD
elif [[ -n "${DB_PASSWORD:-}" ]]; then
    export PGPASSWORD="$DB_PASSWORD"
fi

usage() {
    echo "用法: $0 <備份檔案路徑>"
    echo "  備份檔案應為 .sql.gz 或 .sql.gz.gpg 格式"
    echo ""
    echo "環境變數:"
    echo "  DB_HOST     資料庫主機（預設: db）"
    echo "  DB_USER     資料庫使用者（預設: postgres）"
    echo "  DB_NAME     資料庫名稱（預設讀 POSTGRES_DB，再 fallback ipig_db）"
    echo "  POSTGRES_PASSWORD_FILE / DB_PASSWORD  資料庫密碼（前者優先）"
    exit 1
}

fail() {
    echo "錯誤: $*" >&2
    exit 1
}

if [[ -z "$BACKUP_FILE" ]]; then
    echo "錯誤: 請指定備份檔案路徑" >&2
    usage
fi
[[ -f "$BACKUP_FILE" ]] || fail "備份檔案不存在: $BACKUP_FILE"

# 解密與解壓的明文暫存檔含個資，不論成敗都要清掉
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

RESTORE_INPUT="$BACKUP_FILE"
# 解密後的暫存檔沒有副檔名，是否需要解壓要看原始檔名（去掉 .gpg）
INNER_NAME="${BACKUP_FILE%.gpg}"

if [[ "$BACKUP_FILE" == *.gpg ]]; then
    echo "解密備份檔案..."
    gpg --decrypt "$BACKUP_FILE" > "$WORK_DIR/decrypted" \
        || fail "GPG 解密失敗。備份容器只有公鑰，須在已匯入私鑰的環境執行"
    RESTORE_INPUT="$WORK_DIR/decrypted"
fi

if [[ "$INNER_NAME" == *.gz ]]; then
    echo "解壓縮備份..."
    gunzip -c < "$RESTORE_INPUT" > "$WORK_DIR/dump" || fail "解壓縮失敗，備份檔可能損毀"
    RESTORE_INPUT="$WORK_DIR/dump"
fi

echo "驗證備份完整性..."
if pg_restore --list "$RESTORE_INPUT" > /dev/null 2>&1; then
    echo "備份格式正確（custom format）"
    # 先完整轉成 SQL 檔再執行；若用管道，轉檔中途失敗時 psql 會把前半段提交
    pg_restore --no-owner --no-acl -f "$WORK_DIR/restore.sql" "$RESTORE_INPUT" \
        || fail "備份內容無法讀取，備份檔可能損毀"
    RESTORE_INPUT="$WORK_DIR/restore.sql"
elif head -c 4096 "$RESTORE_INPUT" | grep -aE '^(--|CREATE |DROP |SET )' > /dev/null; then
    echo "備份格式為 plain SQL"
else
    fail "無法識別備份格式"
fi

PSQL=(psql -X -h "$DB_HOST" -U "$DB_USER" -d "$DB_NAME" -v ON_ERROR_STOP=1)
"${PSQL[@]}" -tAc 'SELECT 1' > /dev/null || fail "無法連線至資料庫 $DB_HOST / $DB_NAME，未執行還原"

echo "即將還原至: $DB_HOST / $DB_NAME"
echo "警告: 此操作將覆蓋現有資料！"
read -r -p "輸入 'yes' 確認繼續: " confirm
if [[ "$confirm" != "yes" ]]; then
    echo "已取消"
    exit 0
fi

echo "[$(date -Iseconds)] 開始還原..."
# 不用 pg_restore --clean：本系統有分割表，--clean 會逐一刪除繼承來的約束而必定出錯。
# 改在同一個交易內清空 public schema 再載入，目標比備份新時也能還原。
cat > "$WORK_DIR/reset.sql" <<'SQL'
SET client_min_messages = warning;
DROP SCHEMA IF EXISTS public CASCADE;
CREATE SCHEMA public;
GRANT USAGE ON SCHEMA public TO PUBLIC;
SQL
"${PSQL[@]}" --quiet --single-transaction -f "$WORK_DIR/reset.sql" -f "$RESTORE_INPUT" > /dev/null \
    || fail "還原失敗，已全部回滾，資料庫維持原狀"

echo "驗證還原結果..."
TABLES="$("${PSQL[@]}" -tAc "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema='public'")" \
    || fail "還原後無法查詢資料庫，請人工確認"
[[ "$TABLES" -gt 0 ]] || fail "還原後 public schema 沒有任何資料表"
echo "[$(date -Iseconds)] 還原完成，public schema 中共 $TABLES 個資料表"
