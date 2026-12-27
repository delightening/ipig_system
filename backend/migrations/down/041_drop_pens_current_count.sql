-- 退回 041_drop_pens_current_count.sql：資料庫由 041 回到 040。用法與規範見本目錄 README.md。
-- 會失去的資料：無。頭數依退回當下的在場動物重新計算（與畫面顯示的算法相同）。
-- 結構無法完全還原：補回的欄位會排在資料表最後面；型別、預設值與 NOT NULL 相同。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 41 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 41，沒有做任何變更', v;
    END IF;
END $$;

ALTER TABLE public.pens ADD COLUMN current_count integer DEFAULT 0 NOT NULL;

UPDATE public.pens p
SET current_count = live.n
FROM (
    SELECT pen_id, count(*)::integer AS n
    FROM public.animals
    WHERE pen_id IS NOT NULL
      AND deleted_at IS NULL
      AND status NOT IN ('euthanized', 'sudden_death', 'transferred')
    GROUP BY pen_id
) live
WHERE live.pen_id = p.id;

DELETE FROM public._sqlx_migrations WHERE version = 41;
COMMIT;
