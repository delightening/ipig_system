//! 變更計畫狀態前的附加條件。
//!
//! 來源 → 目標是否合法只看 `ProtocolStatus::can_change_status_to`，這裡只檢查轉移成立後
//! 還缺什麼。檢查的先後決定使用者先看到哪個訊息，由
//! `tests/protocol_status_side_effects.rs` 固定。

use std::collections::HashSet;

use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{
    closure::dual_signature_ready, status::ensure_no_live_animals_for_closure, ProtocolService,
};
use crate::{
    constants::ROLE_VET,
    middleware::{ActorContext, CurrentUser},
    models::{ChangeStatusRequest, Protocol, ProtocolActivityType, ProtocolStatus},
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// 每份計畫送正式審查時須指派的審查委員人數。
const REQUIRED_REVIEWERS: usize = 3;

/// 依序檢查所有附加條件，任一不符即回錯。
///
/// 管理員繞過結案雙簽時，會在這裡寫入專屬的稽核與活動紀錄，所以需要 `tx`。
pub(super) async fn ensure_conditions_met_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    protocol: &Protocol,
    req: &ChangeStatusRequest,
) -> Result<()> {
    if req.to_status == ProtocolStatus::Closed {
        if let ActorContext::User(user) = actor {
            ensure_may_close_tx(tx, user, protocol).await?;
        }
        ensure_closure_signed_tx(tx, actor, protocol, req).await?;
    }
    ensure_reason_given(actor, protocol, req)?;
    ensure_ready_for_review_tx(tx, protocol, req).await?;
    if req.to_status.is_approved() {
        ensure_reviewed_and_signed_tx(tx, protocol.id).await?;
    }

    // 結案守門：見 `ensure_no_live_animals_for_closure` 的說明。抽成共用函式是因為
    // `closure::sign_closure` 也要在簽章寫入之前呼叫同一道檢查（CodeRabbit #38
    // 指出：第二簽若在這裡才被擋下，tx rollback 會連剛寫入的簽章一起消失）。
    if req.to_status == ProtocolStatus::Closed {
        ensure_no_live_animals_for_closure(tx, protocol.id, protocol.iacuc_no.as_deref()).await?;
    }
    Ok(())
}

/// R89-8（2026-08-13）：計畫擁有人（PI/SD）結案自己計畫的窄縫通道。Handler 只做
/// 粗篩（目標狀態＝CLOSED 且無完整 aup.protocol.change_status 權限才放行到這裡）；
/// 這裡做完整檢查：① 操作者必須持有 aup.protocol.close_own——Qodo/PR-Agent
/// 於本 PR review 期間指出，`ProtocolService::change_status` 並非只有這個 handler
/// 呼叫（`services/mcp/tools.rs`、`services/protocol/ai_review.rs` 皆直接呼叫），
/// 若只靠 handler 那層 `require_permission!`，這些路徑會繞過 close_own 檢查，
/// 只要符合擁有人+狀態就放行，即使 actor 從未被授予這個權限；② 現在狀態必須是
/// 已核准（含附條件）——state machine 允許的其他來源狀態（如 SUSPENDED → CLOSED）
/// 仍須完整權限，不開放給窄縫；③ 操作者必須是這個 protocol 的擁有人。持有完整
/// change_status 權限者（IACUC_CHAIR/IACUC_STAFF/admin）不受此段限制。
///
/// 「擁有人」判定與 `/my-projects` 的 `can_edit` 投影同一份定義（`my_protocols.rs`
/// 的 `my_protocols_sql`）：pi_user_id 或 study_director_user_id 本人，或
/// user_protocols 表 role_in_protocol='PI' 的委派 PI。前端結案鈕正是用 can_edit
/// 決定要不要顯示——兩邊定義不一致的話，委派 PI 會看到按鈕但點下去 403（R89 這批
/// 稽核本身就是在抓這種「按鈕能點但實際被鎖」的缺口，不能在新功能重蹈覆轍）。
async fn ensure_may_close_tx(
    tx: &mut Transaction<'_, Postgres>,
    u: &CurrentUser,
    protocol: &Protocol,
) -> Result<()> {
    if u.has_permission("aup.protocol.change_status") {
        return Ok(());
    }
    if !u.has_permission("aup.protocol.close_own") {
        return Err(AppError::Forbidden("缺少結案自己計畫所需權限".to_string()));
    }
    if !matches!(
        protocol.status,
        ProtocolStatus::Approved | ProtocolStatus::ApprovedWithConditions
    ) {
        return Err(AppError::Forbidden(
            "僅已核准（含附條件）的計畫可由計畫擁有人結案".to_string(),
        ));
    }
    let is_direct_owner =
        protocol.pi_user_id == u.id || protocol.study_director_user_id == Some(u.id);
    let is_delegate_pi = if is_direct_owner {
        false
    } else {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM user_protocols \
             WHERE protocol_id = $1 AND user_id = $2 AND role_in_protocol = 'PI')",
        )
        .bind(protocol.id)
        .bind(u.id)
        .fetch_one(&mut **tx)
        .await?
    };
    if !is_direct_owner && !is_delegate_pi {
        return Err(AppError::Forbidden(
            "僅計畫擁有人（PI/SD）本人可結案自己的計畫".to_string(),
        ));
    }
    Ok(())
}

