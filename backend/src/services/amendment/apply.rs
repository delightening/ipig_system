//! 把已核准的變更申請套用到計畫書。
//!
//! 變更申請只以文字描述前後差異，系統無法自動改寫計畫書；由執行秘書對照著修改，
//! 存成一個新的計畫書版本，並記下來源變更申請。套用過才能標記為生效
//! （使用者 2026-12-24 裁定）。

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, Amendment, AmendmentStatus, ApplyAmendmentRequest, Protocol,
        ProtocolActivityType, ProtocolStatus, ProtocolVersion,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        protocol::glp_flag_in_content,
        refresh_stage_todos, AuditService, ProtocolService, StageEntity,
    },
    AppError, Result,
};

use super::{
    workflow::{ensure_live_amendment, select_amendment_for_update_tx},
    AmendmentService,
};

impl AmendmentService {
    /// 套用變更：更新計畫書內容、存成新版本、寫時間軸與稽核（同一交易）。
    ///
    /// 標記生效前可以重複套用，用來更正抄寫錯誤；每次都留下一個版本。
    pub async fn apply_to_protocol(
        pool: &PgPool,
        actor: &ActorContext,
        amendment_id: Uuid,
        req: &ApplyAmendmentRequest,
    ) -> Result<ProtocolVersion> {
        let applied_by = actor.require_user()?.id;
        let mut tx = pool.begin().await?;

        let amendment = select_amendment_for_update_tx(&mut tx, amendment_id).await?;
        ensure_live_amendment(&amendment)?;
        if !matches!(
            amendment.status,
            AmendmentStatus::Approved | AmendmentStatus::AdminApproved
        ) {
            return Err(AppError::BusinessRule(format!(
                "只有已核准、尚未生效的變更申請可以套用（目前：{}）",
                amendment.status.display_name()
            )));
        }

        let before: Protocol = sqlx::query_as("SELECT * FROM protocols WHERE id = $1 FOR UPDATE")
            .bind(amendment.protocol_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("計畫不存在".into()))?;
        validate_apply(&before, req)?;

        let updated = update_protocol_content_tx(&mut tx, before.id, req).await?;
        let version =
            insert_applied_version_tx(&mut tx, &updated, amendment_id, applied_by).await?;
        record_applied_tx(
            &mut tx,
            actor,
            &amendment,
            (&before, &updated),
            &version,
            req,
        )
        .await?;

        tx.commit().await?;
        // 結束日可能改了，逾期待辦要跟著更新
        refresh_stage_todos(pool, StageEntity::Protocol(before.id)).await;
        Ok(version)
    }
}

/// 變更尚未套用到計畫書時拒絕（標記生效前呼叫）。
pub(super) async fn ensure_applied_tx(
    tx: &mut Transaction<'_, Postgres>,
    amendment_id: Uuid,
) -> Result<()> {
    let applied: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM protocol_versions WHERE amendment_id = $1)",
    )
    .bind(amendment_id)
    .fetch_one(&mut **tx)
    .await?;
    if !applied {
        return Err(AppError::BusinessRule(
            "這筆變更還沒套用到計畫書，請執行秘書先套用，再標記為生效".into(),
        ));
    }
    Ok(())
}

fn validate_apply(before: &Protocol, req: &ApplyAmendmentRequest) -> Result<()> {
    let editable = matches!(
        before.status,
        ProtocolStatus::Approved
            | ProtocolStatus::ApprovedWithConditions
            | ProtocolStatus::Suspended
    );
    if !editable {
        return Err(AppError::BusinessRule(format!(
            "計畫目前為「{}」，不可套用變更",
            before.status.display_name()
        )));
    }
    if before.import_pending {
        return Err(AppError::BusinessRule(
            "計畫仍在補登中，請先完成補登再套用變更".into(),
        ));
    }
    if !req.working_content.is_object() {
        return Err(AppError::Validation("計畫書內容格式不正確".into()));
    }
    // GLP 屬性建立後固定（與 ProtocolService::update 同一規則）；拿掉旗標也視為變更。
    if glp_flag_in_content(Some(&req.working_content)).unwrap_or(false) != before.is_glp {
        return Err(AppError::BusinessRule(
            "計畫的 GLP 屬性建立後不可變更".into(),
        ));
    }
    let start = req.start_date.or(before.start_date);
    let end = req.end_date.or(before.end_date);
    if matches!((start, end), (Some(s), Some(e)) if e < s) {
        return Err(AppError::Validation("計畫結束日不可早於起始日".into()));
    }

    let unchanged = before.working_content.as_ref() == Some(&req.working_content)
        && req.title.as_ref().is_none_or(|t| *t == before.title)
        && start == before.start_date
        && end == before.end_date;
    let has_remark = req.remark.as_deref().is_some_and(|r| !r.trim().is_empty());
    if unchanged && !has_remark {
        return Err(AppError::BusinessRule(
            "計畫書內容沒有變動；若這筆變更不影響計畫書，請填寫套用說明".into(),
        ));
    }
    Ok(())
}

async fn update_protocol_content_tx(
    tx: &mut Transaction<'_, Postgres>,
    protocol_id: Uuid,
    req: &ApplyAmendmentRequest,
) -> Result<Protocol> {
    sqlx::query_as(
        r#"UPDATE protocols SET
               title = COALESCE($2, title),
               working_content = $3,
               start_date = COALESCE($4, start_date),
               end_date = COALESCE($5, end_date),
               version = version + 1,
               updated_at = NOW()
           WHERE id = $1 AND version = $6
           RETURNING *"#,
    )
    .bind(protocol_id)
    .bind(&req.title)
    .bind(&req.working_content)
    .bind(req.start_date)
    .bind(req.end_date)
    .bind(req.version)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(|| AppError::Conflict("計畫書已被其他人修改，請重新載入後再套用".into()))
}

async fn insert_applied_version_tx(
    tx: &mut Transaction<'_, Postgres>,
    protocol: &Protocol,
    amendment_id: Uuid,
    applied_by: Uuid,
) -> Result<ProtocolVersion> {
    let version_no = ProtocolService::get_next_version_no_tx(tx, protocol.id).await?;
    let version = sqlx::query_as(
        r#"INSERT INTO protocol_versions
               (id, protocol_id, version_no, content_snapshot, submitted_at, submitted_by, amendment_id)
           VALUES ($1, $2, $3, $4, NOW(), $5, $6)
           RETURNING *"#,
    )
    .bind(Uuid::new_v4())
    .bind(protocol.id)
    .bind(version_no)
    .bind(&protocol.working_content)
    .bind(applied_by)
    .bind(amendment_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(version)
}

async fn record_applied_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    amendment: &Amendment,
    (before, after): (&Protocol, &Protocol),
    version: &ProtocolVersion,
    req: &ApplyAmendmentRequest,
) -> Result<()> {
    ProtocolService::record_activity_tx(
        tx,
        actor,
        after.id,
        ProtocolActivityType::VersionCreated,
        None,
        Some(format!("v{}", version.version_no)),
        Some(("amendment", amendment.id, &amendment.amendment_no)),
        req.remark.clone(),
        None,
    )
    .await?;

    let display = format!("{} — 套用 {}", after.title, amendment.amendment_no);
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "AUP",
            event_type: "AMENDMENT_APPLY",
            entity: Some(AuditEntity::new("protocol", after.id, &display)),
            data_diff: Some(DataDiff::compute(Some(before), Some(after))),
            request_context: None,
        },
    )
    .await?;
    Ok(())
}
