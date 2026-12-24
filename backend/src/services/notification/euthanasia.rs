// 安樂死相關通知

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use crate::{
    error::AppError,
    models::{CreateNotificationRequest, NotificationType},
};

use super::NotificationService;

impl NotificationService {
    /// 通知 PI 有新的安樂死單據
    pub async fn notify_euthanasia_order(
        &self,
        order_id: Uuid,
        ear_tag: &str,
        iacuc_no: Option<&str>,
        reason: &str,
        pi_user_id: Uuid,
    ) -> Result<(), AppError> {
        let title = format!("[緊急] 動物 #{} 安樂死執行通知", ear_tag);
        let content = format!(
            "獸醫已開立安樂死單。\n\n耳號：{}\nIACUC No.：{}\n原因：{}\n\n執行時間：系統將於 24 小時後自動解鎖執行權限。\n\n請登入系統選擇「同意執行」或「申請暫緩」。",
            ear_tag,
            iacuc_no.unwrap_or("-"),
            reason
        );

        self.create_notification(CreateNotificationRequest {
            user_id: pi_user_id,
            notification_type: NotificationType::SystemAlert,
            title,
            content: Some(content),
            related_entity_type: Some("euthanasia_order".to_string()),
            related_entity_id: Some(order_id),
        })
        .await?;

        Ok(())
    }

    /// 通知獸醫：PI 已同意執行安樂死
    pub async fn notify_euthanasia_approved(
        &self,
        order_id: Uuid,
        vet_user_id: Uuid,
    ) -> Result<(), AppError> {
        let title = "[已核准] PI 已同意執行安樂死".to_string();
        let content = "PI 已同意執行安樂死。您現在可以進行安樂死操作。".to_string();

        self.create_notification(CreateNotificationRequest {
            user_id: vet_user_id,
            notification_type: NotificationType::SystemAlert,
            title,
            content: Some(content),
            related_entity_type: Some("euthanasia_order".to_string()),
            related_entity_id: Some(order_id),
        })
        .await?;

        Ok(())
    }

    /// 通知 CHAIR：有新的安樂死暫緩申請需要仲裁
    ///
    /// 關聯實體掛在**單據**上（不是暫緩申請）：前端通知的落點要從這個 id 找回動物，
    /// 而能查的端點是 `GET /euthanasia/orders/{id}`。
    pub async fn notify_euthanasia_appeal(
        &self,
        order_id: Uuid,
        chair_user_id: Uuid,
        appeal_reason: &str,
    ) -> Result<(), AppError> {
        let title = "[仲裁請求] 安樂死暫緩申請".to_string();
        let content = format!(
            "PI 已申請暫緩安樂死執行，請進行仲裁。\n\n暫緩理由：{}\n\n請於 24 小時內做出裁決，否則系統將自動核准執行安樂死。",
            appeal_reason
        );

        self.create_notification(CreateNotificationRequest {
            user_id: chair_user_id,
            notification_type: NotificationType::SystemAlert,
            title,
            content: Some(content),
            related_entity_type: Some("euthanasia_order".to_string()),
            related_entity_id: Some(order_id),
        })
        .await?;

        tracing::info!(
            "[Euthanasia Appeal] Notification sent to CHAIR for order {}",
            order_id
        );

        Ok(())
    }

    /// 通知系統管理員：有暫緩申請找不到裁決者。
    ///
    /// 申請暫緩當下沒有任何在職的 IACUC_CHAIR。這張單不會逾時自動放行，
    /// 要等有人持仲裁權接手裁決，所以必須有人知道它卡住了。
    pub async fn notify_euthanasia_appeal_unassigned(
        &self,
        order_id: Uuid,
    ) -> Result<(), AppError> {
        let title = "[需處理] 安樂死暫緩申請沒有裁決者".to_string();
        let content = "PI 已申請暫緩安樂死，但系統找不到在職的 IACUC 主席，這筆申請目前沒有人可以裁決。\n\n\
                       請確認 IACUC_CHAIR 角色的指派。指派完成後，持仲裁權的使用者可在該動物的頁面接手裁決。\n\n\
                       在有人裁決之前，這張安樂死單不會自動核准，也不能執行。"
            .to_string();

        for (admin_id, _email, _name) in self.get_admin_users().await? {
            self.create_notification(CreateNotificationRequest {
                user_id: admin_id,
                notification_type: NotificationType::SystemAlert,
                title: title.clone(),
                content: Some(content.clone()),
                related_entity_type: Some("euthanasia_order".to_string()),
                related_entity_id: Some(order_id),
            })
            .await?;
        }

        tracing::warn!(
            "[Euthanasia Appeal] No active IACUC_CHAIR; admins notified for order {}",
            order_id
        );

        Ok(())
    }

    /// 通知 PI：開單獸醫已撤回安樂死單
    pub async fn notify_euthanasia_withdrawn(
        &self,
        order_id: Uuid,
        pi_user_id: Uuid,
    ) -> Result<(), AppError> {
        let title = "[已撤回] 獸醫已撤回安樂死單".to_string();
        let content = "開單獸醫已撤回這張安樂死單，您不需要再回應。".to_string();

        self.create_notification(CreateNotificationRequest {
            user_id: pi_user_id,
            notification_type: NotificationType::SystemAlert,
            title,
            content: Some(content),
            related_entity_type: Some("euthanasia_order".to_string()),
            related_entity_id: Some(order_id),
        })
        .await?;

        Ok(())
    }

    /// 通知獸醫：因超時自動核准執行權限
    pub async fn notify_euthanasia_timeout_approved(
        &self,
        order_id: Uuid,
        vet_user_id: Uuid,
    ) -> Result<(), AppError> {
        let mut tx = self.db.begin().await?;
        Self::notify_euthanasia_timeout_approved_tx(&mut tx, order_id, vet_user_id).await?;
        tx.commit().await?;
        Ok(())
    }

    /// R30-3b: tx 版 — caller 已開 tx 時用，可與業務 mutation + audit + outbox 排隊
    /// 包進同一個 transaction（all-or-nothing）。詳見 `docs/dev/notification-and-outbox.md`。
    pub async fn notify_euthanasia_timeout_approved_tx(
        tx: &mut Transaction<'_, Postgres>,
        order_id: Uuid,
        vet_user_id: Uuid,
    ) -> Result<(), AppError> {
        let title = "[超時核准] 安樂死執行權限已解鎖".to_string();
        let content =
            "因 PI/CHAIR 超時未回應，系統已自動解鎖安樂死執行權限。您現在可以進行安樂死操作。"
                .to_string();

        Self::create_notification_tx(
            tx,
            CreateNotificationRequest {
                user_id: vet_user_id,
                notification_type: NotificationType::SystemAlert,
                title,
                content: Some(content),
                related_entity_type: Some("euthanasia_order".to_string()),
                related_entity_id: Some(order_id),
            },
        )
        .await?;

        tracing::warn!(
            "[Euthanasia Timeout] Order {} auto-approved due to timeout (in-app notification queued in tx)",
            order_id
        );

        Ok(())
    }
}
