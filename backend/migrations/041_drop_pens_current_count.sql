-- 移除 pens.current_count：欄位頭數改由查詢時直接數在場動物，這一欄不再有程式讀寫，數字已過時。

ALTER TABLE public.pens DROP COLUMN current_count;
