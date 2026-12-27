-- 退回 043_emergency_medication_review_note.sql：資料庫由 043 回到 042。用法與規範見本目錄 README.md。
-- 會失去的資料：獸醫退回緊急給藥時填寫的原因。追認狀態、追認人與時間不受影響；
-- 操作紀錄（user_activity_logs）仍保有當時的內容。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 43 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 43，沒有做任何變更', v;
    END IF;
END $$;

ALTER TABLE public.animal_observations
    DROP COLUMN emergency_review_note;

DELETE FROM public._sqlx_migrations WHERE version = 43;
COMMIT;
