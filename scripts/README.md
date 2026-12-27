# scripts 目錄說明

本目錄集中存放 iPig 系統的維運、CI、備份、部署與監控腳本。以下依用途分類，便於查找。

---

## 目錄結構

```
scripts/
├── README.md                 # 本說明
├── backup/                   # 資料庫備份與還原
│   ├── BACKUP.md             # 備份流程與環境變數說明
│   ├── Dockerfile.backup     # 備份容器映像
│   ├── entrypoint.sh         # 備份容器 entrypoint（cron 排程）
│   ├── pg_backup.sh          # 手動/排程 pg_dump 備份（含驗證、SHA256）
│   ├── pg_restore.sh         # 從備份還原
│   ├── uploads_backup.sh     # 附件增量備份（由 pg_backup.sh 呼叫）
│   └── uploads_restore.sh    # 依清單還原附件
├── ci/                       # CI 共用腳本
│   ├── resolve-diff-base.sh       # 解析「這次變更該跟誰比」的 git 基準
│   └── test-resolve-diff-base.sh  # 上一支的回歸測試
├── deploy/                   # 正式環境部署
│   ├── gen-secrets.sh        # 產生一套部署用的 secrets（落點是現役 prod 的 secrets/）
│   ├── healthcheck.sh        # 部署後健康檢查
│   ├── rollback.sh           # 回滾至指定 image tag
│   ├── setup-server.sh       # 一次性生產環境設定（GHCR 登入、.env）
│   └── verify-ghcr-image.sh  # 唯讀驗證 CD 已推上 GHCR 的映像
├── dev/                      # 本機開發輔助
│   └── mock-google-oidc.mjs  # 本機模擬用的假 Google OIDC 服務（只綁 127.0.0.1）
├── dr/                       # 災難復原待命機
│   ├── sync-backup-from-r2.ps1       # 定期拉取加密備份並驗 checksum（不解密、不還原）
│   └── test-sync-backup-from-r2.ps1  # 上一支的回歸測試
├── k6/                       # 負載測試
│   ├── README.md             # k6 安裝與執行說明
│   └── load-test.js          # k6 腳本
├── migration/                # migration squash 工具
│   ├── deid-map.example.tsv  # 去識別化對照表範例（真實值放 .local.tsv，不進版控）
│   ├── make-squash-schema.sh # 由乾淨 DB 產生 squash 用的 002_schema.sql
│   └── make-squash-seed.sh   # 由乾淨 DB 產生 squash 用的 003_seed.sql
├── monitor/                  # 監控與維運
│   ├── check_credential_rotation.sh  # 憑證輪換提醒
│   ├── check_disk_space.sh           # 磁碟與 uploads 空間檢查（含 Prometheus）
│   └── record_credential_rotation.sh # 輪換後更新狀態檔
├── qa-chains/                # qa-browse.sh 用的操作序列（login / full-qa / design-review）
├── __tests__/                # pii-scan 的回歸測試與 fixture
└── （根目錄腳本見下方分類）
```

---

## 分類索引

### 啟動與隧道

| 腳本 | 說明 | 用法 |
|------|------|------|
| `start.ps1` | Docker Compose 啟動（本機開發） | `.\scripts\start.ps1` |
| `docker-up.ps1` | 包裝 `docker compose up -d --build`，啟動前先驗證目前的隧道網址 | `.\scripts\docker-up.ps1`，可加 `-NoBuild`、`-SkipCheck` |
| `start_tunnel.ps1` | Cloudflare Quick Tunnel，並更新 `.env` 的 `APP_URL` | `.\scripts\start_tunnel.ps1` 或 `-Port 8080` |
| `start_named_tunnel.ps1` | Cloudflare 具名隧道（生產用） | `.\scripts\start_named_tunnel.ps1`，設定見 `docs/operations/TUNNEL.md` |

### CI / 測試

