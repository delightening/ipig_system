-- ============================================================================
-- 029_audit_trigger_seal_cols.sql
-- user_activity_logs immutable trigger 補封 HMAC 欄位
-- ============================================================================
-- 編號：029。使用者 2026-12-11 指示取 029；028 為 audit_known_breaks_bound_hash（#278）。
--
-- 對應：稽核修復計畫 P0-1。
-- 影響物件：public.check_user_activity_logs_immutable()（函式本體）。
--           掛載它的 trigger `trg_user_activity_logs_immutable`（BEFORE UPDATE，FOR EACH ROW，
--           掛在分區表 user_activity_logs 的 parent、各分區共用）不重建、不動。
-- 影響表：user_activity_logs（分區表）。不改資料、不改 schema、不重建索引。
--
-- ## 為什麼要改
--
-- 原函式逐欄列舉 `OLD.x IS DISTINCT FROM NEW.x`，只涵蓋 32 欄中的 27 欄，漏掉
-- integrity_hash、previous_hash、hmac_version、extra_input、impersonated_by_user_id。
-- 前四欄正是 HMAC 鏈的封印與驗鏈輸入；impersonated_by_user_id 是 HMAC 輸入的一部分
-- （冒名者身分）。逐欄列舉是 fail-open：日後 ALTER TABLE 新增的欄位自動變成沒人保護的破口。
--
-- ## 設計約束（為什麼不能把四個封印欄一律凍結）
--
-- 合法寫入流程是「INSERT 一列（封印欄為 NULL），同交易再 UPDATE 這四欄」
-- （services/audit.rs compute_and_store_hmac_tx）；另有 bin/backfill_hmac_version.rs 對
-- hmac_version 為 NULL 的歷史列補一次版本。一律凍結會讓所有稽核寫入失敗。
--
-- ## 新規則
--
-- 1. 封印欄（integrity_hash, previous_hash, hmac_version, extra_input）：
--    各欄「OLD 為 NULL → NEW 有值」允許一次；OLD 非 NULL 之後任何改動（含改回 NULL）一律擋。
--    OLD 非 NULL 且值不變（UPDATE 同值）視為未改動，放行。
-- 2. 其餘所有欄位（含 impersonated_by_user_id、日後新增的欄位）：一律不可改。
-- 3. 兩類欄位用**同一種比較方式**：從 `pg_attribute` 取 `TG_RELID` 的實際欄位清單
--    （`attnum > 0 AND NOT attisdropped`），逐欄以**該欄的原始型別**做
--    `IS DISTINCT FROM`，不經任何型別轉換（封印欄多一個 `OLD IS NOT NULL` 前提）。
--    欄位清單取自 catalog 而非寫死，所以日後新增的欄位下一次觸發就自動納入（fail-closed）。
-- 4. 錯誤訊息列出被改的欄位名（排序、各一次）；沿用既有的 ERRCODE
--    （RAISE EXCEPTION 預設 P0001）與訊息前綴、HINT。
--
-- ## 為什麼不走 to_jsonb(整列) 比對：那層轉換有損
--
-- 本檔初版對非封印欄的做法是「`to_jsonb(OLD)` / `to_jsonb(NEW)` 扣掉封印欄後逐 key
-- EXCEPT」。問題在 `to_jsonb(整列)` 不是無損的，而有損就是護欄的破口。postgres 16.16
-- 實測（比較 `to_jsonb(ROW(x)) -> 'f1'`，即初版實際使用的形式），本表用到的 11 種欄位
-- 型別裡有兩類會把「SQL 上不同的值」壓成同一個 JSON 值：
--
-- 1. jsonb 欄（actor_roles, before_data, after_data）：SQL NULL 與 `'null'::jsonb` 壓成
--    同一個 JSON null，兩個方向都看不出差異。HMAC encoder 對兩者編碼不同
--    （`services/audit.rs::canonical_bytes`：`None` → 空字串、`Some(Value::Null)` → `"null"`），
--    互換等於動到驗鏈輸入（CodeRabbit PR #329 PRRT_kwDOUAo7ss7FrPlR，Major）。
-- 2. 陣列欄（changed_fields text[]）：陣列**下界**不保留。`ARRAY['x']::text[]` 與
--    `'[0:0]={x}'::text[]` 在 SQL 上是不同的值（`IS DISTINCT FROM` 為真），轉 jsonb 後
--    都是 `["x"]`。後果不抽象：SQLx 0.9.1 解碼 `Vec<String>` 拒絕下界 ≠ 1，而
--    `models/audit.rs` 的 `changed_fields` 是 `Option<Vec<String>>`，所以「只改下界」的
--    UPDATE 會讓那一列在活動列表查詢與驗鏈載入時**整列讀取失敗**；002_schema.sql 的
--    舊逐欄 `IS DISTINCT FROM` 本來擋得住（CodeRabbit PR #329 第二輪，Major）。
--
-- 初版曾針對第 1 類補「第 1b 步」：逐欄明列三個 jsonb 欄再做一次 SQL 層
-- `IS DISTINCT FROM`。那是逐型別、逐欄的補丁——只蓋住當時已知的三個 jsonb 欄，
-- 完全沒蓋到第 2 類，日後新增的 jsonb 欄位也不會自動納入。
-- 根因不是「jsonb 很特別」，是「整列轉 jsonb 比對有損」；所以本版直接拿掉轉換，
-- 改成逐欄以原始型別比較：兩類一次解決，也不必再維護任何「哪些型別有損」的清單。
--
-- ## 分區：TG_RELID 是分區而不是 parent
--
-- row trigger 掛在 parent，實際觸發的是複製到各分區的那一份，所以 `TG_RELID` 是
-- **分區**的 OID（走 parent 的 UPDATE 也一樣，postgres 16.16 實測如此），OLD / NEW 也是
-- 該分區的 rowtype。分區與 parent 的欄位集合由 PostgreSQL 強制一致（建分區與 ATTACH
-- PARTITION 的前提），故從 `TG_RELID` 取清單與從 parent 取清單等價，且以欄名取值永遠
-- 對得上。`tests/audit_trigger_seal_cols.rs::partition_level_update_is_checked_the_same_way`
-- 直接對分區下 UPDATE 驗這條路徑。
--
-- ## 是否需要停機：不需要
--
-- CREATE OR REPLACE FUNCTION 只更新 pg_proc 的一列，不對 user_activity_logs 取表鎖，
-- 進行中的稽核寫入不會被擋；新本體從下一次 UPDATE 觸發起生效（函式 OID 不變，plpgsql 各連線
-- 的快取會隨 pg_proc 變更失效，不需重啟 api）。
-- 額外成本：每次 UPDATE 多一次 pg_attribute 查詢，以及每欄一次動態 SQL——plpgsql 的
-- `EXECUTE` 不快取計畫，32 欄就是每次觸發 32 次重新規劃。這是已知且刻意付的代價。
-- 拋棄式 postgres 16.16 容器（fsync=off、tmpfs、本機）上以「2000 列的合法封印欄 UPDATE」
-- 實測：同一批列、同一句 SQL 各跑 3 次取中位數，另以 trigger 停用當基準線扣掉 UPDATE
-- 本身的成本（含索引維護）：
--   trigger 停用            45.6 ms / 2000 列
--   舊版（整列 to_jsonb）  228.3 ms / 2000 列 → 每列 trigger 成本約 0.091 ms
--   本版（逐欄動態 SQL）   638.4 ms / 2000 列 → 每列 trigger 成本約 0.296 ms
-- 即每一列稽核 UPDATE 多約 0.21 ms，trigger 本身約 3.3 倍；稽核寫入每列 UPDATE 一次。
-- 量到的是 trigger 之間的差異，不是 API 端到端延遲。
-- 成本的主要來源是 EXECUTE 的重新規劃而不是 catalog 查詢：把欄位清單寫死、不查
-- pg_attribute 的對照組是 564.3 ms（每列 0.259 ms），catalog 查詢只占約 0.04 ms/列
-- ——拿掉它換不到多少，卻會失去「新增欄位自動納入」。反過來把 32 欄併成一次大 EXECUTE
-- 更慢（920.9 ms，每列 0.438 ms：一句含 32 個 CASE 的查詢比 32 句小查詢更難規劃），
-- 故採「逐欄一次 EXECUTE」。
-- 部署順序：與應用程式碼無相依（合法寫入流程在新規則下仍通過），可獨立部署、獨立回滾。
--
-- ## 回滾
--
-- 手動套用本檔最後面「Down（手動）」區塊（還原成 002_schema.sql 的舊函式本體，逐字相同）。
-- 驗證方式：套用 up 之前先取 pg_get_functiondef('public.check_user_activity_logs_immutable'::regproc)
-- 存檔；套用 down 之後再取一次，兩者必須逐字相同。回滾只還原函式本體，不影響已寫入的資料。
-- 注意：還原後 P0-1 的漏洞重新出現（封印欄與 impersonated_by_user_id 不受保護）。
--
-- ## 已知殘留風險（本 migration 不處理）
--
-- 1. 尚未封印的舊列：封印欄為 NULL 的既有列（例如 SECURITY 類或較早期的列）仍可被補寫「一次」。
--    這是「NULL→值一次」規則的本質代價：擋得住改寫，擋不住對 NULL 欄位的首次填入；
--    驗鏈（verify_chain_range）仍會重算這類列，補入的值若不對會斷鏈告警。
-- 2. v1/v2 歷史列不回填：舊列的封印欄維持原值，本 migration 不補資料。
-- 3. 具 superuser / 表擁有者權限者可 ALTER TABLE ... DISABLE TRIGGER 繞過（測試 helper
--    with_audit_immutable_trigger_disabled 即用此法）。這是 DB 層護欄的上限，
--    由 013 的 no_truncate 與驗鏈告警共同補強，不在本檔範圍。
-- 4. 分區 parent 上的 row trigger 會複製到各分區；各分區的 trigger 與 parent 共用同一個函式，
--    故函式替換對所有分區立即生效，不需逐分區處理。
-- ============================================================================

