-- ============================================================================
-- 034_euthanasia_two_persons.sql
-- 安樂死執行：記錄第二位在場人員，並收回實習生的執行權限
-- ============================================================================
-- 使用者 2026-12-24 裁定：照 AD-04-03 §6.4.1，執行安樂死須為獸醫師或訓練合格人員，至少兩人。
--
-- 影響表：
--   euthanasia_orders：新增可為 NULL 的欄位；先前執行的單據沒有第二人紀錄，留 NULL。
--   role_permissions：刪除 INTERN 的 animal.euthanasia.execute。啟動時的權限同步只會新增
--   （見 startup/permissions.rs），從清單拿掉不會撤銷既有列，所以要在這裡刪。
ALTER TABLE public.euthanasia_orders
    ADD COLUMN witness_user_id uuid REFERENCES public.users(id),
    ADD CONSTRAINT euthanasia_orders_witness_not_executor
        CHECK (witness_user_id IS NULL OR witness_user_id <> executed_by);

COMMENT ON COLUMN public.euthanasia_orders.witness_user_id IS
    '執行時在場的第二位合格人員（AD-04-03 §6.4.1 至少兩人）；NULL = 尚未執行，或本欄位上線前執行';

DELETE FROM public.role_permissions
WHERE role_id IN (SELECT id FROM public.roles WHERE code = 'INTERN')
  AND permission_id IN (
      SELECT id FROM public.permissions WHERE code = 'animal.euthanasia.execute'
  );
