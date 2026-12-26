-- 動物轉讓給其他機構時，登記接收機構名稱。
-- 對方的計畫不在本系統內，to_iacuc_no 改為選填，且不再對照 protocols。
ALTER TABLE public.animal_transfers
    ADD COLUMN to_institution character varying(200);

COMMENT ON COLUMN public.animal_transfers.to_institution IS '接收動物的機構名稱；僅 transfer_type = external 使用';
