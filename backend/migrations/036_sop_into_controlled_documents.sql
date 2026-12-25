-- SOP 只留受控文件一套，並開放同仁閱讀與簽閱（使用者 2026-12-24 決定）
--
-- 1. 受控文件補上版次文字（公司 SOP 用 A、B、C）、說明，以及「已發行版次」。
--    改版期間同仁仍讀得到上一個已發行的版本。
-- 2. 每個版次一筆 document_revisions，保留各版次的檔案與核准人。
-- 3. 品保 SOP 清單（qa_sop_documents）連同簽閱紀錄併入受控文件，沿用原本的 id 與編號。
--    原表保留不動、程式不再讀寫：退回 035 時由原表接手，也作為併入前的歷史紀錄。
-- 4. qau.sop.* 權限改為 dms.document.*。

ALTER TABLE controlled_documents
    ADD COLUMN version_label varchar(20),
    ADD COLUMN description text,
    ADD COLUMN released_version integer;

COMMENT ON COLUMN controlled_documents.version_label IS
    '編輯中版次的文字（例如 A、B）；NULL 時以 v{current_version} 顯示';
COMMENT ON COLUMN controlled_documents.released_version IS
    '同仁目前應閱讀的版次（最近一次核准）；NULL 表示從未發行。內容見同版次的 document_revisions';
COMMENT ON COLUMN controlled_documents.file_path IS
    '編輯中版次的檔案；各版次的檔案存於 document_revisions.file_path';

ALTER TABLE document_revisions
    ADD COLUMN version_label varchar(20);

-- 舊版改版流程只記「改到第幾版」，沒有第 1 版的紀錄；補上目前版次，讓已核准的文件讀得到檔案。
INSERT INTO document_revisions
    (document_id, version, change_summary, revised_by, approved_by, approved_at, file_path, created_at)
SELECT d.id, d.current_version, '系統補登：目前版次', d.owner_id,
       d.approved_by, d.approved_at, d.file_path, d.created_at
FROM controlled_documents d
WHERE NOT EXISTS (
    SELECT 1 FROM document_revisions r
    WHERE r.document_id = d.id AND r.version = d.current_version
);

UPDATE document_revisions r
SET file_path = COALESCE(r.file_path, d.file_path),
    approved_by = COALESCE(r.approved_by, d.approved_by),
    approved_at = COALESCE(r.approved_at, d.approved_at)
FROM controlled_documents d
WHERE d.id = r.document_id
  AND d.current_version = r.version
  AND d.status IN ('approved', 'active', 'effective');

UPDATE controlled_documents
SET released_version = current_version
WHERE status IN ('approved', 'active', 'effective');

-- 品保 SOP 清單的「生效中」沒有簽核紀錄，照原狀態併入，不補核准人。
INSERT INTO controlled_documents
    (id, doc_number, title, doc_type, category, current_version, version_label, released_version,
     status, effective_date, review_due_date, owner_id, approved_by, approved_at, obsoleted_at,
     file_path, description, created_at, updated_at)
SELECT s.id,
       CASE WHEN EXISTS (SELECT 1 FROM controlled_documents d WHERE d.doc_number = s.document_number)
            THEN left(s.document_number, 47) || '-QA'
            ELSE s.document_number
       END,
       s.title, 'sop', s.category, 1, s.version,
       CASE WHEN s.status = 'active' THEN 1 END,
       s.status::text, s.effective_date, COALESCE(s.review_due_date, s.review_date),
       s.created_by, s.approved_by, s.approved_at,
       CASE WHEN s.status = 'obsolete' THEN s.updated_at END,
       s.file_path, s.description, s.created_at, s.updated_at
FROM qa_sop_documents s;

INSERT INTO document_revisions
    (document_id, version, version_label, change_summary, revised_by, reviewed_by,
     approved_by, approved_at, file_path, created_at)
SELECT id, 1, version, '由品保 SOP 清單併入', created_by, reviewed_by,
       approved_by, approved_at, file_path, created_at
FROM qa_sop_documents;

INSERT INTO document_acknowledgments (document_id, user_id, acknowledged_at, version_acknowledged)
SELECT sop_id, user_id, acknowledged_at, 1
FROM qa_sop_acknowledgments;

COMMENT ON TABLE qa_sop_documents IS '036 起停用：內容已併入 controlled_documents，僅保留併入前的紀錄';
COMMENT ON TABLE qa_sop_acknowledgments IS '036 起停用：內容已併入 document_acknowledgments，僅保留併入前的紀錄';

CREATE UNIQUE INDEX uq_document_revisions_version ON document_revisions (document_id, version);

-- 權限：新角色授予由啟動時的 ensure_all_role_permissions 補齊；這裡只搬自訂角色既有的授予。
INSERT INTO permissions (id, code, name, module, description, created_at)
VALUES (gen_random_uuid(), 'dms.document.view', '查看受控文件', 'dms', '檢視受控文件列表與詳情', now()),
       (gen_random_uuid(), 'dms.document.manage', '管理受控文件', 'dms', '建立、編輯、審核受控文件', now())
ON CONFLICT DO NOTHING;

INSERT INTO role_permissions (role_id, permission_id)
SELECT rp.role_id, new_p.id
FROM role_permissions rp
JOIN permissions old_p ON old_p.id = rp.permission_id
JOIN permissions new_p
  ON new_p.code = CASE old_p.code
                      WHEN 'qau.sop.view' THEN 'dms.document.view'
                      WHEN 'qau.sop.manage' THEN 'dms.document.manage'
                  END
ON CONFLICT DO NOTHING;

DELETE FROM role_permissions
WHERE permission_id IN (SELECT id FROM permissions WHERE code IN ('qau.sop.view', 'qau.sop.manage'));

DELETE FROM permissions WHERE code IN ('qau.sop.view', 'qau.sop.manage');