/// 結案雙簽 gate（設計 A，裁定 9）。
///
/// 🔴 **這一段是唯一讓計畫轉 CLOSED 的授權來源，放在這裡不是為了方便。**
///
/// 設計文件 §5.6a 明列：`change_status` / `change_status_tx` 的**所有**直接
/// 呼叫路徑都必須套用同一套規則。實測直接呼叫者不只 handler——
/// `services/mcp/tools.rs`、`services/protocol/ai_review.rs` 也會呼叫。
/// 把 gate 放在 handler 那層等於留了兩條繞過。
///
/// 也因此 `ensure_may_close_tx` 的 `close_own` 擁有人檢查**不再足以結案**：它現在只是
/// 「誰可以嘗試」的粗篩，真正決定的是雙簽。這是刻意的降級，不是遺留——
/// 沒有這一層，任何持有 `close_own` 的人都能在零簽章的情況下結案，
/// 雙簽就只是裝飾。
///
/// ⚠️ **已知的營運後果，使用者 2026-08-26 明確確認接受**：
/// 實測正式庫 33 份已核准計畫中 **32 份仍 `import_pending`**，
/// 而裁定 8 禁止補登期間簽結案。也就是說本功能上線後，
/// 那 32 份在補登完成前**只能靠 admin 旁路結案**——
/// 而它們在上線前是可以用單簽（`close_own`）結案的。
///
/// 這是兩條裁定疊加的結果，**不是 bug，不要「修」它**：
///
/// | 來源 | 日期 | 內容 |
/// |---|---|---|
/// | 設計文件 §8 **Q6** 的裁定 | 2026-08-26 | 雙簽**回溯適用全部**已核准計畫，不只新案 |
/// | 設計文件 §2.2 **裁定 8** | 2026-08-25 | `import_pending` 期間**一律不得簽結案** |
///
/// ⚠️ 引用編號要看清楚：文件裡的「**裁定** 6」講的是「SD 只能從
/// EXPERIMENT_STAFF 中選」，跟回溯範圍無關。回溯那條是「**Q6** 的裁定」。
/// （本註解第一版就寫成「裁定 6」，查的人會找到完全不同的東西。）
///
/// 若日後有人回報「以前結得了現在結不了」，正確的回答是「請先完成補登」，
/// 不是放寬這道 gate。要改變這個行為需要使用者重新裁定回溯範圍。
async fn ensure_closure_signed_tx(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    protocol: &Protocol,
    req: &ChangeStatusRequest,
) -> Result<()> {
    // 延後審議的計畫從未核准，沒有試驗要具結完成，故不適用雙簽，改為必填理由
    //（2026-12-24 使用者裁定）。`close_own` 的人已在上面被擋下，走到這裡的
    // 一定持有完整 change_status 權限。
    let closing_deferred = protocol.status == ProtocolStatus::Deferred;
    if closing_deferred && req.remark.as_deref().unwrap_or("").trim().is_empty() {
        return Err(AppError::Validation(
            "延後審議的計畫結案必須填寫理由".to_string(),
        ));
    }

    let closure_ready = closing_deferred
        || dual_signature_ready(
            tx,
            protocol.id,
            protocol.pi_user_id,
            protocol.study_director_user_id,
            protocol.close_pi_signature_id,
            protocol.close_sd_signature_id,
        )
        .await?;

    if !closure_ready {
        // admin 旁路（裁定 3 / 設計文件 §5.5）。
        //
        // ⚠️ 這條在 GLP 案是**唯一**的出口，不只是「方便」：GLP 案禁止交接
        //（§6.0），SD 一旦離職就沒有人能簽第二簽，而「重新申請」開的是新計畫、
        // 不會讓舊那份結案。§5.4 把這點列為本設計最尖銳的一處。
        if !is_admin(actor) {
            return Err(AppError::BusinessRule(
                "計畫結案需要計畫主持人（PI）與計劃負責人（Study Director）雙方各自簽章。\
                 請先完成雙簽；若有特殊情形（例如 SD 已離職）請聯繫系統管理員。"
                    .to_string(),
            ));
        }
        // 沿用「admin 動作必填理由」形狀
        let reason = req.remark.as_deref().map(str::trim).unwrap_or("");
        if reason.is_empty() {
            return Err(AppError::Validation(
                "繞過結案雙簽必須填寫理由（將留存於稽核紀錄）".to_string(),
            ));
        }

        // 專屬 audit action（設計文件 §5.5）。
        //
        // 🔴 **不能只靠 `change_status_tx` 那筆通用的狀態轉移稽核。** 那筆記的是
        // 「狀態從 X 變成 CLOSED」，跟正常雙簽結案長得一模一樣——
        // 稽核員問「哪些結案是繞過雙簽的」時答不出來。
        //
        // ⚠️ 這條在 GLP 案是唯一出口（§5.4：GLP 禁止交接，SD 離職後沒人能簽
        // 第二簽），所以它會被**常態使用**而不是緊急使用。正因如此更要留痕：
        // 一個常態使用的旁路若查不出用過幾次、為什麼用，等於雙簽從未存在。
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type: "PROTOCOL_CLOSE_ADMIN_OVERRIDE",
                entity: Some(AuditEntity::new("protocol", protocol.id, &protocol.title)),
                data_diff: None,
                request_context: None,
            },
        )
        .await?;

        // 理由另外落 protocol_activities，讓計畫頁的時間軸看得到
        //（audit chain 那筆是給稽核查詢用的，兩者讀者不同）
        ProtocolService::record_activity_tx(
            tx,
            actor,
            protocol.id,
            ProtocolActivityType::StatusChanged,
            Some(protocol.status.as_str().to_string()),
            Some(ProtocolStatus::Closed.as_str().to_string()),
            None,
            Some(format!("管理員繞過結案雙簽：{reason}")),
            Some(serde_json::json!({
                "closure_override": true,
                "reason": reason,
                "had_pi_signature": protocol.close_pi_signature_id.is_some(),
                "had_sd_signature": protocol.close_sd_signature_id.is_some(),
            })),
        )
        .await?;
    }
    Ok(())
}

