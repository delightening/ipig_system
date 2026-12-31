-- 匯入計畫時先建好主持人與聯絡人的帳號，但不寄啟用信、也還不能登入。
--
-- 只靠「密碼是隨機值」擋不住：本人可以走忘記密碼或 Google 登入自己開通。
-- 這個欄位把「還沒核准啟用」記清楚；核准寄送開通信、或管理員重設密碼時才解除。
ALTER TABLE public.users
    ADD COLUMN activation_pending boolean DEFAULT false NOT NULL;

COMMENT ON COLUMN public.users.activation_pending IS
    '帳號已建立但尚未核准啟用：可掛在計畫上，不能登入，也不寄通知信';

-- 已為主持人建好、還沒寄過開通信、也沒登入過的帳號
UPDATE public.users u SET activation_pending = true
WHERE NOT u.is_internal AND u.last_login_at IS NULL
  AND EXISTS (SELECT 1 FROM public.pi_account_invites i
              WHERE i.pi_user_id = u.id AND i.status = 'pending')
  AND NOT EXISTS (SELECT 1 FROM public.pi_account_invites i
                  WHERE i.pi_user_id = u.id AND i.status = 'sent')
  AND NOT EXISTS (SELECT 1 FROM public.user_identities d WHERE d.user_id = u.id);

-- 開通信原本一個計畫只能有一封（主持人）；聯絡人也要有自己的一封
ALTER TABLE public.pi_account_invites
    ADD COLUMN role_in_protocol public.protocol_role DEFAULT 'PI'::public.protocol_role NOT NULL;

COMMENT ON COLUMN public.pi_account_invites.role_in_protocol IS
    '收件人在計畫中的身分：PI 為主持人，CLIENT 為聯絡人';

DROP INDEX public.uq_pi_account_invites_protocol_pending;
CREATE UNIQUE INDEX uq_pi_account_invites_protocol_user_pending
    ON public.pi_account_invites (protocol_id, pi_user_id) WHERE status = 'pending';
