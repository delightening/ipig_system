//! 變更申請編號（AD-04-01 F 版 §6.2.4，2026-12-24 使用者裁定照 SOP）
//!
//! - 建立時先給申請流水號 `{IACUC_NO}-C01`，`revision_number = 0`。
//! - 主要變更核准後才換成研究編號 `{IACUC_NO}-R01`；被否決的不佔號。
//! - 次要變更不佔 R 編號，沿用申請流水號。
//! - 主要變更最多三次，超過須提出新申請案。
//!
//! 裁定前建立的變更已經有 R 編號，一律不改；新的 R 編號接在既有最大號之後，不重複。

use sqlx::PgConnection;
use uuid::Uuid;

use super::AmendmentService;
use crate::{models::AmendmentType, AppError, Result};

/// 每份計畫的主要變更次數上限。
pub(super) const MAX_MAJOR_AMENDMENTS: i64 = 3;

/// 同一計畫的取號與次數檢查必須排隊，否則並行時會重號或超過上限。交易結束自動釋放。
async fn lock_numbering(conn: &mut PgConnection, protocol_id: Uuid) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('amendment_no:' || $1::text, 0))")
        .bind(protocol_id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn protocol_iacuc_no(conn: &mut PgConnection, protocol_id: Uuid) -> Result<String> {
    sqlx::query_scalar::<_, Option<String>>("SELECT iacuc_no FROM protocols WHERE id = $1")
        .bind(protocol_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| AppError::NotFound("Protocol not found".into()))?
        .ok_or_else(|| AppError::BadRequest("Protocol has no IACUC number".into()))
}

impl AmendmentService {
    /// 申請流水號，例如 `PIG-114001-C01`。
    pub(super) async fn next_application_no(
        conn: &mut PgConnection,
        protocol_id: Uuid,
    ) -> Result<String> {
        lock_numbering(&mut *conn, protocol_id).await?;
        let iacuc_no = protocol_iacuc_no(&mut *conn, protocol_id).await?;
        // 核准後換成 R 編號的那幾筆已看不到流水號，所以以「已建立的筆數」為下限，避免重發
        let next: i64 = sqlx::query_scalar(
            r"SELECT GREATEST(
                  COUNT(*),
                  COALESCE(MAX(substring(amendment_no FROM '-C([0-9]+)$')::bigint), 0)
              ) + 1
              FROM amendments WHERE protocol_id = $1",
        )
        .bind(protocol_id)
        .fetch_one(conn)
        .await?;
        Ok(format!("{iacuc_no}-C{next:02}"))
    }

    /// 下一個 R 編號，例如 `(PIG-114001-R02, 2)`。
    pub(super) async fn next_revision_no(
        conn: &mut PgConnection,
        protocol_id: Uuid,
    ) -> Result<(String, i32)> {
        lock_numbering(&mut *conn, protocol_id).await?;
        let iacuc_no = protocol_iacuc_no(&mut *conn, protocol_id).await?;
        let revision: i32 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(revision_number), 0) + 1 FROM amendments WHERE protocol_id = $1",
        )
        .bind(protocol_id)
        .fetch_one(conn)
        .await?;
        Ok((format!("{iacuc_no}-R{revision:02}"), revision))
    }

    /// 變更核准時換發 R 編號，回傳新編號；次要變更與已有 R 編號者維持原號，回 `None`。
    pub(super) async fn assign_revision_no(
        conn: &mut PgConnection,
        amendment_id: Uuid,
    ) -> Result<Option<String>> {
        let (protocol_id, amendment_type, revision): (Uuid, AmendmentType, i32) = sqlx::query_as(
            "SELECT protocol_id, amendment_type, revision_number FROM amendments WHERE id = $1",
        )
        .bind(amendment_id)
        .fetch_one(&mut *conn)
        .await?;
        if amendment_type == AmendmentType::Minor || revision > 0 {
            return Ok(None);
        }
        let (no, revision) = Self::next_revision_no(&mut *conn, protocol_id).await?;
        sqlx::query("UPDATE amendments SET amendment_no = $2, revision_number = $3 WHERE id = $1")
            .bind(amendment_id)
            .bind(&no)
            .bind(revision)
            .execute(conn)
            .await?;
        Ok(Some(no))
    }

    /// 主要變更次數上限：已核准與審查中的都算，被否決的與次要變更不算。
    pub(super) async fn ensure_major_quota(
        conn: &mut PgConnection,
        protocol_id: Uuid,
        amendment_id: Uuid,
    ) -> Result<()> {
        lock_numbering(&mut *conn, protocol_id).await?;
        let used: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM amendments \
             WHERE protocol_id = $1 AND id <> $2 \
               AND amendment_type = 'MAJOR' AND status <> 'REJECTED'",
        )
        .bind(protocol_id)
        .bind(amendment_id)
        .fetch_one(conn)
        .await?;
        if used >= MAX_MAJOR_AMENDMENTS {
            return Err(AppError::BusinessRule(format!(
                "此計畫的主要變更已達 {MAX_MAJOR_AMENDMENTS} 次（R{MAX_MAJOR_AMENDMENTS}），\
                 依 AD-04-01 §6.2.4 須提出新申請案。請改分類為「重大變更」並說明原因"
            )));
        }
        Ok(())
    }
}
