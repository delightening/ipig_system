//! 稽查逾期與訓練到期提醒（每日排程用）。
//!
//! 兩者都是「固定通知」：收件人由資料決定（稽查負責人、受訓本人）加上持有管理權限者，
//! 不經 `notification_routing`，只建立站內通知、不寄 email。
//!
//! 每位收件人收到的是**一則彙整**，不是一筆資料一則；同一類提醒 7 天內不重複，
//! 避免同一件未處理的事每天洗版。例外是當天才轉為逾期的稽查，會立即通知。

use std::collections::{BTreeMap, HashSet};

use chrono::{Days, NaiveDate};
use sqlx::FromRow;
use uuid::Uuid;

use crate::{
    models::{CreateNotificationRequest, NotificationType},
    time, Result,
};

use super::NotificationService;

/// 訓練到期前幾天開始提醒。
const TRAINING_REMIND_BEFORE_DAYS: u64 = 30;
/// 同一收件人、同一類提醒的最短間隔（天）。
const REMINDER_INTERVAL_DAYS: u64 = 7;
/// 彙整內容最多列出幾筆，其餘以「另有 N 筆」表示。
pub(super) const MAX_LISTED: usize = 10;

const QA_OVERDUE_ENTITY: &str = "qa_schedule_overdue";
const TRAINING_EXPIRY_ENTITY: &str = "training_expiry";

#[derive(Debug, Clone, FromRow)]
struct OverdueAuditRow {
    id: Uuid,
    title: String,
    schedule_title: String,
    planned_date: NaiveDate,
    responsible_person_id: Option<Uuid>,
    responsible_name: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
struct ExpiringTrainingRow {
    user_id: Uuid,
    user_name: String,
    course_name: String,
    expires_at: NaiveDate,
}

/// 逐行列出，超過 [`MAX_LISTED`] 筆時收尾為「另有 N 筆」。
pub(super) fn bullet_list(lines: &[String]) -> String {
    let mut out: Vec<String> = lines
        .iter()
        .take(MAX_LISTED)
        .map(|l| format!("・{l}"))
        .collect();
    if lines.len() > MAX_LISTED {
        out.push(format!("另有 {} 筆", lines.len() - MAX_LISTED));
    }
    out.join("\n")
}

fn training_line(row: &ExpiringTrainingRow, today: NaiveDate, with_name: bool) -> String {
    let state = if row.expires_at < today {
        "已到期"
    } else {
        "即將到期"
    };
    let who = if with_name {
        format!("{}：", row.user_name)
    } else {
        String::new()
    };
    format!(
        "{who}{}（{}，{state}）",
        row.course_name,
        row.expires_at.format("%Y-%m-%d")
    )
}

impl NotificationService {
    /// 提醒所有逾期未完成的稽查項目。`newly_overdue` 為本次剛轉為逾期的項目 id，
    /// 收件人名下有這種項目時不受 7 天間隔限制。
    ///
    /// 收件人＝該項目負責人（只看到自己的）＋ 持有 `qau.schedule.manage` 者（看到全部）。
    pub async fn send_overdue_audit_reminders(&self, newly_overdue: &[Uuid]) -> Result<i32> {
        let rows: Vec<OverdueAuditRow> = sqlx::query_as(
            r#"
            SELECT si.id, si.title, s.title AS schedule_title, si.planned_date,
                   u.id AS responsible_person_id, u.display_name AS responsible_name
            FROM qa_schedule_items si
            JOIN qa_audit_schedules s ON s.id = si.schedule_id
            LEFT JOIN users u ON u.id = si.responsible_person_id
                             AND u.is_active = true AND u.deleted_at IS NULL
            WHERE si.status = 'overdue'
              AND s.status NOT IN ('completed', 'cancelled')
            ORDER BY si.planned_date, si.title
            "#,
        )
        .fetch_all(&self.db)
        .await?;
        if rows.is_empty() {
            return Ok(0);
        }

        let mut by_user: BTreeMap<Uuid, Vec<&OverdueAuditRow>> = BTreeMap::new();
        for row in &rows {
            if let Some(uid) = row.responsible_person_id {
                by_user.entry(uid).or_default().push(row);
            }
        }
        for uid in self
            .active_users_with_permission("qau.schedule.manage")
            .await?
        {
            by_user.insert(uid, rows.iter().collect());
        }

        let new_ids: HashSet<Uuid> = newly_overdue.iter().copied().collect();
        let recent = self.recently_reminded_users(QA_OVERDUE_ENTITY).await?;
        let mut count = 0;
        for (uid, items) in by_user {
            let has_new = items.iter().any(|i| new_ids.contains(&i.id));
            if recent.contains(&uid) && !has_new {
                continue;
            }
            let lines: Vec<String> = items
                .iter()
                .map(|i| {
                    format!(
                        "{} / {}（預定 {}，負責人：{}）",
                        i.schedule_title,
                        i.title,
                        i.planned_date.format("%Y-%m-%d"),
                        i.responsible_name.as_deref().unwrap_or("未指定")
                    )
                })
                .collect();
            count += self
                .create_reminder(
                    uid,
                    format!("稽查逾期：{} 項待處理", items.len()),
                    format!("下列稽查已超過預定日期：\n{}", bullet_list(&lines)),
                    QA_OVERDUE_ENTITY,
                )
                .await;
        }
        Ok(count)
    }

