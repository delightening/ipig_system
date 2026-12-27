-- 緊急給藥追認：獸醫退回時要留下原因。
--
-- 狀態、追認人與時間沿用既有的 emergency_status / reviewed_by / reviewed_at。
ALTER TABLE public.animal_observations
    ADD COLUMN emergency_review_note text;

COMMENT ON COLUMN public.animal_observations.emergency_review_note IS
    '獸醫追認緊急給藥時的意見；退回時必填';
