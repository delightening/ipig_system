// Service 層：受控文件（含 SOP）— 編號、改版、核准發行與同仁簽閱

use serde_json::Value as JsonValue;
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::constants::CONTROLLED_DOC_NUMBERING_LOCK_KEY;
use crate::error::AppError;
use crate::middleware::ActorContext;
use crate::models::audit_diff::{AuditRedact, DataDiff};
use crate::models::controlled_documents::*;
use crate::repositories::controlled_documents as repo;
use crate::services::audit::{ActivityLogEntry, AuditEntity};
use crate::services::{
    refresh_stage_todos, AuditService, SignatureService, SignatureType, StageEntity,
};
use crate::Result;

const DOC_TYPE_SOP: &str = "sop";

pub struct ControlledDocumentService;

/// 要下載的檔案：儲存路徑與下載時的檔名（不含副檔名）。
pub struct DocumentFile {
    pub file_path: String,
    pub download_name: String,
}

async fn log_tx<T: serde::Serialize + AuditRedact>(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    event_type: &'static str,
    entity: AuditEntity<'_>,
    before: Option<&T>,
    after: &T,
) -> Result<()> {
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "GLP",
            event_type,
            entity: Some(entity),
            data_diff: Some(DataDiff::compute(before, Some(after))),
            request_context: None,
        },
    )
    .await?;
    Ok(())
}

