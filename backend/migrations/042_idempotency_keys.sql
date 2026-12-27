-- 請求識別碼：同一次操作因連點、逾時或斷線重送時，只建立一筆資料。
--
-- 與業務資料在同一個交易內寫入：業務寫入失敗就一起復原，識別碼可以再用。
-- resource_id 是該次操作建立（或調整）的資料列 id，刻意不設外鍵：它依 operation 指向不同的表。

CREATE TABLE public.idempotency_keys (
    user_id uuid NOT NULL REFERENCES public.users(id) ON DELETE CASCADE,
    operation text NOT NULL,
    idempotency_key uuid NOT NULL,
    request_hash text NOT NULL,
    resource_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (user_id, operation, idempotency_key)
);

CREATE INDEX idx_idempotency_keys_created_at ON public.idempotency_keys (created_at);

COMMENT ON TABLE public.idempotency_keys IS
    '防止重複送出的請求識別碼，保留 7 天後由排程清除。';
