-- 退回 030_protocol_version_amendment.sql：資料庫由 030 回到 029。用法與規範見本目錄 README.md。
-- 會失去的資料：計畫書版本與變更申請的對應。計畫書內容與版本都保留；
--   但再次更新後，先前已套用的變更會被視為「尚未套用」，需人工核對。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 30 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 30，沒有做任何變更', v;
    END IF;
END $$;

DROP INDEX public.idx_protocol_versions_amendment_id;
ALTER TABLE public.protocol_versions DROP COLUMN amendment_id;

DELETE FROM public._sqlx_migrations WHERE version = 30;
COMMIT;
