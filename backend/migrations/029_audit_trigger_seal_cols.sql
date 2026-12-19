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
-- 2. 其餘所有欄位（含 impersonated_by_user_id、日後新增的欄位）：
--    把整列轉 jsonb、扣掉封印欄後逐 key 比對，有差即擋。fail-closed；寫法仿
--    012_locked_record_write_guards.sql。
-- 2b. jsonb 欄位（actor_roles, before_data, after_data）另加 SQL 層
--    `OLD.x IS DISTINCT FROM NEW.x`（函式本體標為「第 1b 步」）：整列 to_jsonb 會把
--    「SQL NULL」與「jsonb 'null'」壓成同一個 JSON null，規則 2 兩個方向都分不出來（見下節）。
-- 3. 錯誤訊息列出被改的欄位名（三個來源去重後排序）；沿用既有的 ERRCODE
--    （RAISE EXCEPTION 預設 P0001）與訊息前綴。
--
-- ## 為什麼整列比對還不夠：jsonb 的 SQL NULL ↔ JSON `null`
--
-- `to_jsonb(OLD)` 對「SQL NULL 的 jsonb 欄」與「值為 `'null'::jsonb` 的 jsonb 欄」
-- 產生同一個 JSON null，規則 2（函式本體第 1 步）的 EXCEPT 因此兩個方向都看不出差異
-- （postgres 16 實測：`to_jsonb(ROW(NULL::jsonb)) -> 'f1'` 與
-- `to_jsonb(ROW('null'::jsonb)) -> 'f1'` 為 `IS NOT DISTINCT FROM`）。
-- 也就是說 `UPDATE user_activity_logs SET before_data = 'null'::jsonb WHERE id = ...`
-- （原值為 SQL NULL）與其反向都會被放行，`after_data` / `actor_roles` 亦同。
-- 被取代的逐欄 `IS DISTINCT FROM` 寫法擋得住這一手，所以這是本次改寫的退化。
--
-- 這不是無害的等價改寫：HMAC encoder 對兩者編碼不同
-- （`services/audit.rs::canonical_bytes`：`None` → 空字串、`Some(Value::Null)` → `"null"`），
-- 所以互換會動到驗鏈輸入。驗鏈（verify_chain_range）事後算得出來，但 DB 層當下擋不住，
-- 而 DB 層護欄的職責就是當下擋住（CodeRabbit PR #329 PRRT_kwDOUAo7ss7FrPlR，Major）。
--
-- 只有 jsonb 型別有這個塌陷：`text` 的字串 `'null'` 轉成 JSON 字串 `"null"`、
-- `text[]` 的空陣列轉成 `[]`，都與 JSON null 可區分（同日實測 `IS DISTINCT FROM` 為真）。
-- 四個封印欄的型別是 varchar / varchar / smallint / text，沒有一個是 jsonb，
-- 故封印欄規則的 `jsonb_typeof(old_j -> col) <> 'null'` 判斷不受此影響，規則 1 不動。
--
-- 整列比對**保留不動**：它擋的是「日後 ALTER TABLE 新增欄位沒人保護」，與本節無關，
-- 兩者是互補的兩層。規則 2b 只補 jsonb 這三欄，不改變任何其他欄位的判定。
--
-- ## 是否需要停機：不需要
--
-- CREATE OR REPLACE FUNCTION 只更新 pg_proc 的一列，不對 user_activity_logs 取表鎖，
-- 進行中的稽核寫入不會被擋；新本體從下一次 UPDATE 觸發起生效（函式 OID 不變，plpgsql 各連線
-- 的快取會隨 pg_proc 變更失效，不需重啟 api）。
-- 額外成本：每次 UPDATE 多兩次 to_jsonb(row)、三次 jsonb 欄位的 IS DISTINCT FROM，
-- 外加一次 unnest + array_agg 去重；稽核寫入每列 UPDATE 一次，量級為微秒到亞毫秒，
-- before_data / after_data 很大的列稍高。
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
-- 5. 第 1b 步是逐欄明列的，**日後新增的 jsonb 欄位不會自動納入**：新欄位仍受第 1 步保護
--    （任何一般值變動都擋得住），但 SQL NULL ↔ JSON `null` 的互換會留下與本次相同的破口。
--    `tests/audit_trigger_seal_cols.rs::jsonb_columns_are_all_covered_by_sql_level_checks`
--    拿 catalog 的實際 jsonb 欄位集合對照測試涵蓋的欄位，新增時當場紅，提醒一併補這裡。
-- ============================================================================

