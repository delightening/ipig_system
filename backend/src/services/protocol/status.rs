use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::history::{activity_type_for_status, event_type_for};
use super::numbering::application_no_to_keep;
use super::{status_checks, ProtocolService};
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, AnimalStatus, ChangeStatusRequest, Protocol, ProtocolActivityType,
        ProtocolStatus,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, StageEntity,
    },
    AppError, Result,
};

impl ProtocolService {
    /// Transaction 版本：在既有 transaction 內變更計畫狀態（R26-8 Phase 2 核心）
    /// 所有 DB 操作（驗證、狀態更新、編號生成、指派、客戶建立、稽核日誌）於單一 tx 內原子完成。
    /// ⚠️ `pub(super)`：`closure::sign_closure` 要呼叫它。
    ///
    /// 第二簽落地時**不能自己下 UPDATE 轉狀態**——那會跳過狀態機驗證、
    /// 活動紀錄、稽核與通知。走這裡才是同一條路徑，也才吃得到 `status_checks` 的雙簽 gate。
    pub(super) async fn change_status_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        id: Uuid,
        req: &ChangeStatusRequest,
    ) -> Result<Protocol> {
        // 讀取前置狀態（FOR UPDATE 確保同 tx 內鎖定）
        let protocol =
            sqlx::query_as::<_, Protocol>("SELECT * FROM protocols WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut **tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Protocol not found".to_string()))?;

        if matches!(
            req.to_status,
            ProtocolStatus::Submitted | ProtocolStatus::Resubmitted
        ) {
            return Err(AppError::BusinessRule(
                "送審與重送請由計畫負責人使用「送審」功能，不能直接變更狀態".to_string(),
            ));
        }

        // 來源 → 目標是否合法只看這張白名單。`status_checks` 只檢查轉移成立後的
        // 附加條件，不要在那裡再加來源狀態判斷。
        if !protocol.status.can_change_status_to(req.to_status) {
            return Err(AppError::BusinessRule(format!(
                "不允許將計畫狀態從「{}」變更為「{}」",
                protocol.status.display_name(),
                req.to_status.display_name()
            )));
        }

        status_checks::ensure_conditions_met_tx(tx, actor, &protocol, req).await?;

        // 在同一個 tx 內發號，確保 advisory lock 與下方的 UPDATE 一起提交
        let new_iacuc_no =
            Self::iacuc_no_for_status_tx(tx, protocol.iacuc_no.as_deref(), req.to_status).await?;

        // 核准換發 PIG 編號時，把原本的 APIG 編號留在 application_no
        //（2026-12-24 使用者裁定：保留申請編號、核准號另編）。
        let kept_application_no =
            application_no_to_keep(protocol.iacuc_no.as_deref(), new_iacuc_no.as_deref());

        // 更新計畫狀態
        let updated = sqlx::query_as::<_, Protocol>(
            r#"
            UPDATE protocols SET
                status = $2,
                iacuc_no = $3,
                application_no = COALESCE(application_no, $4),
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(req.to_status)
        .bind(&new_iacuc_no)
        .bind(kept_application_no)
        .fetch_one(&mut **tx)
        .await?;

        // 送委員審查時，歷程備註改記委員名單
        let reviewers = match &req.reviewer_ids {
            Some(ids) if req.to_status == ProtocolStatus::UnderReview => {
                Some(ReviewerList::load_tx(tx, ids).await?)
            }
            _ => None,
        };
        let status_remark = match &reviewers {
            Some(list) => Some(format!("指派審查委員：{}", list.names())),
            None => req.remark.clone(),
        };

        Self::record_status_change_tx(
            &mut *tx,
            actor,
            id,
            Some(protocol.status),
            req.to_status,
            status_remark,
        )
        .await?;

        // PR #269 Option C：record_activity_tx 不再寫 user_activity_logs，
        // 由呼叫端負責補 audit。此處附 before/after diff 供 HMAC chain。
        let status_event_type = event_type_for(activity_type_for_status(req.to_status));
        AuditService::log_activity_tx(
            &mut *tx,
            actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type: status_event_type,
                entity: Some(AuditEntity::new("protocol", id, &updated.title)),
                data_diff: Some(DataDiff::compute(Some(&protocol), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        if let Some(list) = &reviewers {
            Self::assign_reviewers_tx(tx, actor, &updated, list).await?;
        }
        if req.to_status == ProtocolStatus::VetReview {
            Self::assign_vet_reviewer_tx(&mut *tx, actor, id, req.vet_id).await?;
        }

        if req.to_status.is_approved() {
            if let Some(iacuc_no) = &new_iacuc_no {
                Self::ensure_customer_partner_tx(tx, iacuc_no).await?;
            }
        }
        if req.to_status == ProtocolStatus::Closed {
            if let Some(iacuc_no) = &protocol.iacuc_no {
                deactivate_customer_tx(tx, iacuc_no).await?;
            }
        }

        Ok(updated)
    }

    /// 逐一指派委員，並留下一筆彙總的活動與稽核紀錄。
    async fn assign_reviewers_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol: &Protocol,
        reviewers: &ReviewerList<'_>,
    ) -> Result<()> {
        let assigned_by = actor
            .actor_user_id()
            .unwrap_or(crate::middleware::SYSTEM_USER_ID);
        for reviewer_id in reviewers.ids {
            Self::assign_primary_reviewer_tx(tx, protocol.id, *reviewer_id, assigned_by).await?;
        }

        let extra = serde_json::json!({
            "reviewers": reviewers.found.iter().map(|(id, name)| {
                serde_json::json!({"id": id, "name": name})
            }).collect::<Vec<_>>()
        });
        Self::record_activity_tx(
            tx,
            actor,
            protocol.id,
            ProtocolActivityType::ReviewerAssigned,
            None,
            Some(format!("指派 {} 位審查委員", reviewers.ids.len())),
            None,
            Some(format!("審查委員：{}", reviewers.names())),
            Some(extra),
        )
        .await?;

        // record_activity_tx 不寫稽核，這裡補一筆（沒有 diff 的歷程事件）
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type: event_type_for(ProtocolActivityType::ReviewerAssigned),
                entity: Some(AuditEntity::new("protocol", protocol.id, &protocol.title)),
                data_diff: None,
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }

    /// 驗證計畫內容
    fn validate_protocol_content(content: &Option<Value>) -> Result<()> {
        let content = content
            .as_ref()
            .ok_or_else(|| AppError::Validation("Protocol content is empty".to_string()))?;

        // 驗證基本資料
        let basic = content
            .get("basic")
            .ok_or_else(|| AppError::Validation("Missing 'basic' section".to_string()))?;

        // 驗證標題 (AUP 2.2)
        if basic
            .get("study_title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            return Err(AppError::Validation("Study title is required".to_string()));
        }

        // 驗證 GLP (AUP 2.1)
        let is_glp = basic
            .get("is_glp")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_glp
            && basic
                .get("registration_authorities")
                .and_then(|v| v.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(true)
        {
            return Err(AppError::Validation(
                "Registration authorities required for GLP study".to_string(),
            ));
        }

        // 驗證計畫類型 (AUP 2.7)：複選陣列（新）或單一字串（舊資料相容）皆接受。
        let project_type_filled = match basic.get("project_type") {
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::String(s)) => !s.trim().is_empty(),
            _ => false,
        };
        if !project_type_filled {
            return Err(AppError::Validation("Project type is required".to_string()));
        }

        // 驗證動物總數 (AUP 8.1)
        if let Some(_animals_section) = content.get("animals") {
            // 這裡可以做更多檢查
        }

        Ok(())
    }

    /// 提交計畫 — Service-driven：所有 DB 操作（版本快照、UPDATE、狀態歷程、
    /// audit log、HMAC chain）在單一 transaction 內原子完成；失敗時整體 rollback。
    ///
    /// 這是 PR #3 的 **pattern demonstration**：後續 R26 模組（animals / hr / equipment）
    /// 依此模式改造。
    ///
    /// **變更自舊版**：
    /// - 簽名：`(pool, id, submitted_by)` → `(pool, actor, id)`
    ///   actor_user_id 從 `actor.actor_user_id()` 取得；透過 `actor.require_user()`
    ///   確保只有真實登入使用者可送出計畫
    /// - 所有 DB 操作綁同一 tx（`pool.begin()` → 各步 `&mut *tx` → `tx.commit()`）
    /// - IACUC numbering 走 tx 版本（`generate_apig_no(&mut tx)`），advisory lock
    ///   與本次 UPDATE 同 tx 提交，完整修復 CRIT-01 race condition
    /// - Audit 走 `log_activity_tx` + 含 before/after DataDiff，GLP 稽核軌跡完整
    /// - Handler 不再需要額外 `tokio::spawn(audit)` fire-and-forget
    pub async fn submit(pool: &PgPool, actor: &ActorContext, id: Uuid) -> Result<Protocol> {
        // 送出計畫必須由真實登入使用者觸發（不可 System / Anonymous）
        let _user = actor.require_user()?;

        let mut tx = pool.begin().await?;

        // 讀取 before 狀態（含權限/狀態轉移檢查）
        let before =
            sqlx::query_as::<_, Protocol>("SELECT * FROM protocols WHERE id = $1 FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("Protocol not found".to_string()))?;

        let Some(new_status) = before.status.submission_target() else {
            return Err(AppError::BusinessRule(format!(
                "Cannot submit protocol in {} status",
                before.status.as_str()
            )));
        };

        // 須知簽署門檻（PR-B）：須知為「初次送審」前的一次性簽署，故僅於 DRAFT→SUBMITTED 檢查。
        // 補件重送（*_REVISION_REQUIRED）不再要求——`acknowledge_notice` 僅允許 DRAFT 簽署、
        // 簽署卡片亦只在 DRAFT 顯示，若在補件狀態仍檢查會造成「要簽卻無法簽」的死鎖。
        // 匯入舊計劃走 import_approved（直接進 APPROVED、不經此 submit），故不受此限。
        if before.status == ProtocolStatus::Draft {
            if let Some(active) =
                crate::repositories::application_notice::ApplicationNoticeRepository::find_active(
                    pool,
                )
                .await?
            {
                let signed = crate::repositories::application_notice::NoticeAcknowledgementRepository::find_by_protocol(pool, id)
                    .await?
                    .map(|ack| ack.notice_id == active.id)
                    .unwrap_or(false);
                if !signed {
                    return Err(AppError::BadRequest(
                        "尚未簽署最新版動物試驗申請須知".to_string(),
                    ));
                }
            }
        }

        Self::validate_protocol_content(&before.working_content)?;

        // 建立版本快照
        let version_no = Self::get_next_version_no_tx(&mut tx, id).await?;
        sqlx::query(
            r#"
            INSERT INTO protocol_versions (id, protocol_id, version_no, content_snapshot, submitted_at, submitted_by)
            VALUES ($1, $2, $3, $4, NOW(), $5)
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(id)
        .bind(version_no)
        .bind(&before.working_content)
        .bind(actor.actor_user_id())
        .execute(&mut *tx)
        .await?;

        // 生成 APIG 編號（若需要）— 在同一 tx 內，advisory lock 保證唯一
        let new_iacuc_no =
            Self::iacuc_no_for_status_tx(&mut tx, before.iacuc_no.as_deref(), new_status).await?;

        // UPDATE protocols
        let after = sqlx::query_as::<_, Protocol>(
            "UPDATE protocols SET status = $2, iacuc_no = $3, updated_at = NOW() WHERE id = $1 RETURNING *",
        )
        .bind(id)
        .bind(new_status)
        .bind(&new_iacuc_no)
        .fetch_one(&mut *tx)
        .await?;

        // protocol_activities 時間軸（PR #269 Option C 後此處不再寫 user_activity_logs）
        Self::record_status_change_tx(&mut tx, actor, id, Some(before.status), new_status, None)
            .await?;

        // Service-driven audit：before/after snapshot 進 HMAC chain
        let diff = DataDiff::compute(Some(&before), Some(&after));
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type: "PROTOCOL_SUBMIT",
                entity: Some(AuditEntity::new("protocol", id, &before.title)),
                data_diff: Some(diff),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Protocol(id)).await;

        Ok(after)
    }

    /// 已重送的計畫應回到哪一關：由最近一次重送時的來源狀態推得。
    /// 查不到來源（例如匯入的舊資料）時為 `None`，呼叫端不應限制。
    pub(super) async fn resubmitted_return_stage<'e, E>(
        executor: E,
        id: Uuid,
    ) -> Result<Option<ProtocolStatus>>
    where
        E: sqlx::Executor<'e, Database = Postgres>,
    {
        let from: Option<Option<String>> = sqlx::query_scalar(
            "SELECT from_value FROM protocol_activities \
             WHERE protocol_id = $1 AND to_value = $2 \
             ORDER BY created_at DESC LIMIT 1",
        )
        .bind(id)
        .bind(ProtocolStatus::Resubmitted.as_str())
        .fetch_optional(executor)
        .await?;
        Ok(from.flatten().and_then(|from| {
            [
                ProtocolStatus::PreReviewRevisionRequired,
                ProtocolStatus::VetRevisionRequired,
                ProtocolStatus::RevisionRequired,
            ]
            .into_iter()
            .find(|s| s.as_str() == from)
            .and_then(|s| s.resubmission_stage())
        }))
    }

    /// 變更狀態
    /// 變更計畫狀態（pool-based wrapper，開啟 tx 後委派至 change_status_tx）
    pub async fn change_status(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &ChangeStatusRequest,
    ) -> Result<Protocol> {
        let mut tx = pool.begin().await?;
        let result = Self::change_status_tx(&mut tx, actor, id, req).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::Protocol(id)).await;
        Ok(result)
    }
}

