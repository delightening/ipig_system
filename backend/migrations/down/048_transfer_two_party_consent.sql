-- 退回 048_transfer_two_party_consent.sql：資料庫由 048 回到 047。用法與規範見本目錄 README.md。
-- 會失去的資料：動物轉讓中轉出、轉入兩方各自由誰、何時同意，以及是否由代理人代為同意（電子簽章與稽核紀錄仍保留）。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 48 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 48，沒有做任何變更', v;
    END IF;
END $$;

ALTER TABLE public.animal_transfers
    DROP COLUMN from_pi_approved_by,
    DROP COLUMN from_pi_approved_at,
    DROP COLUMN from_pi_delegation_id,
    DROP COLUMN to_pi_approved_by,
    DROP COLUMN to_pi_approved_at,
    DROP COLUMN to_pi_delegation_id;

DELETE FROM public._sqlx_migrations WHERE version = 48;
COMMIT;
