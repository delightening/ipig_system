//! 獸醫審查與召集人簽核（AD-04-01 F 版圖 5.2，2026-12-25 使用者裁定照 SOP）
//!
//! - 主要變更：分類 → 獸醫審查 → 委員審查 → 召集人簽核 → 核准，換發 R 編號
//! - 次要變更：分類（執行秘書核可）→ 召集人簽核 → 行政核准
//!
//! 核准只在這裡產生，`approved_signature_id` 一律是召集人輸入密碼的簽章。

use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::{AuditRedact, DataDiff},
        Amendment, AmendmentChairDecision, AmendmentChairDecisionRequest, AmendmentStatus,
        AmendmentType, AmendmentVetDecision, AmendmentVetReviewRequest,
    },
    services::{refresh_stage_todos, SignatureService, SignatureType, StageEntity},
    AppError, Result,
};

use super::{
    workflow::{
        ensure_live_amendment, select_amendment_for_update_tx, transition_tx, Transition,
        AMENDMENT_ENTITY_TYPE,
    },
    AmendmentService,
};

/// 召集人退回時，被清掉的委員決定（寫入稽核，讓前一輪的意見查得到）。
#[derive(serde::Serialize)]
struct CommitteeDecisions {
    decisions: serde_json::Value,
}

impl AuditRedact for CommitteeDecisions {}

impl AmendmentService {
    /// 獸醫師審查主要變更：通過才指派審查委員；要求修訂則退回申請人。
    pub async fn vet_review(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &AmendmentVetReviewRequest,
    ) -> Result<Amendment> {
        let vet_id = actor.require_user()?.id;
        let comment = trimmed(req.comment.as_deref());
        let mut tx = pool.begin().await?;
        let before = lock_at_stage_tx(&mut tx, id, AmendmentStatus::VetReview).await?;

        let transition = match req.decision {
            AmendmentVetDecision::Approve => {
                Self::assign_reviewers_from_protocol_tx(&mut tx, id, before.protocol_id, vet_id)
                    .await?;
                Transition {
                    to: AmendmentStatus::Classified,
                    event_type: "AMENDMENT_VET_APPROVE",
                    remark: Some(match comment {
                        Some(comment) => format!("獸醫審查通過：{comment}"),
                        None => "獸醫審查通過".into(),
                    }),
                    data_diff: None,
                }
            }
            AmendmentVetDecision::Revision => {
                let comment = comment.ok_or_else(|| {
                    AppError::Validation("要求修訂必須填寫審查意見，申請人才知道要改什麼".into())
                })?;
                Transition {
                    to: AmendmentStatus::RevisionRequired,
                    event_type: "AMENDMENT_VET_REVISION",
                    remark: Some(format!("獸醫師要求修訂：{comment}")),
                    data_diff: None,
                }
            }
        };
        let after = transition_tx(&mut tx, actor, &before, transition).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Amendment(id)).await;
        Ok(after)
    }

    /// 召集人簽核審查同意書（AD-04-01-05）；也可填寫原因退回申請人補正。
    pub async fn chair_decide(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &AmendmentChairDecisionRequest,
    ) -> Result<Amendment> {
        let comment = trimmed(req.comment.as_deref());
        let mut tx = pool.begin().await?;
        let before = lock_at_stage_tx(&mut tx, id, AmendmentStatus::PendingChair).await?;

        let transition = match req.decision {
            AmendmentChairDecision::Approve => {
                sign_approval_tx(&mut tx, pool, actor, &before, req).await?
            }
            AmendmentChairDecision::Return => {
                let reason = comment.ok_or_else(|| {
                    AppError::Validation("退回必須填寫原因，申請人才知道要補正什麼".into())
                })?;
                Transition {
                    to: AmendmentStatus::RevisionRequired,
                    event_type: "AMENDMENT_CHAIR_RETURN",
                    remark: Some(format!("召集人退回補正：{reason}")),
                    data_diff: clear_committee_decisions_tx(&mut tx, id).await?,
                }
            }
        };
        let after = transition_tx(&mut tx, actor, &before, transition).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Amendment(id)).await;
        Ok(after)
    }
}