/// 送審時選定的委員與查到的姓名。
struct ReviewerList<'a> {
    ids: &'a [Uuid],
    found: Vec<(Uuid, String)>,
}

impl<'a> ReviewerList<'a> {
    async fn load_tx(tx: &mut Transaction<'_, Postgres>, ids: &'a [Uuid]) -> Result<Self> {
        let found = sqlx::query_as(
            "SELECT id, COALESCE(display_name, email) FROM users WHERE id = ANY($1::uuid[])",
        )
        .bind(ids)
        .fetch_all(&mut **tx)
        .await?;
        Ok(Self { ids, found })
    }

    fn names(&self) -> String {
        let names: Vec<&str> = self.found.iter().map(|(_, name)| name.as_str()).collect();
        names.join("、")
    }
}

/// 結案時停用與計畫編號同代碼的客戶。
async fn deactivate_customer_tx(tx: &mut Transaction<'_, Postgres>, iacuc_no: &str) -> Result<()> {
    let customer_id: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM partners WHERE partner_type = 'customer' AND code = $1")
            .bind(iacuc_no)
            .fetch_optional(&mut **tx)
            .await?;
    let Some(customer_id) = customer_id else {
        tracing::warn!("No customer found for closed IACUC: {}", iacuc_no);
        return Ok(());
    };
    sqlx::query("UPDATE partners SET is_active = false, updated_at = NOW() WHERE id = $1")
        .bind(customer_id)
        .execute(&mut **tx)
        .await?;
    tracing::info!(
        "Automatically deactivated customer for closed IACUC: {}",
        iacuc_no
    );
    Ok(())
}

