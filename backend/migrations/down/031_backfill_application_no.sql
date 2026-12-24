-- 退回 031_backfill_application_no.sql：資料庫由 031 回到 030。用法與規範見本目錄 README.md。
-- 會失去的資料：無。補回的申請編號刻意保留：無法與人工填寫的區分，且不影響舊版程式。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 31 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 31，沒有做任何變更', v;
    END IF;
END $$;

COMMENT ON COLUMN public.protocols.application_no IS
    '申請編號（例 APIG-103001），與 iacuc_no（核准編號 PIG-115001）區分；匯入補登用';

DELETE FROM public._sqlx_migrations WHERE version = 31;
COMMIT;