| 腳本 | 說明 | 用法 |
|------|------|------|
| `run-ci-local.ps1` | 本機完整 CI（Backend/Frontend/E2E/Security/Trivy） | `.\scripts\run-ci-local.ps1`，可加 `-SkipE2E` 等 |
| `run-ci-backend-tests.ps1` | 複現 CI 環境跑後端 `cargo test` | `.\scripts\run-ci-backend-tests.ps1` 或 `-UseExistingDb` |
| `run-ci-e2e-tests.ps1` | 複現 CI 環境跑 Playwright E2E | `.\scripts\run-ci-e2e-tests.ps1` |
| `run-integration-tests.ps1` / `.sh` | 後端 API 整合測試（需本機 Postgres） | `.\scripts\run-integration-tests.ps1` / `./scripts/run-integration-tests.sh` |
| `verify-deps.ps1` / `verify-deps.sh` | 並行驗證前端 + 後端依賴與建置 | `.\scripts\verify-deps.ps1` / `./scripts/verify-deps.sh` |
| `analyze-e2e-logs.sh` | E2E 除錯：分析後端日誌（401、JWT、Session） | `bash scripts/analyze-e2e-logs.sh` |

### 守門與掃描

| 腳本 | 說明 | 用法 |
|------|------|------|
| `pii-scan.mjs` | 個資掃描器，阻擋含疑似個資的 commit／push（husky 與 CI 共用） | `node scripts/pii-scan.mjs --staged` |
| `gen-pii-names.mjs` | 從資料庫產生 pii-scan 用的人名字典（產出檔是個資，已 gitignore） | 見檔頭說明 |
| `check-doc-links.py` | 文件連結守門：新增的行不得指向未公開的目錄，新連結必須存在 | `python3 scripts/check-doc-links.py <base-ref>` 或 `--all` |
| `test_check_doc_links.py` | 上一支的回歸測試 | `python3 scripts/test_check_doc_links.py` |
| `ci_handler_security_scan.sh` | handler 存取控制掃描，會擋 CI | `bash scripts/ci_handler_security_scan.sh` |
| `ci_handler_authz_scan.py` | handler 物件層級授權掃描，只產出待查清單，不擋 CI | `python3 scripts/ci_handler_authz_scan.py` |

### 資料庫與資料

| 腳本 | 說明 | 用法 |
|------|------|------|
| `sync_migrations.ps1` | Migration 同步（Clear / FixChecksums / Manual） | `.\scripts\sync_migrations.ps1` 或 `-Method FixChecksums` |
| `restore_old_dump.ps1` | 舊 dump 還原（含可選備份、migration 同步） | `.\scripts\restore_old_dump.ps1 [-DumpPath <路徑>] [-SkipBackup] [-SkipMigrationSync]` |
| `import-idxf.ps1` | 全庫 IDXF 匯入（JSON 匯出檔） | `.\scripts\import-idxf.ps1 -FilePath "路徑"` 可選 `-Email` `-Password` |
| `gen_expired_stock_report.py` | 把過期庫存的 TSV 匯出轉成可列印的盤點清單 HTML | `python scripts/gen_expired_stock_report.py expired.tsv expired_stock.html` |

**說明**：若還原或遷移後出現 migration checksum 錯誤，請使用 `.\scripts\sync_migrations.ps1 -Method FixChecksums`（文件曾稱 `fix_migration_checksums.ps1`，功能已整合於此）。

### 備份

詳見 **`backup/BACKUP.md`**。摘要：

| 腳本 | 說明 | 用法 |
|------|------|------|
| `backup/pg_backup.sh` | 備份（gzip + 驗證 + SHA256 + 保留天數） | 容器內 cron 或手動執行 |
| `backup/pg_restore.sh` | 從 `.sql.gz` 或 `.sql.gz.gpg` 還原（失敗時全部回滾） | `./scripts/backup/pg_restore.sh /path/to/ipig_YYYYMMDD_HHMMSS.sql.gz` |
| `backup/uploads_backup.sh` | 附件增量備份（逐檔加密、異地上傳） | 由 `pg_backup.sh` 呼叫 |
| `backup/uploads_restore.sh` | 依某一天的清單還原附件到新目錄 | `./scripts/backup/uploads_restore.sh <清單檔> <目的目錄>` |
| `backup/test_uploads_backup.sh` | 附件備份與還原的測試（需 gpg） | `bash scripts/backup/test_uploads_backup.sh` |
| `backup/test_pg_restore.sh` | 還原腳本的測試（需 PostgreSQL 16 與 gpg） | `PGHOST=localhost PGUSER=postgres bash scripts/backup/test_pg_restore.sh` |

### 部署

