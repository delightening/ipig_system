//! 審查流程裡原本直接寫在 handler 的查詢與通知。
//!
//! `handlers/protocol/review.rs` 曾有 12 處 `sqlx::query`，違反「handler 只做 HTTP
//! 解析與回應組裝」的分層規則。這裡把它們原樣搬進 service：SQL、錯誤處理、
//! 通知的觸發條件都沒有改，只是換了住處。

use std::sync::Arc;

use sqlx::PgPool;
use uuid::Uuid;

use super::ProtocolService;
use crate::{
    config::Config, models::ReviewAssignmentResponse, services::NotificationService, AppError,
    Result,
};

impl ProtocolService {
    /// 由計畫版本 id 取得計畫 id。版本不存在時回錯誤。
    pub async fn protocol_id_of_version(pool: &PgPool, protocol_version_id: Uuid) -> Result<Uuid> {
        let protocol_id =
            sqlx::query_scalar("SELECT protocol_id FROM protocol_versions WHERE id = $1")
                .bind(protocol_version_id)
                .fetch_one(pool)
                .await?;
        Ok(protocol_id)
    }

    /// 列出計畫的審查指派：審查委員在前，獸醫審查在後。
    pub async fn list_review_assignments(
        pool: &PgPool,
        protocol_id: Uuid,
    ) -> Result<Vec<ReviewAssignmentResponse>> {
        let assignments: Vec<ReviewAssignmentResponse> = sqlx::query_as(
            r#"SELECT ra.id, ra.protocol_id, ra.reviewer_id,
            COALESCE(u_rev.display_name, u_rev.email) as reviewer_name, u_rev.email as reviewer_email,
            ra.assigned_by, COALESCE(u_as.display_name, u_as.email) as assigned_by_name,
            ra.assigned_at, ra.completed_at, ra.is_primary_reviewer, ra.review_stage
        FROM review_assignments ra
        JOIN users u_rev ON ra.reviewer_id = u_rev.id
        JOIN users u_as ON ra.assigned_by = u_as.id
        WHERE ra.protocol_id = $1"#,
        )
        .bind(protocol_id)
        .fetch_all(pool)
        .await?;
        let vet_assignments: Vec<ReviewAssignmentResponse> = sqlx::query_as(
            r#"SELECT vra.id, vra.protocol_id, vra.vet_id as reviewer_id,
            COALESCE(u_vet.display_name, u_vet.email) as reviewer_name, u_vet.email as reviewer_email,
            COALESCE(vra.assigned_by, vra.id) as assigned_by,
            COALESCE(u_as.display_name, u_as.email, 'System') as assigned_by_name,
            vra.assigned_at, vra.completed_at, true as is_primary_reviewer,
            'VET_REVIEW'::text as review_stage
        FROM vet_review_assignments vra
        JOIN users u_vet ON vra.vet_id = u_vet.id
        LEFT JOIN users u_as ON vra.assigned_by = u_as.id
        WHERE vra.protocol_id = $1"#,
        )
        .bind(protocol_id)
        .fetch_all(pool)
        .await?;

        let review_count = assignments.len();
        let vet_count = vet_assignments.len();
        let mut all_assignments = assignments;
        all_assignments.extend(vet_assignments);
        tracing::info!(
            "[list_review_assignments] protocol_id: {}, found {} review + {} vet = {} total",
            protocol_id,
            review_count,
            vet_count,
            all_assignments.len()
        );
        Ok(all_assignments)
    }

