//! 單據、加班、計畫與變更申請的關卡待辦：各關卡的處理人與文案。
//!
//! 共用規則見 [`super::stages`]。本檔每一條「誰要處理」都註明對應的授權守衛，
//! 改守衛時要一起改，否則會有人收到點下去卻被拒絕的待辦。

use chrono::NaiveDate;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::constants::{ROLE_ADMIN_LEGACY, ROLE_ADMIN_STAFF, ROLE_IACUC_CHAIR, ROLE_SYSTEM_ADMIN};
use crate::error::AppError;
use crate::models::{DocType, NotificationType, BREEDING_PROTOCOL_NO};
use crate::repositories::pending_owner as candidates;
use crate::services::pending_owner::document as document_rules;
use crate::services::HrService;
use crate::time::today_taiwan_naive;

use super::stages::StageTodo;

type Tx<'a, 'b> = &'a mut Transaction<'b, Postgres>;

/// 送審、退補與狀態推進的權限（`handlers/protocol/crud.rs`、`handlers/amendment.rs`）。
const CHANGE_STATUS: &str = "aup.protocol.change_status";

pub(super) async fn holders(pool: &PgPool, permission: &str) -> Result<Vec<Uuid>, AppError> {
    let users = candidates::list_users_with_permission(pool, permission).await?;
    Ok(users.into_iter().map(|(id, _)| id).collect())
}

pub(super) async fn with_any_role(pool: &PgPool, roles: &[&str]) -> Result<Vec<Uuid>, AppError> {
    let roles: Vec<String> = roles.iter().map(|r| (*r).to_string()).collect();
    let users = candidates::list_users_with_any_role(pool, &roles).await?;
    Ok(users.into_iter().map(|(id, _)| id).collect())
}

/// 單據三關（倉管核准、終審、沖銷核准）。判準與「卡在誰」共用 `pending_owner::document`。
pub(super) async fn document_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let Some(stage) = document_rules::stage_recipients_for_document(pool, tx, id).await? else {
        return Ok(None);
    };
    let (doc_no, creator): (String, String) = sqlx::query_as(
        "SELECT d.doc_no, COALESCE(u.display_name, u.email) \
         FROM documents d JOIN users u ON u.id = d.created_by WHERE d.id = $1",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    let doc_type = document_type_label(stage.doc_type);
    let action = stage.action;
    Ok(Some(StageTodo {
        recipients: stage.recipients,
        title: format!("[iPig] {doc_type}{action} - {doc_no}"),
        content: Some(format!(
            "{doc_type} {doc_no}（建立者：{creator}）{action}，請您處理。"
        )),
        notification_type: NotificationType::DocumentApproval,
    }))
}

fn document_type_label(doc_type: DocType) -> &'static str {
    match doc_type {
        DocType::PO => "採購單",
        DocType::GRN => "採購入庫單",
        DocType::PR => "採購退貨單",
        DocType::SO => "銷貨單",
        DocType::TR => "調撥單",
        DocType::STK => "盤點單",
        DocType::ADJ => "調整單",
        DocType::REV => "沖銷單",
    }
}

/// 加班兩關。終審名單與 `approve_overtime` 的守衛同源
/// （`HrService::current_overtime_stage_approvers`）；行政關見 `can_review_staff_stage`。
pub(super) async fn overtime_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, Uuid, String, chrono::NaiveDate)> = sqlx::query_as(
        "SELECT o.status, o.user_id, COALESCE(u.display_name, u.email), o.overtime_date \
         FROM overtime_records o JOIN users u ON u.id = o.user_id WHERE o.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, applicant_id, applicant, date)) = row else {
        return Ok(None);
    };
    let mut recipients = match status.as_str() {
        "pending_admin" => HrService::current_overtime_stage_approvers(pool, id).await?,
        "pending_admin_staff" => {
            with_any_role(
                pool,
                &[ROLE_ADMIN_STAFF, ROLE_SYSTEM_ADMIN, ROLE_ADMIN_LEGACY],
            )
            .await?
        }
        _ => return Ok(None),
    };
    recipients.retain(|uid| *uid != applicant_id);
    Ok(Some(StageTodo {
        recipients,
        title: format!("[iPig] 加班申請待審核 - {applicant} {date}"),
        content: Some(format!("{applicant} {date} 的加班申請待您審核。")),
        notification_type: NotificationType::OvertimeApproval,
    }))
}