fn is_admin(actor: &ActorContext) -> bool {
    match actor {
        ActorContext::System { .. } => true,
        ActorContext::User(u) => u.is_admin(),
        ActorContext::Anonymous => false,
    }
}

/// 預審駁回（僅限管理員）與撤回補件都必須填寫理由。
fn ensure_reason_given(
    actor: &ActorContext,
    protocol: &Protocol,
    req: &ChangeStatusRequest,
) -> Result<()> {
    // Admin 駁回通道（2026-06-12）：預審階段（SUBMITTED / PRE_REVIEW）駁回為系統管理員
    // 專用，且必填理由。委員會審後（UNDER_REVIEW → REJECTED）維持既有權限不受此限。
    if req.to_status == ProtocolStatus::Rejected
        && matches!(
            protocol.status,
            ProtocolStatus::Submitted | ProtocolStatus::PreReview
        )
    {
        if !is_admin(actor) {
            return Err(AppError::Forbidden(
                "預審階段駁回計畫僅限系統管理員".to_string(),
            ));
        }
        if req
            .remark
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
        {
            return Err(AppError::Validation("駁回計畫必須填寫理由".to_string()));
        }
    }

    // 補件中的計畫不經申請人重送而直接改回審查，只供撤回誤退，必填理由
    //（2026-12-24 使用者裁定）；理由寫入活動歷程。
    if protocol.status.resubmission_stage() == Some(req.to_status)
        && req.remark.as_deref().unwrap_or("").trim().is_empty()
    {
        return Err(AppError::Validation(
            "未經申請人重送而直接改回審查，必須填寫理由".to_string(),
        ));
    }
    Ok(())
}

