-- 退回 046_protocol_followups.sql：資料庫由 046 回到 045。用法與規範見本目錄 README.md。
-- 會失去的資料：所有計畫更新提醒（內容、建立者、完成紀錄），以及由它產生的待處理通知。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 46 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 46，沒有做任何變更', v;
    END IF;
END $$;

DELETE FROM public.notifications WHERE related_entity_type = 'protocol_followup';
DROP TABLE public.protocol_followups;

DELETE FROM public._sqlx_migrations WHERE version = 46;
COMMIT;