CREATE OR REPLACE FUNCTION public.check_user_activity_logs_immutable() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    -- 封印欄：OLD 為 NULL 時允許設值一次；OLD 非 NULL 之後任何改動（含改回 NULL）都擋。
    seal_cols CONSTANT text[] := ARRAY['integrity_hash', 'previous_hash', 'hmac_version', 'extra_input'];
    col text;
    is_changed boolean;
    changed_cols text[] := ARRAY[]::text[];
BEGIN
    -- 逐欄以**該欄的原始型別**比較。欄位清單取自 catalog（而非寫死），所以 ALTER TABLE
    -- 新增的欄位下一次觸發就自動納入（fail-closed）；`ORDER BY` 讓結果本來就排序、各一次。
    -- 不走 to_jsonb(整列)：那層轉換對 jsonb 與陣列欄有損，有損就是破口（詳見檔頭）。
    -- TG_RELID 在分區上觸發時是分區的 OID，欄位與 parent 一致（檔頭「分區」一節）。
    FOR col IN
        SELECT attname::text
          FROM pg_catalog.pg_attribute
         WHERE attrelid = TG_RELID
           AND attnum > 0
           AND NOT attisdropped
         ORDER BY attname::text
    LOOP
        -- 動態 SQL 是「以原始型別比較未知欄位」的唯一途徑：plpgsql 沒有
        -- `OLD.<變數>` 這種語法，而任何把欄位值取出成共同型別的做法都會引回轉換損失。
        -- 欄名一律經 `%I` 轉義；`col` 來自 catalog，不是外部輸入。
        IF col = ANY (seal_cols) THEN
            EXECUTE format(
                'SELECT ($1).%1$I IS NOT NULL AND ($1).%1$I IS DISTINCT FROM ($2).%1$I', col)
               INTO is_changed USING OLD, NEW;
        ELSE
            EXECUTE format('SELECT ($1).%1$I IS DISTINCT FROM ($2).%1$I', col)
               INTO is_changed USING OLD, NEW;
        END IF;

        IF is_changed THEN
            -- `col` 已宣告為 text，故這裡不需要 `::text`
            -- （`text[] || '<無型別字面值>'` 會被解析成 anyarray || anyarray）。
            changed_cols := changed_cols || col;
        END IF;
    END LOOP;

    IF cardinality(changed_cols) > 0 THEN
        RAISE EXCEPTION
            'user_activity_logs: direct modification of log payload is not allowed (integrity enforcement): %',
            array_to_string(changed_cols, ', ')
            USING ERRCODE = 'P0001',
                  HINT = 'HMAC 封印欄（integrity_hash, previous_hash, hmac_version, extra_input）僅允許由 NULL 設值一次；其餘欄位一律不可修改。';
    END IF;

    RETURN NEW;