/// 進入審查關卡的條件：三位委員、補件回原關卡、已指派計劃負責人。
async fn ensure_ready_for_review_tx(
    tx: &mut Transaction<'_, Postgres>,
    protocol: &Protocol,
    req: &ChangeStatusRequest,
) -> Result<()> {
    // 驗證 UNDER_REVIEW 狀態必須提供三位審查委員
    if req.to_status == ProtocolStatus::UnderReview {
        let reviewer_ids = req
            .reviewer_ids
            .as_ref()
            .ok_or_else(|| AppError::Validation("必須選擇審查委員".to_string()))?;

        // 一律三位，與 SOP 一致（2026-12-24 使用者裁定）；同一人重複填寫不算數。
        let distinct: HashSet<&Uuid> = reviewer_ids.iter().collect();
        if reviewer_ids.len() != REQUIRED_REVIEWERS || distinct.len() != REQUIRED_REVIEWERS {
            return Err(AppError::Validation(format!(
                "必須選擇 {REQUIRED_REVIEWERS} 位不同的審查委員"
            )));
        }
    }

    // 補件重送後回到要求補件的那一關（2026-12-24 使用者裁定）：行政要求的補件由行政複核、
    // 獸醫要求的由獸醫複核，不得略過。查不到來源的舊資料不限制。
    if protocol.status == ProtocolStatus::Resubmitted
        && matches!(
            req.to_status,
            ProtocolStatus::PreReview | ProtocolStatus::VetReview | ProtocolStatus::UnderReview
        )
    {
        if let Some(stage) =
            ProtocolService::resubmitted_return_stage(&mut **tx, protocol.id).await?
        {
            if req.to_status != stage {
                return Err(AppError::BusinessRule(format!(
                    "此計畫是依「{0}」階段的要求補件，須先回到「{0}」",
                    stage.display_name()
                )));
            }
        }
    }

    // 計劃負責人（SD）是結案雙簽的其中一方，進入任何審查關卡前都要指派。已在
    // 審查流程中的舊資料也適用，所以三關都檢查。
    // 未指派者隨時可由執行秘書補指派（見 `update` 的首次指派例外），不會因此卡住。
    if matches!(
        req.to_status,
        ProtocolStatus::PreReview | ProtocolStatus::VetReview | ProtocolStatus::UnderReview
    ) && protocol.study_director_user_id.is_none()
    {
        return Err(AppError::BusinessRule(
            "進入審查前必須指派計劃負責人（Study Director）".to_string(),
        ));
    }

    if protocol.status == ProtocolStatus::VetReview && req.to_status == ProtocolStatus::UnderReview
    {
        ensure_vet_opinion_given_tx(tx, protocol.id).await?;
    }
    Ok(())
}

