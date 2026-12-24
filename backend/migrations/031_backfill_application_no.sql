-- ============================================================================
-- 031_backfill_application_no.sql
-- 補回核准時被 PIG 編號蓋掉的申請編號（APIG）
-- ============================================================================
-- 使用者 2026-12-24 裁定：計畫核准後保留申請編號，核准號另編。先前核准時 `iacuc_no`
-- 直接由 APIG 換成 PIG，原號只留在稽核紀錄；這裡依最早一次換號的紀錄補回。
--
-- 影響表：protocols（只填 application_no 為 NULL 且稽核紀錄查得到原號者，不覆蓋匯入時
-- 填寫的編號；查不到的維持 NULL）。稽核紀錄只讀不改。
UPDATE public.protocols p
SET application_no = l.apig_no
FROM (
    SELECT DISTINCT ON (entity_id) entity_id, before_data->>'iacuc_no' AS apig_no
    FROM public.user_activity_logs
    WHERE entity_type = 'protocol'
      AND before_data->>'iacuc_no' LIKE 'APIG-%'
      AND after_data->>'iacuc_no' LIKE 'PIG-%'
    ORDER BY entity_id, created_at
) l
WHERE p.id = l.entity_id
  AND p.application_no IS NULL
  AND p.iacuc_no LIKE 'PIG-%';

COMMENT ON COLUMN public.protocols.application_no IS
    '申請編號（例 APIG-115001），與 iacuc_no（核准編號 PIG-115001）區分；核准換號時自動保留，匯入補登可手填';
