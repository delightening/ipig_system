# 資料庫退回檔

新版上線後若要退回舊版程式，資料庫也要先退回：後端啟動時若發現資料庫有自己不認得的更新，會拒絕啟動。

030 起，每一支 `backend/migrations/NNN_xxx.sql` 都要有同名的 `backend/migrations/down/NNN_xxx.sql`。這裡的檔案不會自動執行。

## 使用

1. 停掉 `api` 與 `outbox-worker`，並做一次備份。
2. 讀每一支檔頭的「會失去的資料」。
3. 從最新一號開始，一次退一號，直到舊版程式認得的版本：

   ```bash
   docker compose exec -T db sh -c 'psql -U "$POSTGRES_USER" -d "$POSTGRES_DB"' < backend/migrations/down/032_low_stock_company_total.sql
   ```

4. 啟動舊版程式。

每支都在單一交易內執行，並先確認資料庫正好在那一號。順序錯誤或中途失敗時不會有任何變更。

## 撰寫

- 從 `TEMPLATE.sql` 複製，保留版本檢查、交易與最後刪除 `_sqlx_migrations` 紀錄。
- 只退回自己那一號，結構（含欄位說明）要與前一號相同。
- 會失去資料時，在檔頭寫明。舊版程式讀不懂的資料要用 `RAISE EXCEPTION` 中止，不要默默刪除。
- PostgreSQL 無法還原的部分（例如新增的列舉值），加一行 `-- 結構無法完全還原：原因`，自動檢查會列出差異但不擋下。

## 自動檢查

- `scripts/ci/check-migration-down.sh`：030 以後的更新缺少退回檔，或退回檔缺少必要步驟，就擋下。
- `scripts/ci/test-migration-down.sh`：在空白資料庫逐號退回並比對結構，再從最新連續退到 029、重新更新到最新。沒有資料，所以驗證不到資料的損失。
