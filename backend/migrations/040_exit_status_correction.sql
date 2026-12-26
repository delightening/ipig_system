-- 更正誤登離場：把誤登為犧牲（euthanized）、實際仍在場內的動物改回在場狀態。
--
-- 走既有的動物欄位修正流程（一人申請、另一人核准）。犧牲紀錄不可刪除，因此以
-- voided_* 標示作廢並保留整列；一隻動物仍只能有一筆有效的犧牲紀錄。
ALTER TABLE public.animal_sacrifices
    ADD COLUMN voided_at timestamp with time zone,
    ADD COLUMN voided_by uuid REFERENCES public.users(id),
    ADD COLUMN void_reason text,
    ADD CONSTRAINT chk_sacrifice_void_complete CHECK (
        (voided_at IS NULL AND voided_by IS NULL AND void_reason IS NULL)
        OR (voided_at IS NOT NULL AND voided_by IS NOT NULL AND void_reason IS NOT NULL)
    );

COMMENT ON COLUMN public.animal_sacrifices.voided_at IS '作廢時間；非 NULL 表示這筆犧牲是誤登，僅供追溯';
COMMENT ON COLUMN public.animal_sacrifices.voided_by IS '核准作廢的人';
COMMENT ON COLUMN public.animal_sacrifices.void_reason IS '作廢原因（取自更正申請）';

ALTER TABLE public.animal_sacrifices
    DROP CONSTRAINT animal_sacrifices_animal_id_key;
CREATE UNIQUE INDEX animal_sacrifices_active_animal_id_key
    ON public.animal_sacrifices (animal_id) WHERE voided_at IS NULL;

ALTER TABLE public.animal_field_correction_requests
    ADD COLUMN details jsonb,
    DROP CONSTRAINT chk_field_name,
    ADD CONSTRAINT chk_field_name
        CHECK (field_name IN ('ear_tag', 'birth_date', 'gender', 'breed', 'entry_date', 'exit_status'));

COMMENT ON COLUMN public.animal_field_correction_requests.field_name IS
    '欄位名稱：ear_tag, birth_date, gender, breed, entry_date, exit_status（更正誤登離場）';
COMMENT ON COLUMN public.animal_field_correction_requests.details IS
    'exit_status 專用：目標欄位、要註記的觀察紀錄與要作廢的犧牲日期';
