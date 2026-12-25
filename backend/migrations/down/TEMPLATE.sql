-- 範本：複製成與更新檔同名的檔案，把 NNN 換成版本號（SQL 內不補零，例如 35）。
-- 退回 NNN_xxx.sql：資料庫由 NNN 回到前一號。用法與規範見本目錄 README.md。
-- 會失去的資料：（逐項寫明；沒有就寫「無」）
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM NNN THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 NNN，沒有做任何變更', v;
    END IF;
END $$;

-- 在這裡還原結構

DELETE FROM public._sqlx_migrations WHERE version = NNN;
COMMIT;