/// 結案守門：計畫結案前，該計畫下所有動物必須皆已離場（安樂死 / 猝死 / 已轉讓）。
/// 涵蓋兩類串接：
///   (1) 已分配 — animals.iacuc_no = protocols.iacuc_no 文字比對（無 FK；已分配才寫 iacuc_no）
///   (2) 已預約 earmark — animals.reserved_protocol_id = protocol.id
///       （預約只設 reserved_protocol_id、不寫 iacuc_no，故必須另條件涵蓋，
///        否則「有豬預約給此計畫」時仍可結案 → 預約懸空成孤兒）
/// 若仍有存活動物（未分配 / 實驗中 / 實驗完成 / 已預約），拒絕結案。存活判定對齊
/// AnimalStatus::is_active_in_facility：status NOT IN euthanized/sudden_death/transferred。
/// 狀態值以 AnimalStatus enum 綁定為參數（單一事實來源），不硬編碼字面字串。
/// 以 CTE FOR UPDATE 鎖住候選動物列，關閉「查完無存活 → 並發 assign 進來 → 結案」的
/// TOCTOU 競態窗口（呼叫端必須已經 `SELECT ... FOR UPDATE` 鎖住 protocol 列）。
///
/// ⚠️ `pub(super)`：`closure::sign_closure` 必須在簽章寫入**之前**呼叫這個函式一次
/// （早期回饋，簽名前就告知還有動物在場），`change_status_tx` 的 CLOSED 分支則是
/// 這個不變式在資料層真正的執行點（呼叫端不論從哪條路徑轉 CLOSED 都會經過它）。
/// 兩處呼叫不是重複——前者是使用者體驗，後者是正確性保證。
pub(super) async fn ensure_no_live_animals_for_closure(
    tx: &mut Transaction<'_, Postgres>,
    protocol_id: Uuid,
    iacuc_no: Option<&str>,
) -> Result<()> {
    let alive_count: i64 = sqlx::query_scalar(
        "WITH locked AS ( \
             SELECT id FROM animals \
             WHERE deleted_at IS NULL \
               AND status NOT IN ($2, $3, $4) \
               AND (iacuc_no = $1 OR reserved_protocol_id = $5) \
             FOR UPDATE \
         ) SELECT COUNT(*) FROM locked",
    )
    .bind(iacuc_no)
    .bind(AnimalStatus::Euthanized)
    .bind(AnimalStatus::SuddenDeath)
    .bind(AnimalStatus::Transferred)
    .bind(protocol_id)
    .fetch_one(&mut **tx)
    .await?;

    if alive_count > 0 {
        return Err(AppError::BusinessRule(format!(
            "計畫下仍有 {alive_count} 隻存活動物（含已預約），須全部完成犧牲（安樂死）、\
             猝死或轉讓、或先解除預約後才能結案"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ProtocolService;
    use serde_json::json;

    // --- validate_protocol_content ---

    #[test]
    fn test_validate_content_missing_content() {
        let result = ProtocolService::validate_protocol_content(&None);
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("content is empty"));
    }

    #[test]
    fn test_validate_content_missing_basic_section() {
        let content = json!({ "animals": {} });
        let result = ProtocolService::validate_protocol_content(&Some(content));
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("Missing 'basic' section"));
    }

    #[test]
    fn test_validate_content_missing_study_title() {
        let content = json!({
            "basic": {
                "study_title": "   ",
                "project_type": "research"
            }
        });
        let result = ProtocolService::validate_protocol_content(&Some(content));
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("Study title is required"));
    }

    #[test]
    fn test_validate_content_glp_without_authorities() {
        let content = json!({
            "basic": {
                "study_title": "Test Study",
                "is_glp": true,
                "registration_authorities": [],
                "project_type": "research"
            }
        });
        let result = ProtocolService::validate_protocol_content(&Some(content));
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("Registration authorities required"));
    }

    #[test]
    fn test_validate_content_glp_with_authorities_ok() {
        let content = json!({
            "basic": {
                "study_title": "GLP Study",
                "is_glp": true,
                "registration_authorities": ["FDA"],
                "project_type": "research"
            }
        });
        assert!(ProtocolService::validate_protocol_content(&Some(content)).is_ok());
    }

    #[test]
    fn test_validate_content_missing_project_type() {
        let content = json!({
            "basic": {
                "study_title": "Test Study",
                "is_glp": false,
                "project_type": ""
            }
        });
        let result = ProtocolService::validate_protocol_content(&Some(content));
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("Project type is required"));
    }

    #[test]
    fn test_validate_content_valid() {
        let content = json!({
            "basic": {
                "study_title": "Valid Study",
                "is_glp": false,
                "project_type": "experiment"
            }
        });
        assert!(ProtocolService::validate_protocol_content(&Some(content)).is_ok());
    }

    #[test]
    fn test_validate_content_accepts_project_type_array() {
        // 複選改版：project_type 為非空陣列應通過提交驗證
        let content = json!({
            "basic": {
                "study_title": "Valid Study",
                "is_glp": false,
                "project_type": ["1_basic_research", "5_biologics_manufacturing"]
            }
        });
        assert!(ProtocolService::validate_protocol_content(&Some(content)).is_ok());
    }

    #[test]
    fn test_validate_content_rejects_empty_project_type_array() {
        let content = json!({
            "basic": {
                "study_title": "Valid Study",
                "is_glp": false,
                "project_type": []
            }
        });
        let result = ProtocolService::validate_protocol_content(&Some(content));
        assert!(result.is_err());
        assert!(result
            .expect_err("should return error")
            .to_string()
            .contains("Project type is required"));
    }
}