fn trimmed(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|t| !t.is_empty())
}

/// 鎖列並確認正停在這一關，避免兩人同時處理或跳關。
async fn lock_at_stage_tx(
    tx: &mut Transaction<'_, Postgres>,
    id: Uuid,
    stage: AmendmentStatus,
) -> Result<Amendment> {
    let current = select_amendment_for_update_tx(tx, id).await?;
    ensure_live_amendment(&current)?;
    if current.status != stage {
        return Err(AppError::BusinessRule(format!(
            "變更申請目前是「{}」，不是「{}」",
            current.status.display_name(),
            stage.display_name()
        )));
    }
    Ok(current)
}

/// 召集人以密碼簽署，寫入核准簽章；主要變更同時換發 R 編號（AD-04-01 §6.2.4）。
async fn sign_approval_tx(
    tx: &mut Transaction<'_, Postgres>,
    pool: &PgPool,
    actor: &ActorContext,
    before: &Amendment,
    req: &AmendmentChairDecisionRequest,
) -> Result<Transition> {
    let content = format!(
        "amendment_chair_approval|{}|{}|{}|{}",
        before.id,
        before.amendment_no,
        before.amendment_type.as_str(),
        before.title
    );
    let signature = SignatureService::sign_record_tx(
        tx,
        pool,
        actor,
        AMENDMENT_ENTITY_TYPE,
        &before.id.to_string(),
        actor.require_user()?.id,
        SignatureType::Approve,
        &content,
        req.password.as_deref(),
        req.handwriting_svg.as_deref(),
        req.stroke_data.as_ref(),
    )
    .await?;
    sqlx::query("UPDATE amendments SET approved_signature_id = $2 WHERE id = $1")
        .bind(before.id)
        .bind(signature.id)
        .execute(&mut **tx)
        .await?;

    let mut remark = format!("召集人簽核審查同意書（簽章 {}）", signature.id);
    if let Some(comment) = trimmed(req.comment.as_deref()) {
        remark = format!("{remark}：{comment}");
    }
    if let Some(new_no) = AmendmentService::assign_revision_no(tx, before.id).await? {
        remark = format!("{remark}；編號 {} 改為 {new_no}", before.amendment_no);
    }
    let to = if before.amendment_type == AmendmentType::Minor {
        AmendmentStatus::AdminApproved
    } else {
        AmendmentStatus::Approved
    };
    Ok(Transition {
        to,
        event_type: "AMENDMENT_APPROVE",
        remark: Some(remark),
        data_diff: None,
    })
}

/// 內容要再改，委員先前的同意不再適用，須重新複審；前一輪的決定與意見留在稽核。
async fn clear_committee_decisions_tx(
    tx: &mut Transaction<'_, Postgres>,
    amendment_id: Uuid,
) -> Result<Option<DataDiff>> {
    let previous: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT jsonb_agg(jsonb_build_object('reviewer_id', reviewer_id, 'decision', decision, \
             'comment', comment, 'decided_at', decided_at) ORDER BY assigned_at) \
         FROM amendment_review_assignments WHERE amendment_id = $1 AND decision IS NOT NULL",
    )
    .bind(amendment_id)
    .fetch_one(&mut **tx)
    .await?;
    let Some(decisions) = previous else {
        return Ok(None);
    };
    sqlx::query(
        "UPDATE amendment_review_assignments \
         SET decision = NULL, decided_at = NULL, comment = NULL WHERE amendment_id = $1",
    )
    .bind(amendment_id)
    .execute(&mut **tx)
    .await?;
    Ok(Some(DataDiff::delete_only(&CommitteeDecisions {
        decisions,
    })))
}