fn not_found() -> AppError {
    AppError::NotFound("受控文件不存在".into())
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

fn version_text(version: i32, label: Option<&str>) -> String {
    label.map_or_else(|| format!("v{version}"), str::to_string)
}

/// QA-01-00-00 §6.2.2：版次依 A、B、C… 使用，Z 之後接 AA、AB。非大寫字母的版次無法推算。
fn next_version_label(label: &str) -> Option<String> {
    if label.is_empty() || !label.bytes().all(|b| b.is_ascii_uppercase()) {
        return None;
    }
    let mut letters = label.as_bytes().to_vec();
    for letter in letters.iter_mut().rev() {
        if *letter < b'Z' {
            *letter += 1;
            return String::from_utf8(letters).ok();
        }
        *letter = b'A';
    }
    letters.insert(0, b'A');
    String::from_utf8(letters).ok()
}

/// 編輯畫面能做的狀態變更。核准一律走 `approve`，由有核准權的人簽章。
fn check_status_change(from: &str, to: &str) -> Result<()> {
    let allowed = match to {
        "under_review" => from == "draft",
        "draft" => from == "under_review",
        "obsolete" => from != "obsolete",
        _ => false,
    };
    if allowed || from == to {
        return Ok(());
    }
    Err(AppError::BusinessRule(match to {
        "approved" | "active" | "effective" => {
            "文件核准須透過核准流程，不可由編輯更新直接設定".into()
        }
        _ => format!("文件狀態不可由 {from} 改為 {to}"),
    }))
}

impl ControlledDocumentService {
    pub async fn list(
        pool: &PgPool,
        params: &ControlledDocumentQuery,
    ) -> Result<Vec<ControlledDocumentWithOwner>> {
        repo::find_controlled_documents(pool, params).await
    }

    pub async fn get(pool: &PgPool, id: Uuid) -> Result<ControlledDocumentWithOwner> {
        repo::find_controlled_document_by_id(pool, id)
            .await?
            .ok_or_else(not_found)
    }

    pub async fn list_revisions(pool: &PgPool, id: Uuid) -> Result<Vec<DocumentRevision>> {
        repo::find_document_revisions(pool, id).await
    }

    pub async fn list_acknowledgments(
        pool: &PgPool,
        id: Uuid,
    ) -> Result<Vec<DocumentAcknowledgmentWithUser>> {
        repo::find_document_acknowledgments(pool, id).await
    }

    pub async fn create(
        pool: &PgPool,
        actor: &ActorContext,
        req: &CreateControlledDocumentRequest,
    ) -> Result<ControlledDocument> {
        let user = actor.require_user()?;
        let version_label = non_blank(req.version_label.as_deref())
            .or_else(|| (req.doc_type == DOC_TYPE_SOP).then_some("A"));
        let mut tx = pool.begin().await?;
        let number =
            Self::resolve_doc_number(&mut tx, req.doc_number.as_deref(), &req.doc_type).await?;

        let after = sqlx::query_as::<_, ControlledDocument>(
            r#"
            INSERT INTO controlled_documents
                (doc_number, title, doc_type, version_label, category, description,
                 effective_date, review_due_date, retention_years, owner_id)
            VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
            RETURNING *
        "#,
        )
        .bind(&number)
        .bind(&req.title)
        .bind(&req.doc_type)
        .bind(version_label)
        .bind(&req.category)
        .bind(&req.description)
        .bind(req.effective_date)
        .bind(req.review_due_date)
        .bind(req.retention_years)
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await?;
        repo::insert_revision(
            &mut *tx,
            after.id,
            after.current_version,
            version_label,
            "新制訂",
            user.id,
        )
        .await?;

        log_tx(
            &mut tx,
            actor,
            "CREATE",
            AuditEntity::new("controlled_document", after.id, &after.doc_number),
            None,
            &after,
        )
        .await?;
        tx.commit().await?;
        Ok(after)
    }

    pub async fn update(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateControlledDocumentRequest,
    ) -> Result<ControlledDocument> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_document(&mut *tx, id)
            .await?
            .ok_or_else(not_found)?;
        if let Some(status) = &req.status {
            check_status_change(&before.status, status)?;
        }

        let after = sqlx::query_as::<_, ControlledDocument>(
            r#"
            UPDATE controlled_documents SET
                title = COALESCE($2, title),
                category = COALESCE($3, category),
                description = COALESCE($4, description),
                status = COALESCE($5, status),
                effective_date = COALESCE($6, effective_date),
                review_due_date = COALESCE($7, review_due_date),
                retention_years = COALESCE($8, retention_years),
                obsoleted_at = CASE WHEN $5 = 'obsolete' THEN COALESCE(obsoleted_at, NOW())
                                    ELSE obsoleted_at END,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
        "#,
        )
        .bind(id)
        .bind(&req.title)
        .bind(&req.category)
        .bind(&req.description)
        .bind(&req.status)
        .bind(req.effective_date)
        .bind(req.review_due_date)
        .bind(req.retention_years)
        .fetch_one(&mut *tx)
        .await?;

        log_tx(
            &mut tx,
            actor,
            "UPDATE",
            AuditEntity::new("controlled_document", id, &after.doc_number),
            Some(&before),
            &after,
        )
        .await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::ControlledDocument(id)).await;
        Ok(after)
    }

    /// 寫入編輯中版次的檔案路徑。只有草稿能換檔，避免送審或核准後內容被替換。
    pub async fn set_file(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        file_path: &str,
    ) -> Result<()> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_document(&mut *tx, id)
            .await?
            .ok_or_else(not_found)?;
        Self::check_file_editable(&before.status)?;

        let after = sqlx::query_as::<_, ControlledDocument>(
            r#"
            UPDATE controlled_documents SET file_path = $2, updated_at = NOW()
            WHERE id = $1
            RETURNING *
        "#,
        )
        .bind(id)
        .bind(file_path)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE document_revisions SET file_path = $3 WHERE document_id = $1 AND version = $2",
        )
        .bind(id)
        .bind(after.current_version)
        .bind(file_path)
        .execute(&mut *tx)
        .await?;

        log_tx(
            &mut tx,
            actor,
            "UPDATE",
            AuditEntity::new("controlled_document", id, &after.doc_number),
            Some(&before),
            &after,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// 上傳前先確認文件存在且可換檔；真正的把關在 [`Self::set_file`] 的鎖內。
    pub async fn ensure_file_editable(pool: &PgPool, id: Uuid) -> Result<()> {
        let doc = Self::get(pool, id).await?;
        Self::check_file_editable(&doc.status)
    }

    fn check_file_editable(status: &str) -> Result<()> {
        if status != "draft" {
            return Err(AppError::BusinessRule(
                "只有草稿可以上傳檔案；已發行的文件請先改版".into(),
            ));
        }
        Ok(())
    }

    pub async fn approve(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        password: Option<&str>,
        handwriting_svg: Option<&str>,
        stroke_data: Option<&JsonValue>,
    ) -> Result<ControlledDocument> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;
        let before = repo::lock_document(&mut *tx, id)
            .await?
            .ok_or_else(not_found)?;

        if before.status != "under_review" {
            return Err(AppError::BusinessRule(
                "只有審查中（under_review）的文件可以核准；草稿須先送審".into(),
            ));
        }
        // A3 職權分離：受控文件全類型，核准人不得為文件擁有者（撰寫者）本人。
        if before.owner_id == Some(user.id) {
            return Err(AppError::Forbidden(
                "職權分離：受控文件的核准人不得為文件擁有者（撰寫者）本人".into(),
            ));
        }

        let after = Self::release_tx(&mut tx, id, user.id).await?;
        let content = format!(
            "APPROVE:controlled_document:{}:v{}",
            after.doc_number, after.current_version
        );
        SignatureService::sign_record_tx(
            &mut tx,
            pool,
            actor,
            "controlled_document",
            &id.to_string(),
            user.id,
            SignatureType::Approve,
            &content,
            password,
            handwriting_svg,
            stroke_data,
        )
        .await?;

        log_tx(
            &mut tx,
            actor,
            "APPROVE",
            AuditEntity::new("controlled_document", id, &after.doc_number),
            Some(&before),
            &after,
        )
        .await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::ControlledDocument(id)).await;
        Ok(after)
    }

    /// 把編輯中的版次設為同仁應閱讀的版次，並在該版次留下核准人。
    async fn release_tx(
        tx: &mut Transaction<'_, Postgres>,
        id: Uuid,
        approver_id: Uuid,
    ) -> Result<ControlledDocument> {
        let after = sqlx::query_as::<_, ControlledDocument>(
            r#"
            UPDATE controlled_documents SET
                status = 'approved', released_version = current_version,
                approved_by = $2, approved_at = NOW(), updated_at = NOW()
            WHERE id = $1
            RETURNING *
        "#,
        )
        .bind(id)
        .bind(approver_id)
        .fetch_one(&mut **tx)
        .await?;
        sqlx::query(
            r#"
            UPDATE document_revisions SET approved_by = $3, approved_at = $4
            WHERE document_id = $1 AND version = $2
        "#,
        )
        .bind(id)
        .bind(after.current_version)
        .bind(approver_id)
        .bind(after.approved_at)
        .execute(&mut **tx)
        .await?;
        Ok(after)
    }

    /// 開始改版：文件回到草稿，同仁在新版核准前仍讀到上一個發行版次。
    pub async fn create_revision(
        pool: &PgPool,
        actor: &ActorContext,
        document_id: Uuid,
        req: &CreateRevisionRequest,
    ) -> Result<DocumentRevision> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;
        let doc = repo::lock_document(&mut *tx, document_id)
            .await?
            .ok_or_else(not_found)?;
        if doc.status == "obsolete" || doc.released_version != Some(doc.current_version) {
            return Err(AppError::BusinessRule(
                "只有已發行的文件可以改版；草稿與審查中的文件請直接修改".into(),
            ));
        }
        let version = doc.current_version + 1;
        let label = Self::revision_label(&doc, req.version_label.as_deref())?;

        sqlx::query(
            r#"
            UPDATE controlled_documents SET
                status = 'draft', current_version = $2, version_label = $3,
                file_path = NULL, approved_by = NULL, approved_at = NULL, updated_at = NOW()
            WHERE id = $1
        "#,
        )
        .bind(document_id)
        .bind(version)
        .bind(&label)
        .execute(&mut *tx)
        .await?;
        let after = repo::insert_revision(
            &mut *tx,
            document_id,
            version,
            label.as_deref(),
            &req.change_summary,
            user.id,
        )
        .await?;

        let display = format!(
            "{} {}",
            doc.doc_number,
            version_text(version, label.as_deref())
        );
        log_tx(
            &mut tx,
            actor,
            "CREATE",
            AuditEntity::new("document_revision", after.id, &display),
            None,
            &after,
        )
        .await?;
        tx.commit().await?;
        Ok(after)
    }

    fn revision_label(doc: &ControlledDocument, requested: Option<&str>) -> Result<Option<String>> {
        let current = doc.version_label.as_deref();
        match (non_blank(requested), current) {
            (Some(label), _) if Some(label) == current => {
                Err(AppError::Validation("新版次不可與目前版次相同".into()))
            }
            (Some(label), _) => Ok(Some(label.to_string())),
            (None, None) => Ok(None),
            (None, Some(label)) => next_version_label(label).map(Some).ok_or_else(|| {
                AppError::Validation(format!("無法由目前版次「{label}」推算下一版，請填寫版次"))
            }),
        }
    }

    pub async fn revision_file(pool: &PgPool, id: Uuid, version: i32) -> Result<DocumentFile> {
        let doc = Self::get(pool, id).await?;
        let revision = Self::list_revisions(pool, id)
            .await?
            .into_iter()
            .find(|r| r.version == version)
            .ok_or_else(|| AppError::NotFound("沒有這個版次".into()))?;
        Self::document_file(&doc, revision)
    }

    // ── 同仁閱讀與簽閱 ──────────────────────────────────────────
    // `sop_only`：只有閱讀權限的同仁只看得到 SOP；可檢視受控文件的人看得到所有已發行文件。

    pub async fn list_released(
        pool: &PgPool,
        user_id: Uuid,
        sop_only: bool,
    ) -> Result<Vec<ReleasedDocument>> {
        repo::find_released_documents(pool, user_id, sop_only).await
    }

    pub async fn released_file(pool: &PgPool, id: Uuid, sop_only: bool) -> Result<DocumentFile> {
        let revision = repo::find_released_revision(pool, id, sop_only)
            .await?
            .ok_or_else(not_found)?;
        let doc = Self::get(pool, id).await?;
        Self::document_file(&doc, revision)
    }

    fn document_file(
        doc: &ControlledDocumentWithOwner,
        revision: DocumentRevision,
    ) -> Result<DocumentFile> {
        let version = version_text(revision.version, revision.version_label.as_deref());
        Ok(DocumentFile {
            download_name: format!("{}{} {}", doc.doc_number, version, doc.title),
            file_path: revision
                .file_path
                .ok_or_else(|| AppError::NotFound("這個版次還沒有上傳檔案".into()))?,
        })
    }

    /// 簽閱目前發行的版次。同一版次重複簽閱時保留第一次的時間。
    pub async fn acknowledge(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        sop_only: bool,
    ) -> Result<DocumentAcknowledgment> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;
        let revision = repo::find_released_revision(&mut *tx, id, sop_only)
            .await?
            .ok_or_else(not_found)?;
        if revision.file_path.is_none() {
            return Err(AppError::BusinessRule(
                "這個版次還沒有上傳檔案，無法簽閱".into(),
            ));
        }

        let inserted = sqlx::query_as::<_, DocumentAcknowledgment>(
            r#"
            INSERT INTO document_acknowledgments (document_id, user_id, version_acknowledged)
            VALUES ($1,$2,$3)
            ON CONFLICT (document_id, user_id, version_acknowledged) DO NOTHING
            RETURNING *
        "#,
        )
        .bind(id)
        .bind(user.id)
        .bind(revision.version)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(after) = inserted else {
            return Self::existing_acknowledgment(&mut tx, id, user.id, revision.version).await;
        };

        let (doc_number,): (String,) =
            sqlx::query_as("SELECT doc_number FROM controlled_documents WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?;
        let display = format!(
            "{} {}",
            doc_number,
            version_text(revision.version, revision.version_label.as_deref())
        );
        log_tx(
            &mut tx,
            actor,
            "ACKNOWLEDGE",
            AuditEntity::new("document_acknowledgment", after.id, &display),
            None,
            &after,
        )
        .await?;
        tx.commit().await?;
        Ok(after)
    }

    async fn existing_acknowledgment(
        conn: &mut PgConnection,
        document_id: Uuid,
        user_id: Uuid,
        version: i32,
    ) -> Result<DocumentAcknowledgment> {
        let row = sqlx::query_as::<_, DocumentAcknowledgment>(
            r#"
            SELECT * FROM document_acknowledgments
            WHERE document_id = $1 AND user_id = $2 AND version_acknowledged = $3
        "#,
        )
        .bind(document_id)
        .bind(user_id)
        .bind(version)
        .fetch_one(conn)
        .await?;
        Ok(row)
    }

    /// 指定編號時檢查是否重複，否則自動編號。與寫入同一個 tx，鎖定到寫入完成。
    async fn resolve_doc_number(
        conn: &mut PgConnection,
        requested: Option<&str>,
        doc_type: &str,
    ) -> Result<String> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
            .bind(CONTROLLED_DOC_NUMBERING_LOCK_KEY)
            .execute(&mut *conn)
            .await?;
        let Some(number) = non_blank(requested) else {
            return Self::generate_doc_number(conn, doc_type).await;
        };
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM controlled_documents WHERE doc_number = $1)",
        )
        .bind(number)
        .fetch_one(conn)
        .await?;
        if taken {
            return Err(AppError::Conflict(format!(
                "文件編號 {number} 已經有人使用"
            )));
        }
        Ok(number.to_string())
    }

    async fn generate_doc_number(conn: &mut PgConnection, doc_type: &str) -> Result<String> {
        let prefix = match doc_type {
            "quality_manual" => "QM",
            DOC_TYPE_SOP => "SOP",
            "form" => "FM",
            "external" => "EXT",
            "policy" => "POL",
            "report" => "RPT",
            _ => "DOC",
        };
        let prefix = format!("{prefix}-{}-", chrono::Utc::now().format("%Y"));
        // 取現有最大流水號而非筆數：手動編號與併入的文件不佔自動編號的流水號。
        let last: Option<i64> = sqlx::query_scalar(
            r#"
            SELECT MAX(substr(doc_number, length($1) + 1)::bigint)
            FROM controlled_documents
            WHERE starts_with(doc_number, $1)
              AND substr(doc_number, length($1) + 1) ~ '^[0-9]{1,9}$'
        "#,
        )
        .bind(&prefix)
        .fetch_one(conn)
        .await?;
        Ok(format!("{prefix}{:04}", last.unwrap_or(0) + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::{check_status_change, next_version_label};

    #[test]
    fn version_labels_follow_the_sop() {
        let next = |label| next_version_label(label);
        assert_eq!(next("A").as_deref(), Some("B"));
        assert_eq!(next("Z").as_deref(), Some("AA"));
        assert_eq!(next("AA").as_deref(), Some("AB"));
        assert_eq!(next("AZ").as_deref(), Some("BA"));
        assert_eq!(next("ZZ").as_deref(), Some("AAA"));
        assert_eq!(next("1.0"), None);
        assert_eq!(next(""), None);
    }

    #[test]
    fn editing_cannot_release_a_document() {
        for status in ["approved", "active", "effective"] {
            assert!(check_status_change("draft", status).is_err(), "{status}");
            assert!(check_status_change("under_review", status).is_err());
        }
        assert!(check_status_change("obsolete", "draft").is_err());
        assert!(check_status_change("approved", "draft").is_err());
        assert!(check_status_change("draft", "under_review").is_ok());
        assert!(check_status_change("approved", "obsolete").is_ok());
    }
}
