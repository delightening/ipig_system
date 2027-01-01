//! 動物轉讓、緊急給藥追認、安樂死的關卡待辦：各關卡的處理人與文案。
//!
//! 共用規則見 [`super::stages`]；每一關的收件人與對應的授權守衛同源。

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::error::AppError;
use crate::models::NotificationType;

use super::stage_rules::holders;
use super::stages::StageTodo;

type Tx<'a, 'b> = &'a mut Transaction<'b, Postgres>;

/// 動物轉讓。各關權限見 `handlers/animal/transfer.rs`。
///
/// 動物在簽核期間已離場時不發待辦：轉讓已無法完成，動物頁也不再顯示轉讓分頁。
pub(super) async fn transfer_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT t.status::text, a.ear_tag FROM animal_transfers t \
         JOIN animals a ON a.id = t.animal_id AND a.deleted_at IS NULL AND a.status = 'completed' \
         WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, ear_tag)) = row else {
        return Ok(None);
    };
    let (recipients, action) = match status.as_str() {
        "pending" => (holders(pool, "animal.vet.recommend").await?, "待獸醫評估"),
        "vet_evaluated" => (
            holders(pool, "animal.transfer.manage").await?,
            "待指定轉入計畫",
        ),
        "plan_assigned" => (transfer_signers(tx, id).await?, "待計畫主持人同意"),
        "pi_approved" => (holders(pool, "animal.transfer.manage").await?, "待完成轉讓"),
        _ => return Ok(None),
    };
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 動物轉讓{action} - 耳號 {ear_tag}"),
        content: Some(format!("耳號 {ear_tag} 的轉讓申請{action}。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 還沒同意的各方：轉出、轉入計畫的 PI 與生效中的代理人；發起人不得自行同意
/// （`AnimalTransferService::approve_transfer`）。
async fn transfer_signers(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT u.id FROM animal_transfers t \
         JOIN protocols p \
           ON (p.iacuc_no = t.from_iacuc_no AND t.from_pi_approved_at IS NULL) \
           OR (p.iacuc_no = t.to_iacuc_no AND t.transfer_type <> 'external' \
               AND t.to_pi_approved_at IS NULL) \
         JOIN users u ON u.is_active AND u.deleted_at IS NULL AND ( \
             u.id = p.pi_user_id \
             OR EXISTS (SELECT 1 FROM protocol_pi_delegates d \
                        WHERE d.protocol_id = p.id AND d.delegate_user_id = u.id \
                          AND d.revoked_at IS NULL \
                          AND (d.expires_at IS NULL OR d.expires_at > now()))) \
         WHERE t.id = $1 AND u.id <> t.initiated_by",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 緊急給藥待獸醫追認。登錄者不得追認自己的紀錄，已簽章鎖定的紀錄不能再追認
/// （`AnimalObservationService::review_emergency`）。
pub(super) async fn emergency_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(Option<Uuid>, String)> = sqlx::query_as(
        "SELECT o.created_by, a.ear_tag FROM animal_observations o \
         JOIN animals a ON a.id = o.animal_id AND a.deleted_at IS NULL \
         WHERE o.id = $1 AND o.deleted_at IS NULL AND NOT o.is_locked \
           AND o.emergency_status = 'pending_review'",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((recorder, ear_tag)) = row else {
        return Ok(None);
    };
    let mut recipients = holders(pool, "animal.vet.recommend").await?;
    recipients.retain(|uid| Some(*uid) != recorder);
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 緊急給藥待追認 - 耳號 {ear_tag}"),
        content: Some(format!("耳號 {ear_tag} 的緊急給藥紀錄待獸醫追認或退回。")),
        notification_type: NotificationType::VetRecommendation,
    }))
}

/// 安樂死單。判準同 `services/euthanasia.rs::order_actions`，不含「可撤回」：
/// 那是開單獸醫的選項，不是輪到他處理。動物已離場的單無法執行，不發待辦。
pub(super) async fn euthanasia_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String, bool)> = sqlx::query_as(
        "SELECT eo.status::text, a.ear_tag, \
                a.status IN ('euthanized', 'sudden_death', 'transferred') \
         FROM euthanasia_orders eo JOIN animals a ON a.id = eo.animal_id WHERE eo.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, ear_tag, animal_left)) = row else {
        return Ok(None);
    };
    let (recipients, action) = match status.as_str() {
        "pending_pi" => (euthanasia_responders(tx, id).await?, "待計畫主持人回覆"),
        "chair_arbitration" | "appealed" => {
            (euthanasia_arbiters(pool, tx, id).await?, "暫緩申請待裁決")
        }
        "approved" if !animal_left => (holders(pool, "animal.euthanasia.execute").await?, "待執行"),
        _ => return Ok(None),
    };
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 安樂死單{action} - 耳號 {ear_tag}"),
        content: Some(format!("耳號 {ear_tag} 的安樂死單{action}。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 單據 PI 與生效中的代理人（`EuthanasiaService::lock_order_for_pi`）。
async fn euthanasia_responders(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM euthanasia_orders eo JOIN animals a ON a.id = eo.animal_id \
         JOIN users u ON u.is_active AND u.deleted_at IS NULL AND ( \
             u.id = eo.pi_user_id \
             OR EXISTS (SELECT 1 FROM protocol_pi_delegates d \
                        JOIN protocols pr ON pr.id = d.protocol_id \
                        WHERE pr.iacuc_no = a.iacuc_no AND d.delegate_user_id = u.id \
                          AND d.revoked_at IS NULL \
                          AND (d.expires_at IS NULL OR d.expires_at > now()))) \
         WHERE eo.id = $1",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 持仲裁權、且是這筆暫緩申請指定的裁決者；尚未指定時所有持仲裁權者都可裁決。
async fn euthanasia_arbiters(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Vec<Uuid>, AppError> {
    let appeal: Option<Option<Uuid>> = sqlx::query_scalar(
        "SELECT chair_user_id FROM euthanasia_appeals \
         WHERE order_id = $1 AND chair_decision IS NULL ORDER BY created_at DESC LIMIT 1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(chair) = appeal else {
        return Ok(Vec::new());
    };
    let mut recipients = holders(pool, "animal.euthanasia.arbitrate").await?;
    recipients.retain(|uid| chair.is_none_or(|chair| chair == *uid));
    Ok(recipients)
}
