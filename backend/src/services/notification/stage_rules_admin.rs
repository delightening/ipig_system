//! 訓練核對、PI 開通信、管制文件與變更管制的關卡待辦：處理人與文案。
//!
//! 共用規則見 [`super::stages`]；每一關的收件人與對應的授權守衛同源。

use std::collections::HashSet;

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::constants::{ROLE_ADMIN_LEGACY, ROLE_DIRECTOR, ROLE_SYSTEM_ADMIN};
use crate::error::AppError;
use crate::models::NotificationType;
use crate::repositories::pending_owner as candidates;

use super::stage_rules::{holders, with_any_role};
use super::stages::StageTodo;

type Tx<'a, 'b> = &'a mut Transaction<'b, Postgres>;

/// 訓練紀錄待主管核對。
///
/// 有權核對的是部門主管、負責人與管理員（`TrainingService::can_verify_for`），
/// 待辦只發給最直接的一層，避免每筆紀錄都讓所有主管各收到一則：
/// 先找部門主管，沒有才找負責人，再沒有才找管理員。
pub(super) async fn training_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(Uuid, String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT tr.user_id, COALESCE(u.display_name, u.email), tr.course_name, m.id \
         FROM training_records tr JOIN users u ON u.id = tr.user_id \
         LEFT JOIN departments d ON d.id = u.department_id \
         LEFT JOIN users m ON m.id = d.manager_id AND m.is_active AND m.deleted_at IS NULL \
         WHERE tr.id = $1 AND tr.verified_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((trainee_id, trainee, course, manager)) = row else {
        return Ok(None);
    };
    Ok(Some(StageTodo {
        recipients: training_verifiers(pool, trainee_id, manager).await?,
        title: format!("[iPig] 訓練紀錄待核對 - {trainee}"),
        content: Some(format!("{trainee} 的訓練紀錄「{course}」待您核對。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 當事人不得核對自己；打不開訓練紀錄頁的主管也不列入（`App.tsx` 的 `/hr/training-records`）。
async fn training_verifiers(
    pool: &PgPool,
    trainee_id: Uuid,
    manager: Option<Uuid>,
) -> Result<Vec<Uuid>, AppError> {
    let can_open: HashSet<Uuid> = candidates::list_users_with_any_permission(
        pool,
        &["training.view", "training.manage", "training.manage_own"],
    )
    .await?
    .into_iter()
    .map(|(uid, _)| uid)
    .collect();
    let eligible = |users: Vec<Uuid>| -> Vec<Uuid> {
        users
            .into_iter()
            .filter(|uid| *uid != trainee_id && can_open.contains(uid))
            .collect()
    };

    let managers = eligible(manager.into_iter().collect());
    if !managers.is_empty() {
        return Ok(managers);
    }
    let directors = eligible(with_any_role(pool, &[ROLE_DIRECTOR]).await?);
    if !directors.is_empty() {
        return Ok(directors);
    }
    Ok(eligible(
        with_any_role(pool, &[ROLE_SYSTEM_ADMIN, ROLE_ADMIN_LEGACY]).await?,
    ))
}

/// PI 開通信待核准寄出。判準：`aup.pi_invite.approve`、`pending`、PI 帳號仍有效
/// （`ProtocolService::approve_send_pi_invite`）。
pub(super) async fn pi_invite_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT COALESCE(p.iacuc_no, p.protocol_no), COALESCE(u.display_name, u.email) \
         FROM pi_account_invites i \
         JOIN protocols p ON p.id = i.protocol_id \
         JOIN users u ON u.id = i.pi_user_id AND u.is_active AND u.deleted_at IS NULL \
         WHERE i.id = $1 AND i.status = 'pending'",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((no, pi)) = row else {
        return Ok(None);
    };
    Ok(Some(StageTodo {
        recipients: holders(pool, "aup.pi_invite.approve").await?,
        title: format!("[iPig] 主持人帳號開通信待核准 - {no}"),
        content: Some(format!("計畫 {no} 主持人 {pi} 的帳號開通信待您核准寄出。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 管制文件待核准發行。判準：`dms.document.approve`、`under_review`、
/// 核准人不得為撰寫者（`ControlledDocumentService::approve`）。
pub(super) async fn controlled_document_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String, Option<Uuid>)> = sqlx::query_as(
        "SELECT doc_number, title, owner_id FROM controlled_documents \
         WHERE id = $1 AND status = 'under_review'",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((number, title, owner)) = row else {
        return Ok(None);
    };
    let mut recipients = holders(pool, "dms.document.approve").await?;
    recipients.retain(|uid| Some(*uid) != owner);
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 管制文件待核准 - {number}"),
        content: Some(format!("管制文件 {number}「{title}」待您核准。")),
        notification_type: NotificationType::SystemAlert,
    }))
}

/// 變更管制待核准。判準：`change.request.approve`、`submitted` 或 `under_review`、
/// 核准人不得為申請人（`GlpComplianceService::approve_change_request`）。
pub(super) async fn change_request_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String, Uuid)> = sqlx::query_as(
        "SELECT change_number, title, requested_by FROM change_requests \
         WHERE id = $1 AND status IN ('submitted', 'under_review')",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((number, title, requester)) = row else {
        return Ok(None);
    };
    let mut recipients = holders(pool, "change.request.approve").await?;
    recipients.retain(|uid| *uid != requester);
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 變更管制待核准 - {number}"),
        content: Some(format!("變更管制 {number}「{title}」待您核准。")),
        notification_type: NotificationType::SystemAlert,
    }))
}