/// 獸醫審查要有結論才能送委員審查：獸醫這一輪已發表意見，或已存下審查表
/// （2027-01-01 使用者裁定：「無意見」也要由獸醫送出）。
///
/// 每次進入獸醫審查，指派時間都會重設，所以上一輪的意見不能抵這一輪。
/// 不限定是被指派的那位獸醫：代班獸醫的意見同樣算數。
async fn ensure_vet_opinion_given_tx(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<()> {
    let given: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM vet_review_assignments
            WHERE protocol_id = $1 AND completed_at >= assigned_at
        ) OR EXISTS (
            SELECT 1 FROM review_comments c
            JOIN user_roles ur ON ur.user_id = c.reviewer_id
            JOIN roles r ON r.id = ur.role_id AND r.code = $2
            WHERE (c.protocol_id = $1 OR c.protocol_version_id IN (
                SELECT id FROM protocol_versions WHERE protocol_id = $1
            ))
            AND c.parent_comment_id IS NULL
            AND c.created_at >= COALESCE(
                (SELECT max(assigned_at) FROM vet_review_assignments WHERE protocol_id = $1),
                '-infinity'
            )
        )
        "#,
    )
    .bind(id)
    .bind(ROLE_VET)
    .fetch_one(&mut **tx)
    .await?;
    if !given {
        return Err(AppError::BusinessRule(
            "獸醫師尚未送出審查意見，不能送委員審查；沒有意見時也請獸醫師送出「無意見」"
                .to_string(),
        ));
    }
    Ok(())
}

/// 核准的條件：每位正式委員都已發表意見，且有有效的電子簽章。
async fn ensure_reviewed_and_signed_tx(tx: &mut Transaction<'_, Postgres>, id: Uuid) -> Result<()> {
    // 暫停復原與附條件轉正沿用原核准時留下的審查委員意見與電子簽章（暫停不會作廢
    // 簽章，作廢是 admin 另呼叫 /signatures/:id/invalidate 的獨立動作），故下方
    // 「審查委員均已表意」與「須有有效簽章」守衛沿用同一套查詢。

    // 查詢所有被指派的正式審查委員
    let assigned_reviewers: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT reviewer_id FROM review_assignments
        WHERE protocol_id = $1 AND is_primary_reviewer = true
        "#,
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;

    if assigned_reviewers.is_empty() {
        return Err(AppError::BusinessRule(
            "尚未指派審查委員，無法核准".to_string(),
        ));
    }

    // 查詢已發表意見的審查委員（包含透過 protocol_id 或 protocol_version_id 發表的意見）
    let reviewers_with_comments: Vec<Uuid> = sqlx::query_scalar(
        r#"
        SELECT DISTINCT reviewer_id FROM review_comments
        WHERE (protocol_id = $1 OR protocol_version_id IN (
            SELECT id FROM protocol_versions WHERE protocol_id = $1
        ))
        AND parent_comment_id IS NULL
        "#,
    )
    .bind(id)
    .fetch_all(&mut **tx)
    .await?;

    // 找出尚未發表意見的審查委員
    let missing_reviewers: Vec<&Uuid> = assigned_reviewers
        .iter()
        .filter(|r| !reviewers_with_comments.contains(r))
        .collect();

    if !missing_reviewers.is_empty() {
        // 查詢尚未發表意見的審查委員姓名
        let missing_names: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT COALESCE(display_name, email) FROM users
            WHERE id = ANY($1::uuid[])
            "#,
        )
        .bind(missing_reviewers.to_vec())
        .fetch_all(&mut **tx)
        .await?;

        return Err(AppError::BusinessRule(format!(
            "以下審查委員尚未發表意見，無法核准：{}",
            missing_names.join("、")
        )));
    }

    // R71-7：「已核准必有簽章」不變式 —— APPROVED 前須已有有效 protocol 電子簽章
    // （IACUC 主席/秘書經 /signatures/protocol/:id 簽核），否則拒絕。先簽再核准（做法 A）。
    // 用 FOR UPDATE 鎖住該有效簽章列：與 SignatureService::invalidate（同樣 SELECT ...
    // FOR UPDATE 鎖簽章列）互斥，避免「檢查通過 → 並行作廢 → 核准提交」的 TOCTOU 競態，
    // 確保核准提交當下簽章仍有效。
    let valid_signature_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM electronic_signatures \
         WHERE entity_type = 'protocol' AND entity_id = $1 AND is_valid = true \
         LIMIT 1 FOR UPDATE",
    )
    .bind(id.to_string())
    .fetch_optional(&mut **tx)
    .await?;
    if valid_signature_id.is_none() {
        return Err(AppError::BusinessRule(
            "核准前須先完成計畫電子簽章（IACUC 主席/秘書）".to_string(),
        ));
    }
    Ok(())
}
