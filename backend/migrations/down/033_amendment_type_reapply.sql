-- ============================================================================
-- down/033_amendment_type_reapply.sql：退回 033（變更申請「重大變更」類別）
-- ============================================================================
-- 執行方式：先停止後端，再用 psql 執行本檔。只退回 033 這一號，須先退回 034。
--
-- 會失去的資料：無。只還原欄位說明。
--
-- 結構無法完全還原：PostgreSQL 不能移除列舉值，REAPPLY 會留著
--
-- 不會還原的部分：
--   1. 列舉值 REAPPLY：沒有資料使用時不影響舊版。
--      之後重新套用 033 也不會出錯（ADD VALUE IF NOT EXISTS）。
--   2. 新版期間建立的變更申請保留 C 流水號與 revision_number = 0。舊版讀得到，
--      但核准時不會再換成 R 編號，須人工處理。
--
-- 若已有分類為重大變更（REAPPLY）的申請，舊版程式無法讀取，本檔會中止且不做任何變更。
\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    current_version bigint;
    reapply_count bigint;
BEGIN
    SELECT max(version) INTO current_version FROM public._sqlx_migrations;
    IF current_version IS DISTINCT FROM 33 THEN
        RAISE EXCEPTION '目前資料庫版本是 %，不是 33，不能執行 033 的退回檔', current_version;
    END IF;

    SELECT count(*) INTO reapply_count
    FROM public.amendments WHERE amendment_type::text = 'REAPPLY';
    IF reapply_count > 0 THEN
        RAISE EXCEPTION '已有 % 筆變更申請分類為重大變更（REAPPLY），舊版程式無法讀取，中止退回', reapply_count;
    END IF;
END
$$;

-- 033 之前這個欄位沒有說明
COMMENT ON COLUMN public.amendments.revision_number IS NULL;

DELETE FROM public._sqlx_migrations WHERE version = 33;

COMMIT;
