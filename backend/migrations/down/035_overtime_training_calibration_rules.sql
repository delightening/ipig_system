-- 退回 035_overtime_training_calibration_rules.sql：資料庫由 035 回到 034。用法與規範見本目錄 README.md。
-- 會失去的資料：共四項，執行前請先匯出。
--   1. overtime_records.work_kind：值班單會變成一般加班單，分不出要付值班費還是加倍。
--        SELECT id, user_id, overtime_date FROM public.overtime_records WHERE work_kind = 'duty';
--   2. 加班時數第 3、4 位小數：例如 25 分鐘由 0.4167 變成 0.42 小時。
--        SELECT id, hours, tier1_hours, tier2_hours, weighted_hours FROM public.overtime_records;
--   3. training_records 的核對人與核對時間：已核對的紀錄不再鎖定。
--        SELECT id, verified_by, verified_at FROM public.training_records WHERE verified_at IS NOT NULL;
--   4. qa_non_conformances.related_calibration_id：不符合事項仍在，但看不出來自哪一筆校正。
--        SELECT id, nc_number, related_calibration_id FROM public.qa_non_conformances
--        WHERE related_calibration_id IS NOT NULL;
-- 加班通知路由還原成系統預設的行政與管理員；035 之前若曾手動調整，需自行改回。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 35 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 35，沒有做任何變更', v;
    END IF;
END $$;

ALTER TABLE public.qa_non_conformances
    DROP COLUMN related_calibration_id;

ALTER TABLE public.training_records
    DROP CONSTRAINT chk_training_not_self_verified,
    DROP CONSTRAINT chk_training_verified_pair,
    DROP COLUMN verified_at,
    DROP COLUMN verified_by;

DELETE FROM public.notification_routing
WHERE event_type = 'overtime_submitted'
  AND target_kind = 'resolver'
  AND target_value = 'overtime_current_stage_approvers';

INSERT INTO public.notification_routing (event_type, role_code, channel, description, target_kind, target_value)
VALUES ('overtime_submitted', 'ADMIN_STAFF', 'in_app', '加班申請', 'role', 'ADMIN_STAFF'),
       ('overtime_submitted', 'admin', 'in_app', '加班申請', 'role', 'admin')
ON CONFLICT DO NOTHING;

ALTER TABLE public.overtime_records
    DROP CONSTRAINT chk_overtime_duty_not_weekday,
    DROP CONSTRAINT chk_overtime_work_kind,
    DROP COLUMN work_kind,
    ALTER COLUMN hours TYPE numeric(5,2),
    ALTER COLUMN tier1_hours TYPE numeric(5,2),
    ALTER COLUMN tier2_hours TYPE numeric(5,2),
    ALTER COLUMN weighted_hours TYPE numeric(6,2);

COMMENT ON COLUMN public.overtime_records.start_time IS NULL;
COMMENT ON COLUMN public.overtime_records.end_time IS NULL;
COMMENT ON COLUMN public.overtime_records.calc_unit IS '計費單位：hour=平日按時數分段(A)；day=值班按天(B/C/D)';
COMMENT ON COLUMN public.overtime_records.tier1_hours IS '平日加班前 2 小時時數（×1.33）';
COMMENT ON COLUMN public.overtime_records.tier2_hours IS '平日加班超過 2 小時時數（×1.66）';
COMMENT ON COLUMN public.overtime_records.weighted_hours IS '加權係數時數 = tier1×1.33 + tier2×1.66（供薪資模組換算加班費）';

DELETE FROM public._sqlx_migrations WHERE version = 35;
COMMIT;
