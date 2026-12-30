//! 新進豬隻隔離期（SOP TU-03-07 §6.3：於隔離舍適應 14 天，期間未經許可不得進行試驗）。
//!
//! - 隔離結束日預設為「進場日 + 14 天」，當天起可分配。
//! - 獸醫師只能延後，不能早於進場後 14 天（2026-12-30 使用者裁定：動物規則不開例外）。
//!   調整後的日期存在 `animals.quarantine_end_date`（NULL＝用預設值），原因寫入稽核。
//! - 查詢一律用 `GREATEST(quarantine_end_date, entry_date + 14)`：過去已提前的日期、
//!   或事後更正進場日，都不會讓隔離短於 14 天（`GREATEST` 會略過 NULL）。
//! - 所有進場豬隻、所有計畫都適用，包含飼養計畫（`protocol_no = '000'`）：先隔離，
//!   再進入飼養或試驗計畫（2026-12-24 使用者裁定）。

use chrono::{Duration, NaiveDate};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::AnimalService;
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::{AuditRedact, DataDiff},
        AnimalStatus,
    },
    services::{
        access,
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// 新進豬隻隔離天數（TU-03-07 §6.3）
pub(crate) const QUARANTINE_DAYS: i32 = 14;
/// 隔離結束日最多可延到今天起幾天後，擋掉打錯年份之類的輸入
const MAX_EXTENSION_DAYS: i64 = 90;
const REASON_MAX_CHARS: usize = 500;

/// 調整隔離結束日的請求
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
pub struct SetQuarantineEndRequest {
    /// 隔離結束日，當天起可分配到計畫
    pub end_date: NaiveDate,
    /// 調整原因（必填，最多 500 字）
    pub reason: String,
}

/// 調整隔離結束日的回應
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct QuarantineEndResponse {
    pub animal_id: Uuid,
    pub quarantine_until: NaiveDate,
}

#[derive(serde::Serialize)]
struct QuarantineSnapshot {
    quarantine_until: NaiveDate,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

impl AuditRedact for QuarantineSnapshot {}

impl AnimalService {
    /// 動物分配到計畫前，確認 `on` 這天隔離期都已結束；任一隻未滿就整批拒絕。
    /// 呼叫端須已鎖住動物列。
    pub(in crate::services::animal) async fn ensure_quarantine_done(
        conn: &mut PgConnection,
        animal_ids: &[Uuid],
        on: NaiveDate,
    ) -> Result<()> {
        let blocked: Vec<(String, NaiveDate)> = sqlx::query_as(
            r#"
            SELECT a.ear_tag, GREATEST(a.quarantine_end_date, a.entry_date + $3::int)
            FROM animals a
            WHERE a.id = ANY($1)
              AND GREATEST(a.quarantine_end_date, a.entry_date + $3::int) > $2
            ORDER BY a.ear_tag
            "#,
        )
        .bind(animal_ids)
        .bind(on)
        .bind(QUARANTINE_DAYS)
        .fetch_all(conn)
        .await?;

        if blocked.is_empty() {
            return Ok(());
        }
        let list = blocked
            .iter()
            .map(|(ear_tag, until)| format!("{ear_tag}（{until} 起可分配）"))
            .collect::<Vec<_>>()
            .join("、");
        Err(AppError::BadRequest(format!(
            "以下動物在 {on} 仍在隔離期內，不可分配到計畫：{list}"
        )))
    }

    /// 獸醫師延後隔離結束日 — Service-driven audit
    pub async fn set_quarantine_end(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        req: &SetQuarantineEndRequest,
    ) -> Result<QuarantineEndResponse> {
        actor.require_user()?;
        let id = scope.id();
        let reason = req.reason.trim();
        if reason.is_empty() || reason.chars().count() > REASON_MAX_CHARS {
            return Err(AppError::Validation(format!(
                "請填寫調整原因（最多 {REASON_MAX_CHARS} 字）"
            )));
        }

        let mut tx = pool.begin().await?;
        let (ear_tag, status, entry_date, before): (String, AnimalStatus, NaiveDate, NaiveDate) =
            sqlx::query_as(
                r#"
                SELECT ear_tag, status, entry_date, GREATEST(quarantine_end_date, entry_date + $2::int)
                FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE
                "#,
            )
            .bind(id)
            .bind(QUARANTINE_DAYS)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        if !status.is_active_in_facility() {
            return Err(AppError::BadRequest(
                "已離場的動物不可調整隔離結束日".to_string(),
            ));
        }
        ensure_end_date_plausible(req.end_date, entry_date, crate::time::today_taiwan_naive())?;

        sqlx::query(
            "UPDATE animals SET quarantine_end_date = $2, version = version + 1, updated_at = NOW() WHERE id = $1",
        )
        .bind(id)
        .bind(req.end_date)
        .execute(&mut *tx)
        .await?;

        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "ANIMAL_QUARANTINE_END_SET",
                entity: Some(AuditEntity::new("animal", id, &ear_tag)),
                data_diff: Some(DataDiff::compute(
                    Some(&QuarantineSnapshot {
                        quarantine_until: before,
                        reason: None,
                    }),
                    Some(&QuarantineSnapshot {
                        quarantine_until: req.end_date,
                        reason: Some(reason.to_string()),
                    }),
                )),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(QuarantineEndResponse {
            animal_id: id,
            quarantine_until: req.end_date,
        })
    }
}

fn ensure_end_date_plausible(end: NaiveDate, entry: NaiveDate, today: NaiveDate) -> Result<()> {
    let earliest = entry + Duration::days(i64::from(QUARANTINE_DAYS));
    let latest = today + Duration::days(MAX_EXTENSION_DAYS);
    if end < earliest || end > latest {
        return Err(AppError::Validation(format!(
            "隔離至少 {QUARANTINE_DAYS} 天，結束日須介於 {earliest} 與 {latest} 之間"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_date_is_bounded_by_day_fourteen_and_ninety_days_from_today() {
        let d = |s: &str| s.parse::<NaiveDate>().expect("date");
        let (entry, today) = (d("2026-12-20"), d("2026-12-24"));
        assert!(ensure_end_date_plausible(d("2027-01-03"), entry, today).is_ok());
        assert!(ensure_end_date_plausible(d("2027-01-02"), entry, today).is_err());
        assert!(ensure_end_date_plausible(d("2027-03-24"), entry, today).is_ok());
        assert!(ensure_end_date_plausible(d("2027-03-25"), entry, today).is_err());
    }
}
