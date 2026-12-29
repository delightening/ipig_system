-- 退回 045_ai_api_key_todo_user.sql：資料庫由 045 回到 044。用法與規範見本目錄 README.md。
-- 會失去的資料：每把 API key 指定的待辦對象。key 本身不受影響，仍可讀取儀表的其他資料。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 45 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 45，沒有做任何變更', v;
    END IF;
END $$;

ALTER TABLE public.ai_api_keys
    DROP COLUMN todo_user_id;

DELETE FROM public._sqlx_migrations WHERE version = 45;
COMMIT;
