-- ============================================================================
-- down/034_euthanasia_two_persons.sql：退回 034（安樂死執行記錄第二位在場人員）
-- ============================================================================
-- 執行方式：先停止後端，再用 psql 執行本檔。只退回 034 這一號。
--
-- 會失去的資料：euthanasia_orders.witness_user_id，也就是每張已執行單據的第二位
-- 在場人員（AD-04-03 §6.4.1）。執行前請先匯出：
--   SELECT id, executed_at, executed_by, witness_user_id
--   FROM public.euthanasia_orders WHERE witness_user_id IS NOT NULL;
-- 執行時的稽核紀錄不受影響。電子簽章內容含在場人員，移除欄位後無法再從單據重算比對。
--
-- INTERN 的 animal.euthanasia.execute 由本檔補回（舊版啟動時的權限同步也會補）。
\set ON_ERROR_STOP on

BEGIN;

DO $$
DECLARE
    current_version bigint;
BEGIN
    SELECT max(version) INTO current_version FROM public._sqlx_migrations;
    IF current_version IS DISTINCT FROM 34 THEN
        RAISE EXCEPTION '目前資料庫版本是 %，不是 34，不能執行 034 的退回檔', current_version;
    END IF;
END
$$;

ALTER TABLE public.euthanasia_orders
    DROP CONSTRAINT euthanasia_orders_witness_not_executor,
    DROP COLUMN witness_user_id;

INSERT INTO public.role_permissions (role_id, permission_id)
SELECT r.id, p.id
FROM public.roles r CROSS JOIN public.permissions p
WHERE r.code = 'INTERN' AND p.code = 'animal.euthanasia.execute'
ON CONFLICT DO NOTHING;

DELETE FROM public._sqlx_migrations WHERE version = 34;

COMMIT;
