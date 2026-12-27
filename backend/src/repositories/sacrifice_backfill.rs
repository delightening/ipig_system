//! 犧牲補登工具（`services::animal::sacrifice_backfill`）專用查詢。
//!
//! 本檔只有 SELECT；寫入一律走既有的 service。

use chrono::NaiveDate;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Result;

/// 以「耳號 + 出生日期」找到的候選動物（未刪除）。
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AnimalCandidate {
    pub id: Uuid,
    pub status: String,
    pub iacuc_no: Option<String>,
    pub pen_id: Option<Uuid>,
    pub version: i32,
    /// 是否已有犧牲紀錄（冪等判斷用）。
    pub has_sacrifice: bool,
}

pub struct SacrificeBackfillRepository;

impl SacrificeBackfillRepository {
    pub async fn find_candidates(
        pool: &PgPool,
        ear_tag: &str,
        birth_date: NaiveDate,
    ) -> Result<Vec<AnimalCandidate>> {
        let rows = sqlx::query_as::<_, AnimalCandidate>(
            r#"
            SELECT a.id, a.status::text AS status, a.iacuc_no, a.pen_id, a.version,
                   EXISTS (SELECT 1 FROM animal_sacrifices s
                           WHERE s.animal_id = a.id AND s.voided_at IS NULL)
                       AS has_sacrifice
            FROM animals a
            WHERE a.deleted_at IS NULL
              AND a.ear_tag = $1
              AND a.birth_date = $2
            ORDER BY a.id
            "#,
        )
        .bind(ear_tag)
        .bind(birth_date)
        .fetch_all(pool)
        .await?;
        Ok(rows)
    }

    /// 操作者的真實角色代碼（授權檢查用，不偽造）。
    pub async fn user_role_codes(pool: &PgPool, user_id: Uuid) -> Result<Vec<String>> {
        let rows = sqlx::query_scalar::<_, String>(
            "SELECT r.code FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = $1",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;
        Ok(rows)
    }
}
