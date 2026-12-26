-- 退回 038_facility_map_versions.sql：資料庫由 038 回到 037。用法與規範見本目錄 README.md。
-- 會失去的資料：上傳過的場區圖標記（電箱、器材、監視器、倉儲區）全部版本。退回前請先從系統下載現用版本。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 38 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 38，沒有做任何變更', v;
    END IF;
END $$;

DROP TABLE public.facility_map_versions;

DELETE FROM public._sqlx_migrations WHERE version = 38;
COMMIT;
