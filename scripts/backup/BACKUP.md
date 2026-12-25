# iPIG 資料庫備份指南

## 架構

```
┌─────────────┐     pg_dump     ┌──────────┐     rsync      ┌──────┐
│  PostgreSQL │ ──────────────► │  /backups │ ─────────────► │  NAS │
│   (db)      │                 │  (volume) │                │      │
└─────────────┘                 └──────────┘                └──────┘
       ↑                              ↑
       │                              │
   db-backup 容器（cron 排程）
```

## 快速開始

### 環境變數（.env）

```env
# 備份排程（cron 格式，預設每天凌晨 2:00）
BACKUP_SCHEDULE=0 2 * * *

# 備份保留天數（預設 30 天）
BACKUP_RETENTION_DAYS=30

# 異地備份目標（rsync 格式，留空則跳過）
RSYNC_TARGET=user@nas:/volume1/backups/ipig

# 啟動時立即執行一次備份
BACKUP_ON_START=false
```

### 啟動備份服務

```bash
docker compose up -d db-backup
```

**生產環境**：使用 `docker-compose.prod.yml` 時，db-backup 改由 Docker Secret `db_password` 提供密碼（`POSTGRES_PASSWORD_FILE=/run/secrets/db_password`），腳本會優先從該檔讀取，密碼不會出現在 process listing。

## 手動備份

```bash
# 進入容器執行備份
docker compose exec db-backup /usr/local/bin/pg_backup.sh

# 或直接在主機執行 pg_dump
docker compose exec db pg_dump -U postgres ipig_db | gzip > backup.sql.gz
```

## 還原

### 自動化腳本（推薦）

```bash
# 從備份容器執行（備份檔在 volume 內）
docker compose exec db-backup /usr/local/bin/pg_restore.sh /backups/ipig_YYYYMMDD_HHMMSS.sql.gz

# 從主機執行（需掛載備份目錄）
./scripts/backup/pg_restore.sh /path/to/ipig_YYYYMMDD_HHMMSS.sql.gz
```

環境變數：`DB_HOST`、`DB_USER`、`DB_NAME`、`POSTGRES_PASSWORD_FILE` 或 `DB_PASSWORD`（同備份腳本）

- 加密備份（`.sql.gz.gpg`）須在已匯入 GPG 私鑰的環境執行。備份容器只有公鑰，無法解密。
- 還原在單一交易內執行。任何一步失敗就全部回滾並以非零結束，資料庫維持原狀。
- 還原會先清空目標資料庫的 `public` schema，執行前請停止 api 與 outbox-worker。
- 不還原資料表權限，Grafana 唯讀帳號（`grafana_readonly`）的授權需重新設定。

### 手動還原

還原到新建的空資料庫，確認無誤後再對調名稱。不要對既有資料庫使用 `pg_restore --clean`：本系統有分割表，刪除繼承來的約束時必定出錯。

```bash
# 備份檔解密、解壓後得到 dump（custom format）
docker cp dump ipig-db:/tmp/dump
docker compose exec db createdb -U postgres ipig_restore
docker compose exec db pg_restore -U postgres --exit-on-error --no-owner -d ipig_restore /tmp/dump
docker compose exec db rm /tmp/dump
```

## 上傳附件

`pg_backup.sh` 備份完資料庫後，會接著執行 `uploads_backup.sh` 備份附件。附件備份失敗時，整次備份視為失敗，會觸發備份逾時告警。

- 每個檔案只存一次、逐檔加密，存放在 `/backups/uploads/objects/`。第一次會處理全部附件，之後只處理新檔。
- 每次另存一份當天的完整清單在 `/backups/uploads/manifests/`。
- 有設定 `BACKUP_RCLONE_REMOTES` 時，一併上傳到 `<remote>/uploads/`。
- 本機會多用約一份附件總量的磁碟空間。

### 還原附件

在已匯入 GPG 私鑰的主機上執行（Windows 使用 Git Bash）：

```bash
docker cp ipig-db-backup:/backups/uploads ./uploads-backup
bash scripts/backup/uploads_restore.sh ./uploads-backup/manifests/uploads_YYYYMMDD_HHMMSS.txt.gpg ./uploads-restored
```

- 只會還原到新的空目錄，並逐檔核對內容。任何檔案缺少或損毀都會列出，並以非零結束。
- 確認無誤後停止 api，把原本的附件目錄改名保留，再換上還原的目錄。
- 資料庫與附件請選同一天的備份。

## 異地備份（rsync 到 NAS）

### SSH 金鑰設定

```bash
# 1. 產生金鑰（在主機上）
ssh-keygen -t ed25519 -f ~/.ssh/ipig_backup -N ""

# 2. 將公鑰加入 NAS
ssh-copy-id -i ~/.ssh/ipig_backup.pub user@nas

# 3. 將私鑰掛載到容器（docker-compose.yml）
volumes:
  - ~/.ssh/ipig_backup:/root/.ssh/id_ed25519:ro
  - ~/.ssh/known_hosts:/root/.ssh/known_hosts:ro
```

## 查看備份日誌

```bash
docker compose logs db-backup --tail 50
```

## 備份檔案位置

備份檔案儲存在 Docker volume `db_backups` 中：

```bash
# 列出所有備份
docker compose exec db-backup ls -lah /backups/

# 複製到主機
docker cp ipig-db-backup:/backups/ipig_db_YYYYMMDD_HHMMSS.sql.gz ./
```
