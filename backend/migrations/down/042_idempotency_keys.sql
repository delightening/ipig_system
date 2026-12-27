-- 退回 042_idempotency_keys.sql：資料庫由 042 回到 041。用法與規範見本目錄 README.md。
-- 會失去的資料：最近 7 天的請求識別碼。單據、付款、收款與特休資料不受影響。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 42 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 42，沒有做任何變更', v;
    END IF;
END $$;

DROP TABLE public.idempotency_keys;

DELETE FROM public._sqlx_migrations WHERE version = 42;
COMMIT;
