//! 附件與 SOP 文件的資料庫存取。
//!
//! 這些查詢原本直接寫在 `handlers/upload.rs`（10 處 `sqlx::query`），違反「handler
//! 只做 HTTP 解析與回應組裝」的分層規則。這裡把它們原樣搬進 service：SQL 與回傳
//! 型別都沒有改。檔案本身的讀寫仍在 `FileService`，權限檢查仍在 handler 與 `access`。

use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

use super::{FileCategory, UploadResult};
use crate::Result;

/// 附件資料結構
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Attachment {
    pub id: Uuid,
    pub entity_type: String,
    pub entity_id: String,
    pub file_name: String,
    pub file_path: String,
    pub file_size: i64,
    pub mime_type: String,
    pub uploaded_by: Uuid,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

pub struct AttachmentService;

impl AttachmentService {
    /// 列出某個 entity 的附件，新的在前。
    ///
    /// entity_id 在 DB 為 UUID，用 entity_id::text 回傳以符合 struct 的 String 型別。
    pub async fn list_by_entity(
        pool: &PgPool,
        entity_type: &str,
        entity_id: &str,
    ) -> Result<Vec<Attachment>> {
        let attachments = sqlx::query_as(
            r#"
        SELECT id, entity_type, entity_id::text AS entity_id, file_name, file_path,
               file_size::bigint AS file_size, mime_type, uploaded_by, created_at
        FROM attachments
        WHERE entity_type = $1 AND entity_id::text = $2
        ORDER BY created_at DESC
        "#,
        )
        .bind(entity_type)
        .bind(entity_id)
        .fetch_all(pool)
        .await?;
        Ok(attachments)
    }

    /// 以 id 取單筆附件（entity_id::text 以符合 struct 的 String 型別）。
    pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Attachment>> {
        let attachment = sqlx::query_as(
            r#"SELECT id, entity_type, entity_id::text AS entity_id, file_name, file_path,
                  file_size::bigint AS file_size, mime_type, uploaded_by, created_at
           FROM attachments WHERE id = $1"#,
        )
        .bind(id)
        .fetch_optional(pool)
        .await?;
        Ok(attachment)
    }

    /// 刪除附件的資料庫紀錄。檔案本身由呼叫端先行刪除。
    pub async fn delete_record(pool: &PgPool, id: Uuid) -> Result<()> {
        sqlx::query(r#"DELETE FROM attachments WHERE id = $1"#)
            .bind(id)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// 儲存附件記錄到資料庫
    pub async fn insert(
        pool: &PgPool,
        category: FileCategory,
        entity_type: &str,
        entity_id: &str,
        upload_result: &UploadResult,
        uploaded_by: Uuid,
    ) -> Result<Uuid> {
        let id: (Uuid,) = sqlx::query_as(
            r#"
        INSERT INTO attachments (id, category, entity_type, entity_id, file_name, file_path, file_size, mime_type, uploaded_by)
        VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id
        "#,
        )
        .bind(category.as_str())
        .bind(entity_type)
        .bind(entity_id)
        .bind(&upload_result.file_name)
        .bind(&upload_result.file_path)
        .bind(upload_result.file_size)
        .bind(&upload_result.mime_type)
        .bind(uploaded_by)
        .fetch_one(pool)
        .await?;

        Ok(id.0)
    }

    /// 儲存動物記錄附件到 animal_record_attachments 表（record_id 為 UUID）
    pub async fn insert_animal_record_attachment(
        pool: &PgPool,
        record_type: &str,
        record_id: Uuid,
        file_type: &str,
        upload_result: &UploadResult,
    ) -> Result<Uuid> {
        let id: (Uuid,) = sqlx::query_as(
            r#"
        INSERT INTO animal_record_attachments (id, record_type, record_id, file_type, file_name, file_path, file_size, mime_type, created_at)
        VALUES (gen_random_uuid(), $1::animal_record_type, $2, $3::animal_file_type, $4, $5, $6, $7, NOW())
        RETURNING id
        "#,
        )
        .bind(record_type)
        .bind(record_id)
        .bind(file_type)
        .bind(&upload_result.file_name)
        .bind(&upload_result.file_path)
        .bind(upload_result.file_size)
        .bind(&upload_result.mime_type)
        .fetch_one(pool)
        .await?;

        Ok(id.0)
    }

    /// 動物的犧牲記錄 id（animal_sacrifices.id 為 UUID）；尚未建立時回 `None`。
    pub async fn find_sacrifice_id(pool: &PgPool, animal_id: Uuid) -> Result<Option<Uuid>> {
        let id = sqlx::query_scalar("SELECT id FROM animal_sacrifices WHERE animal_id = $1")
            .bind(animal_id)
            .fetch_optional(pool)
            .await?;
        Ok(id)
    }

    /// SOP 記錄是否存在。
    pub async fn sop_document_exists(pool: &PgPool, sop_id: Uuid) -> Result<bool> {
        let exists =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM qa_sop_documents WHERE id = $1)")
                .bind(sop_id)
                .fetch_one(pool)
                .await?;
        Ok(exists)
    }

    /// 更新 SOP 文件的檔案路徑，回傳受影響的列數。
    ///
    /// 刻意回傳原始的 `sqlx::Error`：呼叫端要分辨「更新出錯」與「0 列受影響」
    /// （檢查之後 SOP 被刪掉），兩者都必須回滾剛上傳的檔案。
    pub async fn set_sop_document_file_path(
        pool: &PgPool,
        sop_id: Uuid,
        file_path: &str,
    ) -> std::result::Result<u64, sqlx::Error> {
        sqlx::query("UPDATE qa_sop_documents SET file_path = $1, updated_at = NOW() WHERE id = $2")
            .bind(file_path)
            .bind(sop_id)
            .execute(pool)
            .await
            .map(|result| result.rows_affected())
    }

    /// SOP 文件的 `(file_path, title)`；記錄不存在時回 `None`。
    pub async fn find_sop_document_file(
        pool: &PgPool,
        sop_id: Uuid,
    ) -> Result<Option<(Option<String>, String)>> {
        let row = sqlx::query_as("SELECT file_path, title FROM qa_sop_documents WHERE id = $1")
            .bind(sop_id)
            .fetch_optional(pool)
            .await?;
        Ok(row)
    }
}
