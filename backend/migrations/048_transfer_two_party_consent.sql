-- 動物轉讓要轉出、轉入兩方的計畫主持人都同意；分別記下誰、何時、是否由代理人代為同意。
-- 舊資料不補：已經「PI 已同意」或完成的轉讓維持原狀，欄位留空。
ALTER TABLE public.animal_transfers
    ADD COLUMN from_pi_approved_by uuid REFERENCES public.users(id),
    ADD COLUMN from_pi_approved_at timestamptz,
    ADD COLUMN from_pi_delegation_id uuid REFERENCES public.protocol_pi_delegates(id),
    ADD COLUMN to_pi_approved_by uuid REFERENCES public.users(id),
    ADD COLUMN to_pi_approved_at timestamptz,
    ADD COLUMN to_pi_delegation_id uuid REFERENCES public.protocol_pi_delegates(id);

COMMENT ON COLUMN public.animal_transfers.from_pi_delegation_id IS
    '代理人代轉出計畫主持人同意時的授權；本人同意則為空';
COMMENT ON COLUMN public.animal_transfers.to_pi_delegation_id IS
    '代理人代轉入計畫主持人同意時的授權；本人同意則為空';