END;
$$;

COMMENT ON FUNCTION public.check_user_activity_logs_immutable() IS
    'GLP §11.10(e) 稽核不可竄改：封印欄（integrity_hash/previous_hash/hmac_version/extra_input）僅允許 NULL→值 一次，之後不可變；其餘欄位一律不可改。比較方式為「從 pg_attribute 取 TG_RELID 的實際欄位，逐欄以原始型別 IS DISTINCT FROM」——不經 to_jsonb，因為整列轉 jsonb 會壓掉 jsonb 的 SQL NULL ↔ ''null'' 與陣列下界；欄位清單取自 catalog，新增欄位自動納入（fail-closed）。';

-- ============================================================================
-- Down（手動，勿隨 migration 自動執行；以下全為註解）
-- ============================================================================
-- CREATE OR REPLACE FUNCTION public.check_user_activity_logs_immutable() RETURNS trigger
--     LANGUAGE plpgsql
--     AS $$
-- BEGIN
--     IF OLD.id IS DISTINCT FROM NEW.id
--        OR OLD.actor_user_id IS DISTINCT FROM NEW.actor_user_id
--        OR OLD.actor_email IS DISTINCT FROM NEW.actor_email
--        OR OLD.actor_display_name IS DISTINCT FROM NEW.actor_display_name
--        OR (OLD.actor_roles IS DISTINCT FROM NEW.actor_roles)
--        OR OLD.session_id IS DISTINCT FROM NEW.session_id
--        OR OLD.session_started_at IS DISTINCT FROM NEW.session_started_at
--        OR OLD.event_category IS DISTINCT FROM NEW.event_category
--        OR OLD.event_type IS DISTINCT FROM NEW.event_type
--        OR OLD.event_severity IS DISTINCT FROM NEW.event_severity
--        OR OLD.entity_type IS DISTINCT FROM NEW.entity_type
--        OR OLD.entity_id IS DISTINCT FROM NEW.entity_id
--        OR OLD.entity_display_name IS DISTINCT FROM NEW.entity_display_name
--        OR (OLD.before_data IS DISTINCT FROM NEW.before_data)
--        OR (OLD.after_data IS DISTINCT FROM NEW.after_data)
--        OR (OLD.changed_fields IS DISTINCT FROM NEW.changed_fields)
--        OR OLD.ip_address IS DISTINCT FROM NEW.ip_address
--        OR OLD.user_agent IS DISTINCT FROM NEW.user_agent
--        OR OLD.request_path IS DISTINCT FROM NEW.request_path
--        OR OLD.request_method IS DISTINCT FROM NEW.request_method
--        OR OLD.response_status IS DISTINCT FROM NEW.response_status
--        OR OLD.geo_country IS DISTINCT FROM NEW.geo_country
--        OR OLD.geo_city IS DISTINCT FROM NEW.geo_city
--        OR OLD.is_suspicious IS DISTINCT FROM NEW.is_suspicious
--        OR OLD.suspicious_reason IS DISTINCT FROM NEW.suspicious_reason
--        OR OLD.created_at IS DISTINCT FROM NEW.created_at
--        OR OLD.partition_date IS DISTINCT FROM NEW.partition_date
--     THEN
--         RAISE EXCEPTION 'user_activity_logs: direct modification of log payload is not allowed (integrity enforcement)';
--     END IF;
--     RETURN NEW;
-- END;
-- $$;
--
-- COMMENT ON FUNCTION public.check_user_activity_logs_immutable() IS NULL;
