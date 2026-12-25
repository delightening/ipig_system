-- 退回 036_sop_into_controlled_documents.sql：資料庫由 036 回到 035。用法與規範見本目錄 README.md。
-- 會失去的資料：共四項，執行前請先匯出。
--   1. 由品保 SOP 清單併入的文件，併入後的修改、改版與簽閱會消失，回到併入當時的內容。
--        SELECT d.* FROM public.controlled_documents d JOIN public.qa_sop_documents s ON s.id = d.id;
--        SELECT a.* FROM public.document_acknowledgments a JOIN public.qa_sop_documents s ON s.id = a.document_id;
--   2. 其他受控文件的版次文字與說明，以及「同仁應閱讀哪一版」。
--        SELECT id, doc_number, version_label, description, released_version FROM public.controlled_documents;
--        SELECT document_id, version, version_label FROM public.document_revisions;
--   3. 「閱讀已發行文件」權限（dms.document.read）及其授予。
--        SELECT role_id FROM public.role_permissions rp JOIN public.permissions p ON p.id = rp.permission_id
--        WHERE p.code = 'dms.document.read';
--   4. 自訂角色的 qau.sop.* 授予：QAU 由舊版程式啟動時自動補回，其他角色需手動重設；
--      036 期間取得的 dms.document.* 授予不會收回。
-- 036 補登的「系統補登：目前版次」版次紀錄會移除；其他版次紀錄保留。
\set ON_ERROR_STOP on
BEGIN;
DO $$
DECLARE v bigint;
BEGIN
    SELECT max(version) INTO v FROM public._sqlx_migrations;
    IF v IS DISTINCT FROM 36 THEN
        RAISE EXCEPTION '資料庫目前在第 % 號，本檔只適用於 36，沒有做任何變更', v;
    END IF;
END $$;

DELETE FROM public.controlled_documents
WHERE id IN (SELECT id FROM public.qa_sop_documents);

DROP INDEX public.uq_document_revisions_version;

DELETE FROM public.document_revisions
WHERE change_summary = '系統補登：目前版次';

ALTER TABLE public.document_revisions
    DROP COLUMN version_label;

ALTER TABLE public.controlled_documents
    DROP COLUMN released_version,
    DROP COLUMN description,
    DROP COLUMN version_label;

COMMENT ON COLUMN public.controlled_documents.file_path IS NULL;
COMMENT ON TABLE public.qa_sop_documents IS NULL;
COMMENT ON TABLE public.qa_sop_acknowledgments IS NULL;

DELETE FROM public.role_permissions
WHERE permission_id IN (SELECT id FROM public.permissions WHERE code = 'dms.document.read');

DELETE FROM public.permissions WHERE code = 'dms.document.read';

INSERT INTO public.permissions (id, code, name, module, description, created_at)
VALUES ('47a7168f-641c-438f-ada9-1c5cc02148b4', 'qau.sop.view', 'QAU 檢視 SOP', 'qau', '查看 SOP 文件列表', now()),
       ('804ee9ac-9cd0-448d-bbeb-6fa97bb1c764', 'qau.sop.manage', 'QAU 管理 SOP', 'qau', '建立、版本控制 SOP 文件', now())
ON CONFLICT DO NOTHING;

DELETE FROM public._sqlx_migrations WHERE version = 36;
COMMIT;
