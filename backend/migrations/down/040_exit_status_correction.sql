-- 退回 040_exit_status_correction.sql：資料庫由 040 回到 039。用法與規範見本目錄 README.md。
-- 會失去的資料：無。已經用過「更正誤登離場」時會中止退回：舊版程式不認得作廢的犧牲紀錄，
-- 會把它當成有效，也讀不懂 exit_status 申請；這時只能修正後再部署。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 40 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 40，沒有做任何變更', v;
    END IF;
    IF EXISTS (SELECT 1 FROM public.animal_sacrifices WHERE voided_at IS NOT NULL)
       OR EXISTS (SELECT 1 FROM public.animal_field_correction_requests WHERE field_name = 'exit_status')
    THEN
        RAISE EXCEPTION '已有更正誤登離場的申請或作廢的犧牲紀錄，舊版程式無法正確讀取，不可退回';
    END IF;
END $$;

ALTER TABLE public.animal_field_correction_requests
    DROP CONSTRAINT chk_field_name,
    DROP COLUMN details;
ALTER TABLE public.animal_field_correction_requests
    ADD CONSTRAINT chk_field_name
        CHECK (field_name IN ('ear_tag', 'birth_date', 'gender', 'breed', 'entry_date'));
COMMENT ON COLUMN public.animal_field_correction_requests.field_name IS
    '欄位名稱：ear_tag, birth_date, gender, breed, entry_date';

DROP INDEX public.animal_sacrifices_active_animal_id_key;
ALTER TABLE public.animal_sacrifices
    ADD CONSTRAINT animal_sacrifices_animal_id_key UNIQUE (animal_id);
ALTER TABLE public.animal_sacrifices
    DROP CONSTRAINT chk_sacrifice_void_complete,
    DROP COLUMN voided_at,
    DROP COLUMN voided_by,
    DROP COLUMN void_reason;

DELETE FROM public._sqlx_migrations WHERE version = 40;
COMMIT;
