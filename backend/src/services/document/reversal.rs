//! R84-5 正式沖銷單（紅字沖銷）。
//!
//! 設計見 `docs/spec/modules/ERP流程.md` §6.3.1。核心原則：沖銷**不是**重跑一次業務邏輯，
//! 而是原封不動地鏡射原單**實際寫入**的東西——這是標準紅字沖銷做法，也是唯一符合
//! GLP append-only 精神的方式（原始紀錄完全不動，只新增一筆方向相反的）。
//!
//! 兩階段權限（SoD）：`WAREHOUSE_MANAGER` 發起沖銷（建草稿），必須經 `ADMIN` 最終核准
//! 才會真的執行鏡射寫入。比照大金額 ADJ 的 `wm_approved` → `admin_approve` 範式，
//! 沿用 `requires_manager_approval` / `manager_approval_status` 欄位，不新增 schema。

use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, DocStatus, DocType, Document, DocumentAuditSnapshot, DocumentLine,
        DocumentWithLines,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos,
        stock::StorageDriftEvent,
        AccountingService, AuditService, StageEntity, StockService,
    },
    AppError, Result,
};

use super::workflow::{notify_storage_drift_after_commit, rollback_then_notify_block};

use super::DocumentService;

impl DocumentService {
    /// 發起沖銷：建立一張指向原單的沖銷草稿（`WAREHOUSE_MANAGER` 或 admin）。
    ///
    /// 此階段**不動庫存、不過帳**——只建立待核准的沖銷單。實際鏡射在
    /// [`DocumentService::approve_reversal`]（ADMIN 最終核准）才執行。
    pub async fn create_reversal(
        pool: &PgPool,
        actor: &ActorContext,
        original_id: Uuid,
    ) -> Result<DocumentWithLines> {
        let user = actor.require_user()?;
        if !user.has_role(crate::constants::ROLE_WAREHOUSE_MANAGER) && !user.is_admin() {
            return Err(AppError::Forbidden("僅倉庫管理員或管理員可發起沖銷".into()));
        }

        let mut tx = pool.begin().await?;

        // FOR UPDATE 鎖原單：與 DB 的 partial unique index 雙重保證同一張單不會被沖銷兩次。
        // 只靠應用層 check-then-create 在並發下會有兩邊都查到「尚未沖銷」的 race。
        let original =
            sqlx::query_as::<_, Document>("SELECT * FROM documents WHERE id = $1 FOR UPDATE")
                .bind(original_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

        if original.status != DocStatus::Approved {
            return Err(AppError::BusinessRule("僅已核准的單據可以沖銷".to_string()));
        }
        if original.reverses_doc_id.is_some() {
            return Err(AppError::BusinessRule(
                "沖銷單本身不可再被沖銷；如需回復請重新開立原類型單據".to_string(),
            ));
        }

        // 只有「未作廢」的沖銷單才佔名額（migration 017）：已提交但被作廢的沖銷單沒有鏡射過
        // 任何庫存或傳票，不該讓原單永遠無法再沖銷。判準與 `exclude_reversed_grn!`、
        // `idx_documents_reverses_doc_id_unique` 的 partial 條件同源。
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT doc_no FROM documents \
             WHERE reverses_doc_id = $1 AND status <> 'cancelled' LIMIT 1",
        )
        .bind(original_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(doc_no) = existing {
            return Err(AppError::BusinessRule(format!(
                "此單據已於沖銷單 {} 沖銷過，不可重複沖銷",
                doc_no
            )));
        }

        // 採購單核准不寫庫存、不過帳，沒有有效下游單據（已核准且未被沖銷的入庫單等）可沖銷時，
        // 沖銷只會留下一張指向它的二人核准沖銷單、核准後把 PO 標成「已沖銷」，而期間仍可從 PO
        // 開出入庫草稿。該走單人「撤銷」（`revoke.rs`）。UI 雖會藏起沖銷按鈕，API 仍可直呼，
        // 所以守衛放在後端；PO 已在上面被 `FOR UPDATE` 鎖住，與開入庫單／撤銷互斥。
        // 判準與撤銷、按鈕分流同源（`load_downstream`）。
        if original.doc_type == DocType::PO
            && !Self::po_has_effective_downstream(&mut tx, original_id).await?
        {
            return Err(AppError::BusinessRule(
                "此採購單沒有有效的入庫單可沖銷，請改用「撤銷」（若有草稿或待核准的入庫單，請先處理）"
                    .to_string(),
            ));
        }

        let original_lines = sqlx::query_as::<_, DocumentLine>(
            "SELECT * FROM document_lines WHERE document_id = $1 ORDER BY line_no",
        )
        .bind(original_id)
        .fetch_all(&mut *tx)
        .await?;

        // 沖銷單有自己的類型 REV 與單號前綴 `REV-`（migration 018/019；此前沿用原單型別、
        // 只靠 reverses_doc_id 辨識，列表上看不出它是沖銷單）。DB 約束
        // `documents_rev_type_consistent` 保證 doc_type = REV 與 reverses_doc_id 同進退。
        // 原單的型別仍由 `reverses_doc_id` 指向的原單決定，鏡射寫入都依原單，不看這張單的型別。
        let doc_no = Self::generate_doc_no(&mut tx, DocType::REV).await?;
        let reversal_id = Uuid::new_v4();

        sqlx::query(
            r#"
            INSERT INTO documents (
                id, doc_type, doc_no, status, warehouse_id, warehouse_from_id, warehouse_to_id,
                partner_id, doc_date, remark, created_by, reverses_doc_id,
                requires_manager_approval, manager_approval_status, protocol_id, iacuc_no,
                created_at, updated_at
            )
            VALUES (
                $1, $2, $3, $4, $5, $6, $7,
                $8, CURRENT_DATE, $9, $10, $11,
                true, 'wm_approved', $12, $13,
                NOW(), NOW()
            )
            "#,
        )
        .bind(reversal_id)
        .bind(DocType::REV)
        .bind(&doc_no)
        .bind(DocStatus::Submitted)
        .bind(original.warehouse_id)
        .bind(original.warehouse_from_id)
        .bind(original.warehouse_to_id)
        .bind(original.partner_id)
        .bind(format!("沖銷 {}", original.doc_no))
        .bind(user.id)
        .bind(original_id)
        .bind(original.protocol_id)
        .bind(&original.iacuc_no)
        .execute(&mut *tx)
        .await?;

        // 明細原樣複製（數量為正）——方向相反體現在 stock_ledger 鏡射，不在明細數量上，
        // 否則會撞到 validate_line_qty_price 的「移動單據 qty 必須 > 0」規則。
        for line in &original_lines {
            sqlx::query(
                r#"
                INSERT INTO document_lines (
                    id, document_id, line_no, product_id, qty, uom, unit_price,
                    batch_no, expiry_date, remark, storage_location_id,
                    storage_location_from_id, storage_location_to_id, warehouse_id
                )
                VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                "#,
            )
            .bind(reversal_id)
            .bind(line.line_no)
            .bind(line.product_id)
            .bind(line.qty)
            .bind(&line.uom)
            .bind(line.unit_price)
            .bind(&line.batch_no)
            .bind(line.expiry_date)
            .bind(&line.remark)
            .bind(line.storage_location_id)
            .bind(line.storage_location_from_id)
            .bind(line.storage_location_to_id)
            .bind(line.warehouse_id)
            .execute(&mut *tx)
            .await?;
        }

        let reversal = sqlx::query_as::<_, Document>("SELECT * FROM documents WHERE id = $1")
            .bind(reversal_id)
            .fetch_one(&mut *tx)
            .await?;
        let reversal_lines = sqlx::query_as::<_, DocumentLine>(
            "SELECT * FROM document_lines WHERE document_id = $1 ORDER BY line_no",
        )
        .bind(reversal_id)
        .fetch_all(&mut *tx)
        .await?;

        let display = format!("沖銷單 {}（原單 {}）", reversal.doc_no, original.doc_no);
        let after_snap = DocumentAuditSnapshot {
            document: &reversal,
            lines: &reversal_lines,
        };
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ERP",
                event_type: "DOC_REVERSAL_CREATE",
                entity: Some(AuditEntity::new("document", reversal_id, &display)),
                data_diff: Some(DataDiff::compute(
                    None::<&DocumentAuditSnapshot>,
                    Some(&after_snap),
                )),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Document(reversal_id)).await;
        Self::get_by_id(pool, reversal_id).await
    }

