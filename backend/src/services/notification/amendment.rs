// 修正案通知

use uuid::Uuid;

use crate::{
    constants::{ROLE_IACUC_CHAIR, ROLE_VET},
    error::AppError,
    models::{CreateNotificationRequest, NotificationType},
};

use super::NotificationService;

impl NotificationService {
    /// 修正案狀態變更通知 — 角色驅動走路由表，PI/Coeditor 維持程式碼邏輯
    /// 函數名稱保留為 notify_amendment_progress 以維持與現有 caller 的相容性
    pub async fn notify_amendment_progress(
        &self,
        amendment_id: Uuid,
        protocol_id: Uuid,
        protocol_no: &str,
        amendment_title: &str,
        new_status: &str,
        operator_id: Uuid,
        reason: Option<&str>,
        _config: Option<&crate::config::Config>,
    ) -> Result<i32, AppError> {
        let status_text = match new_status {
            "submitted" => "已提交",
            "under_review" => "審查中",
            "revision_required" => "要求修正",
            "resubmitted" => "已重新提交",
            "approved" => "已核准",
            "rejected" => "已駁回",
            "vet_review" => "待獸醫審查",
            "classified" => "已分類",
            "pending_chair" => "待召集人簽核",
            "admin_approved" => "已核准（次要變更）",
            _ => new_status,
        };

        let title = format!("[iPig] 修正案更新 - {} / {}", protocol_no, amendment_title);
        let content = format!(
            "修正案狀態已更新。\n\n所屬計畫：{}\n修正案：{}\n新狀態：{}\n{}",
            protocol_no,
            amendment_title,
            status_text,
            reason.map(|r| format!("說明：{}", r)).unwrap_or_default()
        );

        let mut count = 0;

        // 映射修正案狀態到路由表 event_type
        let event_type = match new_status {
            "submitted" | "resubmitted" => Some("amendment_submitted"),
            "approved" | "admin_approved" => Some("amendment_approved"),
            "rejected" => Some("amendment_rejected"),
            _ => None,
        };

        // 角色驅動：從路由表取得收件者
        if let Some(evt) = event_type {
            let role_recipients = self.get_recipients_by_event(evt).await?;
            for (user_id, _email, _name, _channel) in &role_recipients {
                if *user_id == operator_id {
                    continue;
                }
                if let Err(e) = self
                    .create_notification(CreateNotificationRequest {
                        user_id: *user_id,
                        notification_type: NotificationType::ProtocolStatus,
                        title: title.clone(),
                        content: Some(content.clone()),
                        related_entity_type: Some("amendment".to_string()),
                        related_entity_id: Some(amendment_id),
                    })
                    .await
                {
                    tracing::warn!("建立通知失敗: {e}");
                }
                count += 1;
            }
        }

        // 下一關的處理人：獸醫審查、委員審查、召集人簽核
        let reviewers = match new_status {
            "vet_review" => self.get_amendment_vets(protocol_id).await?,
            "under_review" => self.get_amendment_reviewers_to_act(amendment_id).await?,
            "pending_chair" => self
                .get_users_by_role(ROLE_IACUC_CHAIR)
                .await?
                .into_iter()
                .map(|(id, _, _)| id)
                .collect(),
            _ => Vec::new(),
        };
        for user_id in reviewers.into_iter().filter(|id| *id != operator_id) {
            if let Err(e) = self
                .create_notification(CreateNotificationRequest {
                    user_id,
                    notification_type: NotificationType::ProtocolStatus,
                    title: title.clone(),
                    content: Some(content.clone()),
                    related_entity_type: Some("amendment".to_string()),
                    related_entity_id: Some(amendment_id),
                })
                .await
            {
                tracing::warn!("建立通知失敗: {e}");
            }
            count += 1;
        }

        // 判斷是否需要通知 PI/Coeditor（退回修正或最終決定）
        let needs_pi_notification = matches!(
            new_status,
            "revision_required" | "approved" | "admin_approved" | "rejected"
        );

        // 實體驅動：通知 PI/Coeditor
        if needs_pi_notification {
            let pi_coeditors = self.get_protocol_pi_and_sd(protocol_id).await?;
            for (user_id, _email, _display_name) in &pi_coeditors {
                if *user_id == operator_id {
                    continue;
                }
                if let Err(e) = self
                    .create_notification(CreateNotificationRequest {
                        user_id: *user_id,
                        notification_type: NotificationType::ProtocolStatus,
                        title: title.clone(),
                        content: Some(content.clone()),
                        related_entity_type: Some("amendment".to_string()),
                        related_entity_id: Some(amendment_id),
                    })
                    .await
                {
                    tracing::warn!("建立通知失敗: {e}");
                }
                count += 1;
            }
        }

        tracing::info!(
            "[Notification] 修正案 {} 狀態變更為 {}，通知已發送給 {} 人",
            amendment_title,
            new_status,
            count
        );
        Ok(count)
    }

    /// 審查該計畫的獸醫師；沒有指派（或已停用）時通知全部獸醫師。
    async fn get_amendment_vets(&self, protocol_id: Uuid) -> Result<Vec<Uuid>, AppError> {
        let assigned: Option<Uuid> = sqlx::query_scalar(
            "SELECT v.vet_id FROM vet_review_assignments v \
             JOIN users u ON u.id = v.vet_id AND u.is_active \
             WHERE v.protocol_id = $1",
        )
        .bind(protocol_id)
        .fetch_optional(&self.db)
        .await?;
        if let Some(vet) = assigned {
            return Ok(vec![vet]);
        }
        let vets = self.get_users_by_role(ROLE_VET).await?;
        Ok(vets.into_iter().map(|(id, _, _)| id).collect())
    }

    async fn get_amendment_reviewers_to_act(
        &self,
        amendment_id: Uuid,
    ) -> Result<Vec<Uuid>, AppError> {
        Ok(sqlx::query_scalar(
            "SELECT u.id FROM amendment_review_assignments a \
             JOIN users u ON u.id = a.reviewer_id AND u.is_active \
             WHERE a.amendment_id = $1 AND a.decision IS DISTINCT FROM 'APPROVE'",
        )
        .bind(amendment_id)
        .fetch_all(&self.db)
        .await?)
    }
}
