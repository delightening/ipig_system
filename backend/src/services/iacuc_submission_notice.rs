//! 計畫新送審的 Email 通知：每次送審只通知一次。
//!
//! 排程每兩小時檢查一次，但只在上班時段寄信。以「送審版本」登記是否通知過，
//! 而不是用固定的回看時間：回看時間比間隔長會重複通知，比間隔短則漏掉夜間與假日的送審。

use sqlx::{FromRow, PgPool};
use uuid::Uuid;

use crate::{
    middleware::{ActorContext, SYSTEM_USER_ID},
    services::{
        notification::StaffEmail, IdempotencyService, IdempotentOperation, IdempotentRequest,
        NotificationService, RenderedEmail,
    },
    utils::html_escape::html_escape_minimal,
    Result,
};

/// 往回找幾天內的送審。要跨得過週末與短暫停機，且必須短於識別碼的保留天數（7 天），
/// 否則識別碼被清掉後會再通知一次。
const LOOKBACK_DAYS: i32 = 5;

#[derive(FromRow)]
struct Submission {
    version_id: Uuid,
    protocol_no: String,
    title: String,
    pi_name: Option<String>,
}

pub struct IacucSubmissionNotice;

impl IacucSubmissionNotice {
    /// 通知還沒通知過的送審案，回傳這次通知的件數。
    ///
    /// 「登記已通知」與「信件排入寄送」在同一個交易：中途失敗就一起復原，下次再試。
    pub async fn send_pending(pool: &PgPool) -> Result<usize> {
        let recipients = Self::recipients(pool).await?;
        if recipients.is_empty() {
            tracing::info!("[IACUC] iacuc_notify_emails 未設定，跳過通知");
            return Ok(0);
        }

        let mut tx = pool.begin().await?;
        let submissions: Vec<Submission> = sqlx::query_as(
            r#"
            SELECT v.id AS version_id, p.protocol_no, p.title, u.display_name AS pi_name
            FROM protocols p
            JOIN LATERAL (
                SELECT id, submitted_at FROM protocol_versions
                WHERE protocol_id = p.id
                ORDER BY version_no DESC
                LIMIT 1
            ) v ON true
            LEFT JOIN users u ON u.id = p.pi_user_id
            WHERE p.status = 'SUBMITTED'
              AND v.submitted_at >= NOW() - make_interval(days => $1)
            ORDER BY v.submitted_at, v.id
            "#,
        )
        .bind(LOOKBACK_DAYS)
        .fetch_all(&mut *tx)
        .await?;

        let mut unnotified = Vec::new();
        for submission in submissions {
            let id = submission.version_id;
            let request = IdempotentRequest::new(id, &id)?;
            let notified = IdempotencyService::claim_tx(
                &mut tx,
                SYSTEM_USER_ID,
                IdempotentOperation::IacucSubmissionNotify,
                Some(&request),
                id,
            )
            .await?;
            if notified.is_none() {
                unnotified.push(submission);
            }
        }
        if unnotified.is_empty() {
            tracing::info!("[IACUC] 沒有尚未通知的送審案");
            return Ok(0);
        }

        // 收件人為 system_settings 設定字串（非 users 表）→ 只套寄送時間窗，不做請假判斷。
        let service = NotificationService::new(pool.clone());
        let actor = ActorContext::System {
            reason: "iacuc_submission_notification",
        };
        let email = render(&unnotified);
        for address in &recipients {
            service
                .dispatch_staff_email_on(
                    &mut *tx,
                    &actor,
                    ("iacuc_submission", SYSTEM_USER_ID),
                    StaffEmail {
                        to_email: address.clone(),
                        to_name: "IACUC 執行秘書".to_string(),
                        recipient_user_id: None,
                        email: email.clone(),
                    },
                )
                .await?;
        }
        tx.commit().await?;

        tracing::info!(
            "[IACUC] 送審通知已排入寄送：{} 件新案 → {} 位收件人",
            unnotified.len(),
            recipients.len()
        );
        Ok(unnotified.len())
    }

    async fn recipients(pool: &PgPool) -> Result<Vec<String>> {
        let raw: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT value FROM system_settings WHERE key = 'iacuc_notify_emails'",
        )
        .fetch_optional(pool)
        .await?;
        Ok(raw
            .as_ref()
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect())
    }
}

fn render(submissions: &[Submission]) -> RenderedEmail {
    let count = submissions.len();
    let applicant = |s: &Submission| s.pi_name.clone().unwrap_or_else(|| "—".into());
    let list_html: String = submissions
        .iter()
        .map(|s| {
            format!(
                "<li><strong>{}</strong> — {}（申請人：{}）</li>",
                html_escape_minimal(&s.protocol_no),
                html_escape_minimal(&s.title),
                html_escape_minimal(&applicant(s)),
            )
        })
        .collect();
    let list_plain = submissions
        .iter()
        .map(|s| format!("{} — {}（{}）", s.protocol_no, s.title, applicant(s)))
        .collect::<Vec<_>>()
        .join("\n");

    RenderedEmail {
        subject: format!("【iPig IACUC】新送審案件通知 - 共 {count} 件"),
        html_body: format!(
            r#"<html><body style="font-family:Microsoft JhengHei,sans-serif;max-width:600px;margin:0 auto">
<h2 style="color:#1e40af">IACUC 新送審案件通知</h2>
<p>以下計畫書已完成送審，請至 iPig 系統進行行政預審：</p>
<ul style="line-height:2">{list_html}</ul>
<p style="margin-top:24px">
  <a href="https://ipigsystem.asia" style="background:#2563eb;color:#fff;padding:8px 16px;border-radius:6px;text-decoration:none">
    前往 iPig 系統
  </a>
</p>
<hr style="margin-top:32px"/>
<p style="color:#94a3b8;font-size:12px">此信由 iPig 系統自動發送，請勿直接回覆</p>
</body></html>"#
        ),
        plain_body: format!(
            "IACUC 新送審案件通知\n\n{list_plain}\n\n請至 https://ipigsystem.asia 進行行政預審。"
        ),
    }
}