    /// 提醒 30 天內到期與已到期的訓練。
    ///
    /// 每人每課程只看**最新一筆**：續訓是新增一筆而不是改舊紀錄，若連舊紀錄一起看，
    /// 已續訓的人會一直收到提醒。
    ///
    /// 收件人＝受訓本人（只看到自己的）＋ 持有 `training.manage` 者（看到全部）。
    pub async fn send_training_expiry_reminders(&self) -> Result<i32> {
        let today = time::today_taiwan_naive();
        let rows: Vec<ExpiringTrainingRow> = sqlx::query_as(
            r#"
            SELECT latest.user_id, latest.user_name, latest.course_name, latest.expires_at
            FROM (
                SELECT DISTINCT ON (tr.user_id, lower(btrim(tr.course_name)))
                       tr.user_id, u.display_name AS user_name, tr.course_name, tr.expires_at
                FROM training_records tr
                JOIN users u ON u.id = tr.user_id
                WHERE u.is_active = true AND u.deleted_at IS NULL
                ORDER BY tr.user_id, lower(btrim(tr.course_name)),
                         tr.completed_at DESC, tr.created_at DESC
            ) latest
            WHERE latest.expires_at <= $1
            ORDER BY latest.expires_at, latest.user_name, latest.course_name
            "#,
        )
        .bind(today + Days::new(TRAINING_REMIND_BEFORE_DAYS))
        .fetch_all(&self.db)
        .await?;
        if rows.is_empty() {
            return Ok(0);
        }

        let managers: HashSet<Uuid> = self
            .active_users_with_permission("training.manage")
            .await?
            .into_iter()
            .collect();
        let mut by_user: BTreeMap<Uuid, Vec<&ExpiringTrainingRow>> = BTreeMap::new();
        for row in &rows {
            by_user.entry(row.user_id).or_default().push(row);
        }
        for uid in &managers {
            by_user.insert(*uid, rows.iter().collect());
        }

        let recent = self.recently_reminded_users(TRAINING_EXPIRY_ENTITY).await?;
        let mut count = 0;
        for (uid, items) in by_user {
            if recent.contains(&uid) {
                continue;
            }
            let expired = items.iter().filter(|i| i.expires_at < today).count();
            let is_manager = managers.contains(&uid);
            let lines: Vec<String> = items
                .iter()
                .map(|i| training_line(i, today, is_manager))
                .collect();
            count += self
                .create_reminder(
                    uid,
                    format!(
                        "訓練到期提醒：已到期 {expired} 項、{TRAINING_REMIND_BEFORE_DAYS} 天內到期 {} 項",
                        items.len() - expired
                    ),
                    format!(
                        "請安排複訓，完成後新增一筆訓練紀錄：\n{}",
                        bullet_list(&lines)
                    ),
                    TRAINING_EXPIRY_ENTITY,
                )
                .await;
        }
        Ok(count)
    }

    /// 建立一則彙整提醒，回傳建立數（失敗只記 warn，不影響其他收件人）。
    async fn create_reminder(
        &self,
        user_id: Uuid,
        title: String,
        content: String,
        entity_type: &str,
    ) -> i32 {
        let request = CreateNotificationRequest {
            user_id,
            notification_type: NotificationType::SystemAlert,
            title,
            content: Some(content),
            related_entity_type: Some(entity_type.to_string()),
            related_entity_id: None,
        };
        match self.create_notification(request).await {
            Ok(_) => 1,
            Err(e) => {
                tracing::warn!(user_id = %user_id, entity_type, "建立到期提醒失敗: {e}");
                0
            }
        }
    }

    /// 最近 [`REMINDER_INTERVAL_DAYS`] 天內（以台灣日期計）已收過此類提醒的使用者。
    async fn recently_reminded_users(&self, entity_type: &str) -> Result<HashSet<Uuid>> {
        let since = time::today_taiwan_naive() - Days::new(REMINDER_INTERVAL_DAYS);
        let ids: Vec<Uuid> = sqlx::query_scalar(
            r#"
            SELECT DISTINCT user_id FROM notifications
            WHERE related_entity_type = $1
              AND (created_at AT TIME ZONE 'Asia/Taipei')::date > $2
            "#,
        )
        .bind(entity_type)
        .bind(since)
        .fetch_all(&self.db)
        .await?;
        Ok(ids.into_iter().collect())
    }

    /// 經角色持有某權限的在職使用者。
    async fn active_users_with_permission(&self, permission: &str) -> Result<Vec<Uuid>> {
        let ids = sqlx::query_scalar(
            r#"
            SELECT DISTINCT u.id
            FROM users u
            JOIN user_roles ur ON ur.user_id = u.id
            JOIN roles r ON r.id = ur.role_id AND r.is_active = true
            JOIN role_permissions rp ON rp.role_id = r.id
            JOIN permissions p ON p.id = rp.permission_id
            WHERE p.code = $1
              AND u.is_active = true AND u.deleted_at IS NULL
            "#,
        )
        .bind(permission)
        .fetch_all(&self.db)
        .await?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bullet_list_truncates_and_reports_the_rest() {
        let lines: Vec<String> = (1..=MAX_LISTED + 3).map(|i| format!("項目 {i}")).collect();
        let text = bullet_list(&lines);
        assert_eq!(text.lines().count(), MAX_LISTED + 1);
        assert!(text.ends_with("另有 3 筆"));
        assert_eq!(bullet_list(&lines[..1]), "・項目 1");
    }

    #[test]
    fn training_expiring_today_is_not_yet_expired() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 24).expect("valid date");
        let row = ExpiringTrainingRow {
            user_id: Uuid::nil(),
            user_name: "王小明".into(),
            course_name: "動物照護".into(),
            expires_at: today,
        };
        assert_eq!(
            training_line(&row, today, true),
            "王小明：動物照護（2026-12-24，即將到期）"
        );
        assert_eq!(
            training_line(&row, today + Days::new(1), false),
            "動物照護（2026-12-24，已到期）"
        );
    }
}
