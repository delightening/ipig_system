-- ============================================================================
-- 030_protocol_version_amendment.sql
-- 計畫書版本記錄它是套用哪一筆變更申請而來
-- ============================================================================
-- 使用者 2026-12-24 裁定：變更申請核准後，執行秘書先把變更套用到計畫書並存成新版本，
-- 才能標記為生效。「有沒有套用過」以此欄位判定，不另設旗標。
--
-- 影響表：protocol_versions（新增一個可為 NULL 的欄位；既有版本皆為送審或補登產生，留 NULL）。
-- 刪除計畫時兩張表都由 CASCADE 一併刪除，故不設 ON DELETE 動作：單獨刪除已套用的
-- 變更申請會被擋下，避免版本失去來源。
ALTER TABLE public.protocol_versions
    ADD COLUMN amendment_id uuid REFERENCES public.amendments(id);

CREATE INDEX idx_protocol_versions_amendment_id
    ON public.protocol_versions (amendment_id)
    WHERE amendment_id IS NOT NULL;

COMMENT ON COLUMN public.protocol_versions.amendment_id IS
    '此版本由哪一筆已核准的變更申請套用而來；NULL = 送審或補登產生的版本';