/// 計畫審查。行政關、所有指派的人都已處理完，以及找不到可處理的指派對象時，
/// 都由可推進狀態的人（執行秘書等）處理。核准後過了結束日還沒結案，由負責人（SD）處理。
pub(super) async fn protocol_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT status::text, COALESCE(iacuc_no, protocol_no), title FROM protocols WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, no, title)) = row else {
        return Ok(None);
    };
    let (assignees, action) = match status.as_str() {
        "SUBMITTED" => (vec![], "待行政受理"),
        "PRE_REVIEW" => (vec![], "待行政預審"),
        "RESUBMITTED" => (vec![], "已重送，待行政處理"),
        "VET_REVIEW" => match protocol_vet_to_act(tx, id).await? {
            vets if vets.is_empty() => (vets, "獸醫審查已完成，待行政處理"),
            vets => (vets, "待獸醫審查"),
        },
        "UNDER_REVIEW" => match protocol_reviewers_to_act(tx, id).await? {
            reviewers if reviewers.is_empty() => (reviewers, "委員意見已齊，待行政處理"),
            reviewers => (reviewers, "待委員審查"),
        },
        "REVISION_REQUIRED" | "PRE_REVIEW_REVISION_REQUIRED" | "VET_REVISION_REQUIRED" => {
            return Ok(Some(review_todo(
                protocol_submitters(tx, id).await?,
                "計畫",
                "需補件後重送",
                &no,
                &title,
            )));
        }
        "APPROVED" | "APPROVED_WITH_CONDITIONS" => {
            return overdue_protocol_todo(tx, id, &no, &title).await;
        }
        _ => return Ok(None),
    };
    let recipients = if assignees.is_empty() {
        holders(pool, CHANGE_STATUS).await?
    } else {
        assignees
    };
    Ok(Some(review_todo(recipients, "計畫", action, &no, &title)))
}

/// 已核准的計畫過了結束日：請 SD 結案，或補延期資料。飼養計畫不會結案，不列。
///
/// 標題帶結束日，延期後又過期時會換成新的一則。
async fn overdue_protocol_todo(
    tx: Tx<'_, '_>,
    id: Uuid,
    no: &str,
    title: &str,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(Uuid, NaiveDate)> = sqlx::query_as(
        "SELECT u.id, p.end_date FROM protocols p \
         JOIN users u ON u.id = p.study_director_user_id \
         WHERE p.id = $1 AND p.end_date < $2 AND p.protocol_no <> $3 \
           AND u.is_active AND u.deleted_at IS NULL",
    )
    .bind(id)
    .bind(today_taiwan_naive())
    .bind(BREEDING_PROTOCOL_NO)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|(sd, end_date)| StageTodo {
        recipients: vec![sd],
        title: format!("[iPig] 計畫 {end_date} 已到期，請結案或補延期資料 - {no}"),
        content: Some(format!(
            "計畫 {no}「{title}」已於 {end_date} 到期。\
             試驗已完成：請補齊動物與試驗紀錄，再辦理結案。\
             需要延期：請把與委託人的往來信件存成 PDF，上傳到計畫的「附件」，\
             並請計畫主持人或代理人送出變更申請。結案或結束日更新後，這則待辦會自動消失。"
        )),
        notification_type: NotificationType::ProtocolStatus,
    }))
}

/// 計畫更新提醒：由計畫目前的 SD 處理（判準同 `ProtocolService::complete_followup`）。
///
/// 標題帶項數與最近的期限，完成、新增或逾期時會換成新的一則，內容才會跟著更新。計畫結案後不再提醒。
pub(super) async fn followup_stage(
    tx: Tx<'_, '_>,
    protocol_id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT u.id, COALESCE(p.iacuc_no, p.protocol_no) FROM protocols p \
         JOIN users u ON u.id = p.study_director_user_id \
         WHERE p.id = $1 AND p.status::text IN ('APPROVED', 'APPROVED_WITH_CONDITIONS') \
           AND u.is_active AND u.deleted_at IS NULL",
    )
    .bind(protocol_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((sd, no)) = row else {
        return Ok(None);
    };
    let items: Vec<(String, chrono::NaiveDate)> = sqlx::query_as(
        "SELECT content, due_on FROM protocol_followups \
         WHERE protocol_id = $1 AND completed_at IS NULL ORDER BY due_on, created_at, id",
    )
    .bind(protocol_id)
    .fetch_all(&mut **tx)
    .await?;
    let Some((_, first_due)) = items.first() else {
        return Ok(None);
    };
    let due = if *first_due < crate::time::today_taiwan_naive() {
        format!("已逾期，期限 {first_due}")
    } else {
        format!("期限 {first_due}")
    };
    // 各項的期限看計畫頁：標題沒變時內文不會更新，寫在這裡會過時
    let lines: Vec<&str> = items.iter().map(|(content, _)| content.as_str()).collect();
    Ok(Some(StageTodo {
        recipients: vec![sd],
        title: format!("[iPig] 計畫有 {} 項資料待更新（{due}） - {no}", items.len()),
        content: Some(format!(
            "{}\n處理完請到計畫頁按「已更新」。",
            lines.join("\n")
        )),
        notification_type: NotificationType::ProtocolStatus,
    }))
}

fn review_todo(
    recipients: Vec<Uuid>,
    subject: &str,
    action: &str,
    no: &str,
    title: &str,
) -> StageTodo {
    StageTodo {
        recipients,
        title: format!("[iPig] {subject}{action} - {no}"),
        content: Some(format!("{subject} {no}「{title}」{action}。")),
        notification_type: NotificationType::ProtocolStatus,
    }
}

