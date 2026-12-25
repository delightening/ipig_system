// Repository 層：受控文件（含 SOP）查詢

use sqlx::{PgExecutor, PgPool};
use uuid::Uuid;

use crate::models::controlled_documents::*;
use crate::Result;

pub async fn find_controlled_documents(
    pool: &PgPool,
    params: &ControlledDocumentQuery,
) -> Result<Vec<ControlledDocumentWithOwner>> {
    let page = params.page.unwrap_or(1).max(1);
    let page_size = params.page_size.unwrap_or(500).clamp(1, 500);
    let offset = (page - 1) * page_size;

    let rows = sqlx::query_as::<_, ControlledDocumentWithOwner>(
        r#"
        SELECT d.*, u.display_name AS owner_name,
               d.file_path IS NOT NULL AS has_file,
               r.version_label AS released_version_label,
               (SELECT COUNT(*) FROM document_acknowledgments a
                WHERE a.document_id = d.id AND a.version_acknowledged = d.released_version) AS ack_count
        FROM controlled_documents d
        LEFT JOIN users u ON u.id = d.owner_id
        LEFT JOIN document_revisions r ON r.document_id = d.id AND r.version = d.released_version
        WHERE ($1::text IS NULL OR d.doc_type = $1)
          AND ($2::text IS NULL OR d.status = $2)
          AND ($3::text IS NULL OR d.category = $3)
        ORDER BY d.doc_number
        LIMIT $4 OFFSET $5
    "#,
    )
    .bind(&params.doc_type)
    .bind(&params.status)
    .bind(&params.category)
    .bind(page_size)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn find_controlled_document_by_id(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<ControlledDocumentWithOwner>> {
    let row = sqlx::query_as::<_, ControlledDocumentWithOwner>(
        r#"
        SELECT d.*, u.display_name AS owner_name,
               d.file_path IS NOT NULL AS has_file,
               r.version_label AS released_version_label,
               (SELECT COUNT(*) FROM document_acknowledgments a
                WHERE a.document_id = d.id AND a.version_acknowledged = d.released_version) AS ack_count
        FROM controlled_documents d
        LEFT JOIN users u ON u.id = d.owner_id
        LEFT JOIN document_revisions r ON r.document_id = d.id AND r.version = d.released_version
        WHERE d.id = $1
    "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// 鎖定並讀取更新前的內容，供規則檢查與操作紀錄比對。
pub async fn lock_document(
    executor: impl PgExecutor<'_>,
    id: Uuid,
) -> Result<Option<ControlledDocument>> {
    let row = sqlx::query_as::<_, ControlledDocument>(
        "SELECT * FROM controlled_documents WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(executor)
    .await?;
    Ok(row)
}

pub async fn find_document_revisions(
    pool: &PgPool,
    document_id: Uuid,
) -> Result<Vec<DocumentRevision>> {
    let rows = sqlx::query_as::<_, DocumentRevision>(
        "SELECT * FROM document_revisions WHERE document_id = $1 ORDER BY version DESC",
    )
    .bind(document_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn insert_revision(
    executor: impl PgExecutor<'_>,
    document_id: Uuid,
    version: i32,
    version_label: Option<&str>,
    change_summary: &str,
    revised_by: Uuid,
) -> Result<DocumentRevision> {
    let row = sqlx::query_as::<_, DocumentRevision>(
        r#"
        INSERT INTO document_revisions
            (document_id, version, version_label, change_summary, revised_by)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING *
    "#,
    )
    .bind(document_id)
    .bind(version)
    .bind(version_label)
    .bind(change_summary)
    .bind(revised_by)
    .fetch_one(executor)
    .await?;
    Ok(row)
}

pub async fn find_document_acknowledgments(
    pool: &PgPool,
    document_id: Uuid,
) -> Result<Vec<DocumentAcknowledgmentWithUser>> {
    let rows = sqlx::query_as::<_, DocumentAcknowledgmentWithUser>(
        r#"
        SELECT a.user_id, u.display_name AS user_name, a.version_acknowledged, a.acknowledged_at
        FROM document_acknowledgments a
        JOIN users u ON u.id = a.user_id
        WHERE a.document_id = $1
        ORDER BY a.version_acknowledged DESC, a.acknowledged_at
    "#,
    )
    .bind(document_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 已發行且未廢止的文件；`sop_only` 時只含 SOP。
pub async fn find_released_documents(
    pool: &PgPool,
    user_id: Uuid,
    sop_only: bool,
) -> Result<Vec<ReleasedDocument>> {
    let rows = sqlx::query_as::<_, ReleasedDocument>(
        r#"
        SELECT d.id, d.doc_number, d.title, d.doc_type, d.category,
               r.version, r.version_label, r.change_summary, r.approved_at,
               r.file_path IS NOT NULL AS has_file,
               a.acknowledged_at AS my_acknowledged_at
        FROM controlled_documents d
        JOIN document_revisions r ON r.document_id = d.id AND r.version = d.released_version
        LEFT JOIN document_acknowledgments a
               ON a.document_id = d.id AND a.user_id = $1 AND a.version_acknowledged = r.version
        WHERE d.status <> 'obsolete'
          AND (NOT $2 OR d.doc_type = 'sop')
        ORDER BY d.doc_number
    "#,
    )
    .bind(user_id)
    .bind(sop_only)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 目前發行版次的紀錄；條件同 [`find_released_documents`]。
pub async fn find_released_revision(
    executor: impl PgExecutor<'_>,
    document_id: Uuid,
    sop_only: bool,
) -> Result<Option<DocumentRevision>> {
    let row = sqlx::query_as::<_, DocumentRevision>(
        r#"
        SELECT r.*
        FROM controlled_documents d
        JOIN document_revisions r ON r.document_id = d.id AND r.version = d.released_version
        WHERE d.id = $1
          AND d.status <> 'obsolete'
          AND (NOT $2 OR d.doc_type = 'sop')
        FOR SHARE OF d
    "#,
    )
    .bind(document_id)
    .bind(sop_only)
    .fetch_optional(executor)
    .await?;
    Ok(row)
}