    /// 「自草稿送出回覆」的權限：計畫的 PI、SD，或在計畫內角色為 PI 的成員。
    ///
    /// SD（study_director_user_id）為 CO_EDITOR 後繼，沿用其「自草稿提交回覆」權。
    /// 意見不存在回 NotFound；無權限回 Forbidden。
    pub async fn ensure_can_submit_reply_from_draft(
        pool: &PgPool,
        comment_id: Uuid,
        user_id: Uuid,
    ) -> Result<()> {
        let comment_info: Option<(Uuid,)> = sqlx::query_as(
            r#"SELECT pv.protocol_id FROM review_comments rc JOIN protocol_versions pv ON rc.protocol_version_id = pv.id WHERE rc.id = $1"#,
        )
        .bind(comment_id)
        .fetch_optional(pool)
        .await?;
        let (protocol_id,) =
            comment_info.ok_or_else(|| AppError::NotFound("Comment not found".to_string()))?;

        let is_authorized: (bool,) = sqlx::query_as(
            r#"SELECT EXISTS(
            SELECT 1 FROM protocols WHERE id = $1 AND (pi_user_id = $2 OR study_director_user_id = $2)
            UNION SELECT 1 FROM user_protocols WHERE protocol_id = $1 AND user_id = $2 AND role_in_protocol = 'PI'
        )"#,
        )
        .bind(protocol_id)
        .bind(user_id)
        .fetch_one(pool)
        .await?;
        if !is_authorized.0 {
            return Err(AppError::Forbidden(
                "Only PI or Co-editor can submit reply from draft".to_string(),
            ));
        }
        Ok(())
    }

    /// 審查指派後的通知。在背景 task 裡呼叫：查不到計畫就安靜結束，通知失敗只記 warn。
    pub async fn notify_reviewer_assigned(
        db: PgPool,
        config: Arc<Config>,
        protocol_id: Uuid,
        reviewer_id: Uuid,
    ) {
        // 查詢計畫資訊與 PI 姓名
        let info: Option<(String, String)> =
            sqlx::query_as("SELECT protocol_no, title FROM protocols WHERE id = $1")
                .bind(protocol_id)
                .fetch_optional(&db)
                .await
                .ok()
                .flatten();
        let Some((pno, ptitle)) = info else {
            return;
        };

        // PI 姓名（客人）：以研究資料 basic.pi 為準，fallback FK 使用者
        // SQL-SAFE: pi_display_name 只收此處寫死的欄位運算式，計畫 id 走 bind
        let pi_name: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM protocols p JOIN users u ON p.pi_user_id = u.id WHERE p.id = $1",
            crate::utils::pi_sql::pi_display_name("u.display_name, u.email"),
        )))
        .bind(protocol_id)
        .fetch_one(&db)
        .await
        .unwrap_or_else(|_| "Unknown".to_string());

        let svc = NotificationService::new(db);
        if let Err(e) = svc
            .notify_review_assignment(
                protocol_id,
                &pno,
                &ptitle,
                &pi_name,
                reviewer_id,
                None,
                Some(config.as_ref()),
            )
            .await
        {
            tracing::warn!("發送審查指派通知失敗: {e}");
        }
    }

    /// 新增審查意見後的通知；若所有指定委員都已發表意見，再發「全員意見完成」。
    /// 在背景 task 裡呼叫。
    pub async fn notify_review_comment_created(
        db: PgPool,
        protocol_version_id: Uuid,
        commenter: String,
        content: String,
    ) {
        let info: Option<(Uuid, String, String)> = sqlx::query_as(
            r#"SELECT p.id, p.protocol_no, p.title FROM protocols p JOIN protocol_versions pv ON p.id = pv.protocol_id WHERE pv.id = $1"#,
        )
        .bind(protocol_version_id)
        .fetch_optional(&db)
        .await
        .ok()
        .flatten();
        let Some((pid, pno, ptitle)) = info else {
            return;
        };

        let svc = NotificationService::new(db.clone());
        if let Err(e) = svc
            .notify_review_comment_created(pid, &pno, &commenter, &content)
            .await
        {
            tracing::warn!("發送審查意見通知失敗: {e}");
        }

        // 檢查是否所有指定委員都已發表意見 → 觸發 all_reviews_completed
        let all_commented: Option<(bool,)> = sqlx::query_as(
            r#"
                SELECT NOT EXISTS(
                    SELECT 1 FROM review_assignments ra
                    WHERE ra.protocol_id = $1
                      AND NOT EXISTS(
                          SELECT 1 FROM review_comments rc
                          WHERE rc.protocol_id = ra.protocol_id
                            AND rc.reviewer_id = ra.reviewer_id
                            AND rc.parent_comment_id IS NULL
                      )
                )
                "#,
        )
        .bind(pid)
        .fetch_optional(&db)
        .await
        .ok()
        .flatten();
        if let Some((true,)) = all_commented {
            if let Err(e) = svc.notify_all_reviews_completed(pid, &pno, &ptitle).await {
                tracing::warn!("發送全員意見完成通知失敗: {e}");
            }
        }
    }

    /// 標記意見已解決之後：若該計畫所有頂層意見都已解決，發「全部意見已解決」通知。
    /// 在背景 task 裡呼叫。
    pub async fn notify_if_all_comments_resolved(db: PgPool, protocol_id: Uuid) {
        // 取得計畫資訊
        let info: Option<(String, String)> =
            sqlx::query_as("SELECT protocol_no, title FROM protocols WHERE id = $1")
                .bind(protocol_id)
                .fetch_optional(&db)
                .await
                .ok()
                .flatten();
        let Some((pno, ptitle)) = info else {
            return;
        };

        // 檢查是否所有意見都已解決（僅檢查頂層意見，非回覆）
        let all_resolved: Option<(bool,)> = sqlx::query_as(
            r#"
                SELECT NOT EXISTS(
                    SELECT 1 FROM review_comments
                    WHERE protocol_id = $1
                      AND parent_comment_id IS NULL
                      AND is_resolved = false
                )
                "#,
        )
        .bind(protocol_id)
        .fetch_optional(&db)
        .await
        .ok()
        .flatten();

        if let Some((true,)) = all_resolved {
            let svc = NotificationService::new(db);
            if let Err(e) = svc
                .notify_all_comments_resolved(protocol_id, &pno, &ptitle)
                .await
            {
                tracing::warn!("發送全部意見已解決通知失敗: {e}");
            }
        }
    }
}
