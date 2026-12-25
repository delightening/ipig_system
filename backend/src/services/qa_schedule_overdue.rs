//! 稽查排程項目逾期標記（每日排程用）。

use serde::Serialize;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::audit_diff::{AuditRedact, DataDiff},
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, NotificationService, QaPlanService,
    },
    time, Result,
};

/// 稽核紀錄用的項目狀態快照（只含本流程會動到與辨識所需的欄位）。
#[derive(Debug, Clone, Serialize, FromRow)]
struct ItemStatusSnapshot {
    id: Uuid,
    title: String,
    planned_date: chrono::NaiveDate,
    status: String,
}

impl AuditRedact for ItemStatusSnapshot {}

impl QaPlanService {
    /// 把超過預定日期仍為「已規劃」的項目標為逾期，回傳這次轉為逾期的項目 id。
    ///
    /// 「執行中」代表稽查已開始，不改；已完成或取消的排程也不動。
    /// 狀態變更與稽核紀錄在同一個交易內。
    pub async fn mark_overdue_schedule_items(pool: &PgPool) -> Result<Vec<Uuid>> {
        let actor = ActorContext::System {
            reason: "qa_schedule_overdue_scheduler",
        };
        let mut tx = pool.begin().await?;
        let updated: Vec<ItemStatusSnapshot> = sqlx::query_as(
            r#"
            UPDATE qa_schedule_items si
            SET status = 'overdue', updated_at = NOW()
            FROM qa_audit_schedules s
            WHERE s.id = si.schedule_id
              AND s.status NOT IN ('completed', 'cancelled')
              AND si.status = 'planned'
              AND si.actual_date IS NULL
              AND si.planned_date < $1
            RETURNING si.id, si.title, si.planned_date, si.status::text AS status
            "#,
        )
        .bind(time::today_taiwan_naive())
        .fetch_all(&mut *tx)
        .await?;

        for after in &updated {
            let before = ItemStatusSnapshot {
                status: "planned".to_string(),
                ..after.clone()
            };
            AuditService::log_activity_tx(
                &mut tx,
                &actor,
                ActivityLogEntry {
                    event_category: "GLP",
                    event_type: "UPDATE",
                    entity: Some(AuditEntity::new(
                        "qa_schedule_items",
                        after.id,
                        &after.title,
                    )),
                    data_diff: Some(DataDiff::compute(Some(&before), Some(after))),
                    request_context: None,
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(updated.into_iter().map(|i| i.id).collect())
    }

    /// 每日排程入口：先標記逾期，再提醒。回傳（標記數, 通知數）。
    pub async fn run_overdue_check(pool: &PgPool) -> Result<(usize, i32)> {
        let newly_overdue = Self::mark_overdue_schedule_items(pool).await?;
        let notified = NotificationService::new(pool.clone())
            .send_overdue_audit_reminders(&newly_overdue)
            .await?;
        Ok((newly_overdue.len(), notified))
    }
}
