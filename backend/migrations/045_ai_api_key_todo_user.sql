-- 桌面儀表：API key 可以指定「待辦對象」，儀表就會帶出這位使用者的待處理清單。
--
-- 既有的 key 都是 NULL，不會帶出任何人的待辦。
ALTER TABLE public.ai_api_keys
    ADD COLUMN todo_user_id uuid REFERENCES public.users(id) ON DELETE SET NULL;

COMMENT ON COLUMN public.ai_api_keys.todo_user_id IS
    '桌面儀表要顯示誰的待處理清單；NULL 表示不顯示待辦';
