-- 稽核鏈「已知斷鏈白名單」改為可綁定內容：登記後內容再被改動，驗鏈要看得出來。
--
-- 背景：`audit_chain_known_breaks` 原本只以 log_id 為鍵。驗鏈對白名單內的列一律歸為
-- acknowledged、不告警，所以這些列在登記之後被再次改動，驗鏈看不出來。
--
-- 做法：新增可空欄位 `bound_expected_hash`，存「驗鏈程式依該列目前內容與金鑰重算出的
-- expected_hash」。驗鏈改為：已綁定者，目前重算值必須與綁定值相符才放行；不符視為真正斷鏈。
-- 綁 integrity_hash 沒有用：竄改者沒有金鑰、無法重算它，被竄改列的 integrity_hash 不會變。
--
-- 為什麼回填不寫在這支 migration：expected_hash 需要 AUDIT_HMAC_KEY 才算得出來，
-- SQL 裡沒有金鑰。既有列由 `bind_known_breaks` 工具（Rust）在有金鑰的環境一次性綁定。
-- 在綁定之前，NULL 的列維持舊行為（只靠 log_id 放行），並在驗鏈報告中單獨計數
-- （unbound_acknowledged），部署本身不會讓既有白名單失效、不會觸發新告警。
--
-- 只新增一個可空欄位，不改既有資料。

ALTER TABLE public.audit_chain_known_breaks
    ADD COLUMN bound_expected_hash text;

COMMENT ON COLUMN public.audit_chain_known_breaks.bound_expected_hash IS
    '登記時驗鏈依當時內容與金鑰重算的 expected_hash；非 NULL 時驗鏈要求目前重算值相符才放行，NULL 表示尚未綁定（只靠 log_id）。由 bind_known_breaks 工具寫入。';
