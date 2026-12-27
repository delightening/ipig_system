// Balance Expiration Job
// 處理特休和補休到期

use chrono::{Days, NaiveDate, Utc};
use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::{
    models::{CreateNotificationRequest, NotificationType},
    services::NotificationService,
    Result,
};

/// 到期前幾天開始提醒。
const WARN_BEFORE_DAYS: u64 = 30;
/// 同一筆額度的最短提醒間隔（天）。
const REMINDER_INTERVAL_DAYS: u64 = 7;
const BALANCE_EXPIRY_ENTITY: &str = "balance_expiry";

pub struct BalanceExpirationJob;

impl BalanceExpirationJob {
    /// 執行到期處理
    pub async fn run(pool: &PgPool) -> Result<ExpirationSummary> {
        let today = crate::time::today_taiwan_naive();

        // 處理特休到期
        let annual_expired = Self::expire_annual_leave(pool, today).await?;

        // 處理補休到期
        let comp_time_expired = Self::expire_comp_time(pool, today).await?;

        // 發送到期通知
        Self::send_expiry_warnings(pool, today).await?;

        Ok(ExpirationSummary {
            annual_leave_expired: annual_expired,
            comp_time_expired,
            processed_at: chrono::Utc::now(),
        })
    }

    /// 處理特休到期
    async fn expire_annual_leave(pool: &PgPool, today: NaiveDate) -> Result<i64> {
        // 標記已到期的特休
        let result = sqlx::query(
            r#"
            UPDATE annual_leave_entitlements
            SET is_expired = true,
                expired_days = entitled_days - used_days,
                expiry_processed_at = NOW(),
                updated_at = NOW()
            WHERE expires_at < $1
              AND is_expired = false
              AND entitled_days > used_days
            "#,
        )
        .bind(today)
        .execute(pool)
        .await?;

        let expired_count = result.rows_affected() as i64;

        // 記錄到期明細
        if expired_count > 0 {
            tracing::info!("Expired {} annual leave entitlements", expired_count);
        }

        Ok(expired_count)
    }

    /// 處理補休到期
    async fn expire_comp_time(pool: &PgPool, today: NaiveDate) -> Result<i64> {
        // 標記已到期的補休
        let result = sqlx::query(
            r#"
            UPDATE comp_time_balances
            SET is_expired = true,
                expired_hours = original_hours - used_hours,
                expiry_processed_at = NOW(),
                updated_at = NOW()
            WHERE expires_at < $1
              AND is_expired = false
              AND original_hours > used_hours
            "#,
        )
        .bind(today)
        .execute(pool)
        .await?;

        let expired_count = result.rows_affected() as i64;

        if expired_count > 0 {
            tracing::info!("Expired {} comp time balances", expired_count);
        }

        Ok(expired_count)
    }

    /// 提醒 30 天內到期的特休與補休，回傳建立的通知數。
    ///
    /// 同一筆額度 7 天內只提醒一次；排程重跑或手動補跑都不會重複。
    pub async fn send_expiry_warnings(pool: &PgPool, today: NaiveDate) -> Result<u32> {
        let rows: Vec<ExpiringBalance> = sqlx::query_as(
            r#"
            WITH expiring AS (
                SELECT a.id, a.user_id, a.entitled_days - COALESCE(a.used_days, 0) AS remaining,
                       a.expires_at, false AS is_comp_time
                FROM annual_leave_entitlements a
                WHERE a.expires_at BETWEEN $1 AND $2 AND a.is_expired = false
                UNION ALL
                SELECT c.id, c.user_id, c.original_hours - COALESCE(c.used_hours, 0),
                       c.expires_at, true
                FROM comp_time_balances c
                WHERE c.expires_at BETWEEN $1 AND $2 AND c.is_expired = false
            )
            SELECT e.id, e.user_id, e.remaining, e.expires_at, e.is_comp_time
            FROM expiring e
            JOIN users u ON u.id = e.user_id AND u.is_active = true AND u.deleted_at IS NULL
            WHERE e.remaining > 0
              AND NOT EXISTS (
                  SELECT 1 FROM notifications n
                  WHERE n.user_id = e.user_id
                    AND n.related_entity_type = $3
                    AND n.related_entity_id = e.id
                    AND (n.created_at AT TIME ZONE 'Asia/Taipei')::date > $4
              )
            ORDER BY e.expires_at, e.id
            "#,
        )
        .bind(today)
        .bind(today + Days::new(WARN_BEFORE_DAYS))
        .bind(BALANCE_EXPIRY_ENTITY)
        .bind(today - Days::new(REMINDER_INTERVAL_DAYS))
        .fetch_all(pool)
        .await?;

        let service = NotificationService::new(pool.clone());
        let mut count = 0;
        for row in rows {
            let entitlement_id = row.id;
            // 一筆失敗不影響其他人的提醒。
            match service.create_notification(row.into_request(today)).await {
                Ok(_) => count += 1,
                Err(e) => {
                    tracing::warn!(%entitlement_id, "建立假期到期提醒失敗: {e}");
                }
            }
        }
        Ok(count)
    }
}

/// 即將到期的一筆特休（天）或補休（小時）。
#[derive(Debug, FromRow)]
struct ExpiringBalance {
    id: Uuid,
    user_id: Uuid,
    remaining: Decimal,
    expires_at: NaiveDate,
    is_comp_time: bool,
}

impl ExpiringBalance {
    fn into_request(self, today: NaiveDate) -> CreateNotificationRequest {
        let (kind, unit) = if self.is_comp_time {
            ("補休", "小時")
        } else {
            ("特休", "天")
        };
        CreateNotificationRequest {
            user_id: self.user_id,
            notification_type: NotificationType::SystemAlert,
            title: format!("{kind}即將到期提醒"),
            content: Some(format!(
                "您有 {} {unit}{kind}將於 {} 到期（剩 {} 天），請儘早安排使用。",
                self.remaining.normalize(),
                self.expires_at.format("%Y/%m/%d"),
                (self.expires_at - today).num_days()
            )),
            related_entity_type: Some(BALANCE_EXPIRY_ENTITY.to_string()),
            related_entity_id: Some(self.id),
        }
    }
}

#[derive(Debug)]
pub struct ExpirationSummary {
    pub annual_leave_expired: i64,
    pub comp_time_expired: i64,
    pub processed_at: chrono::DateTime<Utc>,
}