    /// ADMIN 最終核准沖銷單：執行庫存與會計的反向鏡射。
    ///
    /// 與一般 `admin_approve` 的差別在於**不呼叫** `StockService::process_document` /
    /// `AccountingService::post_document`（那會用當下狀態重算），而是鏡射原單實際寫入的紀錄。
    pub async fn approve_reversal(
        pool: &PgPool,
        actor: &ActorContext,
        reversal_id: Uuid,
    ) -> Result<DocumentWithLines> {
        let user = actor.require_user()?;
        // 判準與 handler 守衛同源（`handlers/document.rs:343` 的
        // `require_permission!("erp.document.reverse_approve")`）。
        //
        // 🔴 2026-08-26 修正：原本這裡是 `if !user.is_admin()`，與 handler 不一致，
        // 造成一個沒人發現的死結——`erp.document.reverse_approve` 實查**只授予 DIRECTOR**，
        // DIRECTOR 過得了 handler 那關卻倒在這裡，而管理員的資格來自
        // `has_permission()` 的短路而非該權限本身。**那個權限只發給了一個用不了它的人。**
        // `tests/director_erp_authority_boundary.rs:39` 還明文斷言 DIRECTOR 必須具備它
        // ——測試綠、權限有、功能做不到。
        //
        // 使用者 2026-08-26 裁定：放寬本處判準（選項 A），讓 DIRECTOR 真的能核准沖銷單。
        // 與 `erp.document.final_approve`（大額調整單終審，同樣只給 DIRECTOR、
        // 且沒有額外的 is_admin 關卡）的設計一致。
        if !user.has_permission("erp.document.reverse_approve") {
            return Err(AppError::Forbidden(
                "無權核准沖銷單（需 erp.document.reverse_approve）".into(),
            ));
        }
        let admin_id = user.id;

        let mut tx = pool.begin().await?;

        let reversal =
            sqlx::query_as::<_, Document>("SELECT * FROM documents WHERE id = $1 FOR UPDATE")
                .bind(reversal_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Document not found".to_string()))?;

        let original_id = reversal.reverses_doc_id.ok_or_else(|| {
            AppError::BusinessRule("此單據不是沖銷單，無法以沖銷流程核准".to_string())
        })?;
        if reversal.status != DocStatus::Submitted {
            return Err(AppError::BusinessRule(
                "沖銷單必須為已提交狀態才能核准".to_string(),
            ));
        }
        if reversal.created_by == admin_id {
            return Err(AppError::Forbidden(
                "職務分離：沖銷單的發起人不得自行核准".into(),
            ));
        }

        let original =
            sqlx::query_as::<_, Document>("SELECT * FROM documents WHERE id = $1 FOR UPDATE")
                .bind(original_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("原單據不存在".to_string()))?;

        let before_doc = reversal.clone();

        // 庫存鏡射：ledger 反向 + SLI 反向 + snapshot 重算（三者缺一即產生 drift，
        // 見 StockService::reverse_document_stock 的說明）。
        //
        // 不用 `?`：反向扣減若因「原入庫的貨已被領走」而擋下，同樣要先回滾再通知倉管
        // ——這種情況正是最該讓人知道的一種，東西不見了而沒有人開過單。
        let stock_drift: Vec<StorageDriftEvent> =
            match StockService::reverse_document_stock(&mut tx, &original, &reversal).await {
                Ok(events) => events,
                Err(e) => {
                    return Err(
                        rollback_then_notify_block(pool, tx, e, &reversal.doc_no, admin_id).await,
                    )
                }
            };

        // 會計鏡射：借貸互換。刻意**不**用 best-effort SAVEPOINT——
        // 庫存退回但傳票沒鏡射成功會讓帳永久歪掉，屬合規路徑，失敗即整筆 rollback。
        AccountingService::reverse_document_posting(&mut tx, &original, &reversal, admin_id)
            .await?;

        sqlx::query(
            r#"
            UPDATE documents SET
                status = $1,
                manager_approval_status = 'approved',
                manager_approved_by = $2,
                manager_approved_at = NOW(),
                approved_by = $2,
                approved_at = NOW(),
                updated_at = NOW()
            WHERE id = $3
            "#,
        )
        .bind(DocStatus::Approved)
        .bind(admin_id)
        .bind(reversal_id)
        .execute(&mut *tx)
        .await?;

        // 沖銷一張採購入庫單 → 回退來源採購單的入庫進度（2026-08-27 修）。
        //
        // 原本這裡完全不碰來源 PO：GRN 沖銷後 `receipt_status` 仍停在 `complete`，
        // 前端「採購入庫」按鈕（要求 pending/partial）消失，使用者開不出更正單；
        // 就算硬開，`ensure_no_over_receipt` 也會把已沖銷的量算進 received 而擋下。
        // 結果是「打錯 → 沖銷 → 重開」這條唯一的補救路徑走不完，PO 永久卡死。
        //
        // ⚠️ 必須在上面那個 UPDATE **之後**呼叫：`update_po_receipt_status` 的排除述詞
        // 要求沖銷單本身已是 `approved`，才看得到「原單已被沖銷」。
        //
        // 只重算不 raise：`ensure_no_over_receipt` 刻意不在此呼叫，沖銷是把量減回去，
        // 不可能造成超收，而對既有 legacy 超收資料炸錯只會擋住正當的沖銷。
        if original.doc_type == DocType::GRN {
            if let Some(po_id) = original.source_doc_id {
                Self::update_po_receipt_status(&mut tx, po_id).await?;
            }
        }

        let after_doc = sqlx::query_as::<_, Document>("SELECT * FROM documents WHERE id = $1")
            .bind(reversal_id)
            .fetch_one(&mut *tx)
            .await?;
        let lines = sqlx::query_as::<_, DocumentLine>(
            "SELECT * FROM document_lines WHERE document_id = $1 ORDER BY line_no",
        )
        .bind(reversal_id)
        .fetch_all(&mut *tx)
        .await?;

        // ⚠️ 這裡原本寫死「ADMIN 核准」。2026-08-26 放寬判準之後，DIRECTOR 也核准得了
        //（那正是本 PR 修的東西），而稽核紀錄仍會說是 ADMIN——**稽核紀錄說謊**。
        //
        // 稽核紀錄在 GLP 系統裡的全部價值就是「事後能還原誰做了什麼」，
        // 寫一個與事實不符的角色比不寫還糟。核准人身分已由 `approved_by` 欄位承載
        //（本方法上方 `UPDATE ... approved_by = $2` 綁的是 `admin_id`），
        // 這行顯示文字改為角色中立即可，不必再推導一次角色（那會是第二個事實來源）。
        let display = format!(
            "沖銷單 {}（原單 {}，已核准）",
            after_doc.doc_no, original.doc_no
        );
        let before_snap = DocumentAuditSnapshot {
            document: &before_doc,
            lines: &lines,
        };
        let after_snap = DocumentAuditSnapshot {
            document: &after_doc,
            lines: &lines,
        };
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ERP",
                event_type: "DOC_REVERSAL_APPROVE",
                entity: Some(AuditEntity::new("document", reversal_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before_snap), Some(&after_snap))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Document(reversal_id)).await;

        // 儲位帳失真 → commit 之後才通知（理由見 workflow.rs 的該函式說明）
        notify_storage_drift_after_commit(pool, &stock_drift, admin_id).await;

        Self::get_by_id(pool, reversal_id).await
    }
}