| 腳本 | 說明 | 用法 |
|------|------|------|
| `deploy/setup-server.sh` | 生產環境一次性設定（GHCR 登入、`.env` 的 `GHCR_OWNER`／`IMAGE_TAG`） | `bash scripts/deploy/setup-server.sh` |
| `deploy/healthcheck.sh` | 部署後 API/Web 健康檢查 | `bash scripts/deploy/healthcheck.sh [MAX_WAIT_SECONDS] [RETRIES]` |
| `deploy/rollback.sh` | 回滾至指定 commit 映像 | `bash scripts/deploy/rollback.sh <commit-sha>` |
| `deploy/gen-secrets.sh` | 產生一套部署用的 secrets。落點是現役 prod 的 `secrets/`，執行前先讀檔頭警告 | 初次佈建 `./scripts/deploy/gen-secrets.sh`；既有部署重跑須加 `--allow-existing` |
| `deploy/verify-ghcr-image.sh` | 唯讀驗證 CD 為某個 commit 建好的 GHCR 映像，不動執行中的容器 | 見檔頭說明 |
| `deploy-prod.ps1` | 把 `main` 最新程式碼部署到 prod 機器的 Docker 容器；更新前先備份，備份失敗就停止；已有另一個部署在執行時也會停止（exit 3） | `.\scripts\deploy-prod.ps1` |
| `auto-deploy-watcher.ps1` | 定期檢查 `origin/main` 有無新 commit，有則觸發 `deploy-prod.ps1` | 由 Task Scheduler 觸發 |
| `install-auto-deploy.ps1` | 註冊執行 `auto-deploy-watcher.ps1` 的 Windows 排程工作 | 需管理員，`.\scripts\install-auto-deploy.ps1` |

### 環境與維運

| 腳本 | 說明 | 用法 |
|------|------|------|
| `validate-env.sh` | 啟動前環境變數檢查（必填/選填、HMAC 長度等） | `./scripts/validate-env.sh`，CI 或 Docker 前執行 |
| `generate-alertmanager-config.sh` | 由環境變數產生 Alertmanager 設定 | `source .env; ./scripts/generate-alertmanager-config.sh` |
| `update_geoip.sh` | MaxMind GeoLite2-City 更新（需 `MAXMIND_LICENSE_KEY`） | `bash scripts/update_geoip.sh` |
| `error-digest.sh` | 從 Loki 拉 ipig-api 的報錯並依錯誤型態彙總 | `bash scripts/error-digest.sh`，需 Loki 在 127.0.0.1:3100 |
| `csp-smoke.mjs` | CSP 切換的冒煙測試：用三種瀏覽器引擎開啟正式網址並回報 CSP 訊息 | `node scripts/csp-smoke.mjs`，`SIMULATE_CUTOVER=1` 可模擬切換後 |
| `qa-browse.sh` | Windows 上讓 gstack browse 保留登入狀態的 QA 輔助腳本 | 搭配 `qa-chains/` 的序列使用 |

### Windows 建置（Rust link.exe）

| 腳本 | 說明 | 用法 |
|------|------|------|
| `load-msvc-env.ps1` | 載入 MSVC 環境（供 `cargo build`） | `. .\scripts\load-msvc-env.ps1`（source 後再 cargo） |
| `build-backend.ps1` | 在 MSVC 環境下一鍵編譯後端 | `.\scripts\build-backend.ps1` 或 `--release` |
| `install-msvc-buildtools.ps1` | 下載安裝 VS Build Tools（C++ workload） | 需管理員，`.\scripts\install-msvc-buildtools.ps1` |
| `install-msvc-buildtools.cmd` | 同上，CMD 入口 | 管理員執行 |

---

## 相關文件

以下 `docs/` 開頭的路徑是內部文件，不隨本公開 repo 發布。

- 備份流程：`scripts/backup/BACKUP.md`
- 部署：`docs/DEPLOYMENT.md`、`docs/operations/infrastructure.md`
- 隧道：`docs/operations/TUNNEL.md`
- 本機 CI：`docs/development/ci-local.md`
- 舊 dump 還原：`docs/database/RESTORE_OLD_DUMP.md`
- 憑證輪換：內部憑證輪換 SOP（不隨本公開 repo 發布）
- k6 壓測：`scripts/k6/README.md`、`docs/assessments/PERFORMANCE_BENCHMARK.md`
