-- 退回 038_transfer_to_institution.sql：資料庫由 038 回到 037。用法與規範見本目錄 README.md。
-- 會失去的資料：animal_transfers.to_institution（轉讓給哪個機構）。執行前請先匯出：
--   SELECT id, animal_id, to_institution, to_iacuc_no, completed_at FROM public.animal_transfers
--   WHERE to_institution IS NOT NULL;
-- 進行中的外部轉讓若沒有填對方計畫編號，舊版程式無法完成，會中止退回；請先完成或拒絕。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 38 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 38，沒有做任何變更', v;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.animal_transfers
        WHERE to_institution IS NOT NULL AND to_iacuc_no IS NULL
          AND status IN ('plan_assigned', 'pi_approved')
    ) THEN
        RAISE EXCEPTION '有進行中的外部轉讓沒有對方計畫編號，舊版程式無法完成，請先處理';
    END IF;
END $$;

ALTER TABLE public.animal_transfers
    DROP COLUMN to_institution;

DELETE FROM public._sqlx_migrations WHERE version = 38;
COMMIT;