CREATE OR REPLACE FUNCTION public.check_user_activity_logs_immutable() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
DECLARE
    -- 封印欄：NULL → 值 只允許一次；OLD 非 NULL 後不可再變。
    seal_cols CONSTANT text[] := ARRAY['integrity_hash', 'previous_hash', 'hmac_version', 'extra_input'];
    old_j jsonb := to_jsonb(OLD);
    new_j jsonb := to_jsonb(NEW);
    seal_col text;
    changed_cols text[];
    sealed_changed text[] := ARRAY[]::text[];
    jsonb_changed text[] := ARRAY[]::text[];
BEGIN
    -- 1. 非封印欄：整列 jsonb 扣掉封印欄後比對（兩側 key 集合相同，(key, value) 有差即被改）。
    --    新增欄位會自動落入此範圍（fail-closed）。
    SELECT array_agg(key ORDER BY key)
      INTO changed_cols
      FROM (
          SELECT key, value FROM jsonb_each(old_j - seal_cols)
          EXCEPT
          SELECT key, value FROM jsonb_each(new_j - seal_cols)
      ) AS diff;

    -- 1b. jsonb 欄位補 SQL 層比對：第 1 步看不出「SQL NULL ↔ jsonb 'null'」的互換
    --     （to_jsonb(row) 把兩者壓成同一個 JSON null），兩個方向都要擋。
    --     只有 jsonb 型別需要補；封印欄沒有 jsonb 欄位。詳見檔頭說明。
    --     欄名一律加 `::text`：`text[] || '<無型別字面值>'` 會被解析成 anyarray || anyarray
    --     而試圖把欄名當成陣列字面值（實測 SQLSTATE 22P02 malformed array literal）；
    --     第 2 步的 `|| seal_col` 之所以不需要，是因為 seal_col 已宣告為 text。
    IF OLD.actor_roles IS DISTINCT FROM NEW.actor_roles THEN
        jsonb_changed := jsonb_changed || 'actor_roles'::text;
    END IF;
    IF OLD.before_data IS DISTINCT FROM NEW.before_data THEN
        jsonb_changed := jsonb_changed || 'before_data'::text;
    END IF;
    IF OLD.after_data IS DISTINCT FROM NEW.after_data THEN
        jsonb_changed := jsonb_changed || 'after_data'::text;
    END IF;

    -- 2. 封印欄：OLD 已有值（jsonb 型別非 null）後，值不得再變（含改回 NULL）。
    FOREACH seal_col IN ARRAY seal_cols LOOP
        IF jsonb_typeof(old_j -> seal_col) <> 'null'
           AND (old_j -> seal_col) IS DISTINCT FROM (new_j -> seal_col) THEN
            sealed_changed := sealed_changed || seal_col;
        END IF;
    END LOOP;

    -- 三個來源可能點到同一欄（jsonb 欄被換成另一個非 null 值時，第 1 與 1b 都會命中），
    -- 去重後排序，錯誤訊息才不會出現重複欄名。
    SELECT COALESCE(array_agg(DISTINCT col ORDER BY col), ARRAY[]::text[])
      INTO changed_cols
      FROM unnest(
               COALESCE(changed_cols, ARRAY[]::text[]) || jsonb_changed || sealed_changed
           ) AS u(col);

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
    'GLP §11.10(e) 稽核不可竄改：封印欄（integrity_hash/previous_hash/hmac_version/extra_input）僅允許 NULL→值 一次，之後不可變；其餘欄位整列 jsonb 比對、一律不可改（fail-closed，新增欄位自動納入）；jsonb 欄位（actor_roles/before_data/after_data）另加 SQL 層 IS DISTINCT FROM，因整列 to_jsonb 分不出 SQL NULL 與 jsonb ''null''。';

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