/// 被指派、在職、尚未完成審查表的獸醫。
async fn protocol_vet_to_act(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM vet_review_assignments a JOIN users u ON u.id = a.vet_id \
         WHERE a.protocol_id = $1 AND a.completed_at IS NULL \
           AND u.is_active AND u.deleted_at IS NULL",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 還沒發表意見的正式委員。「已發表」的判準同核准前的檢查
/// （`protocol/status_checks.rs::ensure_reviewed_and_signed_tx`）。
async fn protocol_reviewers_to_act(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM review_assignments a JOIN users u ON u.id = a.reviewer_id \
         WHERE a.protocol_id = $1 AND a.is_primary_reviewer \
           AND u.is_active AND u.deleted_at IS NULL \
           AND NOT EXISTS ( \
               SELECT 1 FROM review_comments c \
               WHERE c.reviewer_id = a.reviewer_id AND c.parent_comment_id IS NULL \
                 AND (c.protocol_id = $1 OR c.protocol_version_id IN \
                      (SELECT id FROM protocol_versions WHERE protocol_id = $1)))",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 可以重送計畫的人：PI 與 SD（`handlers/protocol/crud.rs` 的送審守衛）。
async fn protocol_submitters(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM users u \
         WHERE u.is_active AND u.deleted_at IS NULL AND ( \
             EXISTS (SELECT 1 FROM protocols p WHERE p.id = $1 \
                     AND u.id IN (p.pi_user_id, p.study_director_user_id)) \
             OR EXISTS (SELECT 1 FROM user_protocols up WHERE up.protocol_id = $1 \
                        AND up.user_id = u.id AND up.role_in_protocol = 'PI'))",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 變更申請審查。各關權限見 `handlers/amendment.rs` 對應的處理函式；
/// 補登的歷史變更不走審查。
pub(super) async fn amendment_stage(
    pool: &PgPool,
    tx: Tx<'_, '_>,
    id: Uuid,
) -> Result<Option<StageTodo>, AppError> {
    let row: Option<(String, String, String, Uuid)> = sqlx::query_as(
        "SELECT status::text, amendment_no, title, protocol_id \
         FROM amendments WHERE id = $1 AND NOT is_historical",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((status, no, title, protocol_id)) = row else {
        return Ok(None);
    };
    let (recipients, action) = match status.as_str() {
        "SUBMITTED" | "RESUBMITTED" => (holders(pool, "aup.amendment.classify").await?, "待分類"),
        "VET_REVIEW" => (
            holders(pool, "aup.protocol.vet_review").await?,
            "待獸醫審查",
        ),
        "CLASSIFIED" => (holders(pool, CHANGE_STATUS).await?, "待送委員審查"),
        "PENDING_CHAIR" => (
            with_any_role(pool, &[ROLE_IACUC_CHAIR]).await?,
            "待召集人簽核",
        ),
        "UNDER_REVIEW" => match amendment_reviewers_to_act(tx, id).await? {
            reviewers if reviewers.is_empty() => (
                holders(pool, CHANGE_STATUS).await?,
                "沒有可決定的委員，待行政處理",
            ),
            reviewers => (reviewers, "待委員審查"),
        },
        "REVISION_REQUIRED" => (amendment_submitters(tx, protocol_id).await?, "需補件後重送"),
        _ => return Ok(None),
    };
    Ok(Some(review_todo(
        recipients,
        "變更申請",
        action,
        &no,
        &title,
    )))
}

async fn amendment_reviewers_to_act(tx: Tx<'_, '_>, id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM amendment_review_assignments a JOIN users u ON u.id = a.reviewer_id \
         WHERE a.amendment_id = $1 AND a.decision IS NULL \
           AND u.is_active AND u.deleted_at IS NULL",
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?)
}

/// 可以送出變更申請的人：計畫 PI（`access::is_protocol_pi`）與有效的 PI 代理人。
async fn amendment_submitters(tx: Tx<'_, '_>, protocol_id: Uuid) -> Result<Vec<Uuid>, AppError> {
    Ok(sqlx::query_scalar(
        "SELECT u.id FROM users u \
         WHERE u.is_active AND u.deleted_at IS NULL AND ( \
             EXISTS (SELECT 1 FROM protocols p WHERE p.id = $1 AND p.pi_user_id = u.id) \
             OR EXISTS (SELECT 1 FROM user_protocols up WHERE up.protocol_id = $1 \
                        AND up.user_id = u.id AND up.role_in_protocol = 'PI') \
             OR EXISTS (SELECT 1 FROM protocol_pi_delegates d WHERE d.protocol_id = $1 \
                        AND d.delegate_user_id = u.id AND d.revoked_at IS NULL \
                        AND (d.expires_at IS NULL OR d.expires_at > now())))",
    )
    .bind(protocol_id)
    .fetch_all(&mut **tx)
    .await?)
}
