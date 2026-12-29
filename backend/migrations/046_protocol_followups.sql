-- 計畫的更新提醒：行政把「這個計畫要補什麼、更新什麼」交給負責人（SD），
-- 出現在負責人的待處理清單，負責人處理完按完成就消失。
--
-- 收件人不存在這裡：一律依計畫目前的 SD 計算，換負責人時待辦會跟著換人。
CREATE TABLE public.protocol_followups (
    id uuid DEFAULT gen_random_uuid() NOT NULL PRIMARY KEY,
    protocol_id uuid NOT NULL REFERENCES public.protocols(id) ON DELETE CASCADE,
    content text NOT NULL,
    due_on date NOT NULL,
    created_by uuid NOT NULL REFERENCES public.users(id),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    completed_by uuid REFERENCES public.users(id),
    completed_at timestamp with time zone,
    CONSTRAINT protocol_followups_completed_pair
        CHECK ((completed_by IS NULL) = (completed_at IS NULL))
);

-- 同一個計畫同樣的內容只留一筆未完成的，重貼清單不會重複
CREATE UNIQUE INDEX uq_protocol_followups_open
    ON public.protocol_followups (protocol_id, md5(content)) WHERE completed_at IS NULL;

COMMENT ON TABLE public.protocol_followups IS
    '計畫的更新提醒；completed_at 為 NULL 表示負責人還沒處理';
