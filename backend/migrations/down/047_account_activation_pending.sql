-- 退回 047_account_activation_pending.sql：資料庫由 047 回到 046。用法與規範見本目錄 README.md。
-- 會失去的資料：帳號「尚未啟用」的標記（退回後本人可用忘記密碼自行開通），以及聯絡人的開通信紀錄。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 47 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 47，沒有做任何變更', v;
    END IF;
END $$;

DELETE FROM public.pi_account_invites WHERE role_in_protocol <> 'PI';
DROP INDEX public.uq_pi_account_invites_protocol_user_pending;
CREATE UNIQUE INDEX uq_pi_account_invites_protocol_pending
    ON public.pi_account_invites USING btree (protocol_id) WHERE ((status)::text = 'pending'::text);
ALTER TABLE public.pi_account_invites DROP COLUMN role_in_protocol;
ALTER TABLE public.users DROP COLUMN activation_pending;

DELETE FROM public._sqlx_migrations WHERE version = 47;
COMMIT;
