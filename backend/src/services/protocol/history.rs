use chrono::{NaiveDate, NaiveTime};
use serde_json::Value;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::ProtocolService;
use crate::{
    middleware::{ActorContext, CurrentUser},
    models::{
        ImportApprovedProtocolRequest, ProtocolActivity, ProtocolActivityResponse,
        ProtocolActivityType, ProtocolStatus, ProtocolVersion,
    },
    services::{
        access::{ProtocolId, Scoped},
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    Result,
};

/// 把 `ProtocolActivityType` 對應到全域 audit event_type 字串。
///
/// 抽成獨立函式讓 `record_activity`、`record_activity_tx` 與呼叫端
/// （core / status / review）統一使用同一份對應表。
pub(super) fn event_type_for(activity_type: ProtocolActivityType) -> &'static str {
    match activity_type {
        ProtocolActivityType::Created => "PROTOCOL_CREATE",
        ProtocolActivityType::Updated => "PROTOCOL_UPDATE",
        ProtocolActivityType::Submitted => "PROTOCOL_SUBMIT",
        ProtocolActivityType::Resubmitted => "PROTOCOL_RESUBMIT",
        ProtocolActivityType::Approved => "PROTOCOL_APPROVE",
        ProtocolActivityType::ApprovedWithConditions => "PROTOCOL_APPROVE_CONDITIONAL",
        ProtocolActivityType::Rejected => "PROTOCOL_REJECT",
        ProtocolActivityType::Suspended => "PROTOCOL_SUSPEND",
        ProtocolActivityType::Closed => "PROTOCOL_CLOSE",
        ProtocolActivityType::CommentAdded => "PROTOCOL_COMMENT",
        ProtocolActivityType::CommentReplied => "PROTOCOL_COMMENT_REPLY",
        ProtocolActivityType::ReviewerAssigned => "PROTOCOL_REVIEWER_ASSIGN",
        ProtocolActivityType::VetAssigned => "PROTOCOL_VET_ASSIGN",
        ProtocolActivityType::SdAssigned => "PROTOCOL_SD_ASSIGN",
        ProtocolActivityType::StatusChanged => "PROTOCOL_STATUS_CHANGE",
        // 歷史稽核紀錄（CO_EDITOR 角色已拆除，僅保留讀取既有事件）
        ProtocolActivityType::CoeditorAssigned => "PROTOCOL_COEDITOR_ASSIGN",
        ProtocolActivityType::CoeditorRemoved => "PROTOCOL_COEDITOR_REMOVE",
        // ⚠️ 這個 catch-all 是本檔唯一沒有編譯器保護的地方。
        //
        // `ProtocolActivityType::as_str()` 與 `display_name()` 都沒有 `_ =>`，
        // 所以新增 variant 時編譯器會強制你去處理。這裡有，於是**漏掉不會報錯**
        // ——新事件會靜默落到 `PROTOCOL_ACTION`，稽核報表上看不出它是什麼，
        // 而且要等到有人去查稽核紀錄才會發現，那通常是稽核當下。
        //
        // 不直接移除 catch-all 是因為多數 variant 本來就該落到通用事件
        // （附件、版本、動物指派…），一一列出只是把噪音搬進這裡。
        // 折衷：需要專屬 event_type 的 variant，一律補一支測試釘住
        //（見 `tests/api_protocol_sd_assign_audit.rs` 的
        //  `sd_assign_has_dedicated_event_type`）。
        _ => "PROTOCOL_ACTION",
    }
}

/// 把 status enum 轉成 `ProtocolActivityType`（record_status_change 用）。
pub(super) fn activity_type_for_status(to_status: ProtocolStatus) -> ProtocolActivityType {
    match to_status {
        ProtocolStatus::Draft => ProtocolActivityType::Created,
        ProtocolStatus::Approved => ProtocolActivityType::Approved,
        ProtocolStatus::ApprovedWithConditions => ProtocolActivityType::ApprovedWithConditions,
        ProtocolStatus::Closed => ProtocolActivityType::Closed,
        ProtocolStatus::Rejected => ProtocolActivityType::Rejected,
        ProtocolStatus::Suspended => ProtocolActivityType::Suspended,
        ProtocolStatus::Deleted => ProtocolActivityType::Deleted,
        ProtocolStatus::Submitted => ProtocolActivityType::Submitted,
        ProtocolStatus::Resubmitted => ProtocolActivityType::Resubmitted,
        _ => ProtocolActivityType::StatusChanged,
    }
}

impl ProtocolService {
    /// Transaction 版本：取得下一個版本號。舊 pool 版本已於 PR #3 刪除（被此替代）。
    pub(in crate::services) async fn get_next_version_no_tx(
        tx: &mut Transaction<'_, Postgres>,
        protocol_id: Uuid,
    ) -> Result<i32> {
        let max_version: Option<i32> = sqlx::query_scalar(
            "SELECT MAX(version_no) FROM protocol_versions WHERE protocol_id = $1",
        )
        .bind(protocol_id)
        .fetch_one(&mut **tx)
        .await?;

        Ok(max_version.unwrap_or(0) + 1)
    }

    /// Transaction 版本：寫入 `protocol_activities` 時間軸表（同 tx）。
    ///
    /// **不再寫 user_activity_logs**（PR #269 review fix）— 呼叫端負責
    /// 自行呼叫 `AuditService::log_activity_tx` 以避免同事件雙寫。
    /// 對於沒有實質 diff 的 timeline 事件（例如指派 reviewer / vet），
    /// 呼叫端應傳 `data_diff: None`。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::services) async fn record_activity_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol_id: Uuid,
        activity_type: ProtocolActivityType,
        from_value: Option<String>,
        to_value: Option<String>,
        target_entity: Option<(&str, Uuid, &str)>,
        remark: Option<String>,
        extra_data: Option<Value>,
    ) -> Result<ProtocolActivity> {
        let actor_id = actor
            .actor_user_id()
            .unwrap_or(crate::middleware::SYSTEM_USER_ID);

        // actor_name / actor_email（可 None，走 fallback）
        let actor_info: Option<(String, String)> =
            sqlx::query_as("SELECT COALESCE(display_name, email), email FROM users WHERE id = $1")
                .bind(actor_id)
                .fetch_optional(&mut **tx)
                .await?;
        let (actor_name, actor_email) = actor_info.unwrap_or_default();

        let (target_type, target_id, target_name) = target_entity
            .map(|(t, i, n)| (Some(t.to_string()), Some(i), Some(n.to_string())))
            .unwrap_or((None, None, None));

        let activity = sqlx::query_as::<_, ProtocolActivity>(
            r#"
            INSERT INTO protocol_activities (
                protocol_id, activity_type, actor_id, actor_name, actor_email,
                from_value, to_value, target_entity_type, target_entity_id, target_entity_name,
                remark, extra_data, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NOW())
            RETURNING *
            "#,
        )
        .bind(protocol_id)
        .bind(activity_type)
        .bind(actor_id)
        .bind(&actor_name)
        .bind(&actor_email)
        .bind(&from_value)
        .bind(&to_value)
        .bind(&target_type)
        .bind(target_id)
        .bind(&target_name)
        .bind(&remark)
        .bind(&extra_data)
        .fetch_one(&mut **tx)
        .await?;

        Ok(activity)
    }

    /// Transaction 版本：同 `record_status_change` 但走 tx。
    pub(super) async fn record_status_change_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol_id: Uuid,
        from_status: Option<ProtocolStatus>,
        to_status: ProtocolStatus,
        remark: Option<String>,
    ) -> Result<()> {
        let activity_type = activity_type_for_status(to_status);
        Self::record_activity_tx(
            tx,
            actor,
            protocol_id,
            activity_type,
            from_status.map(|s| s.as_str().to_string()),
            Some(to_status.as_str().to_string()),
            None,
            remark,
            None,
        )
        .await?;
        Ok(())
    }

    /// 匯入歷史計畫時 backfill 一筆狀態轉移 activity 到 `protocol_activities`。
    /// `seq` 為里程碑序號（0-based），用作同日事件的 tie-breaker（偏移秒數），
    /// 確保相同日期的里程碑在 `ORDER BY created_at DESC` 下仍依填寫順序穩定排序。
    pub(super) async fn backfill_status_activity_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol_id: Uuid,
        from_status: Option<ProtocolStatus>,
        to_status: ProtocolStatus,
        occurred_on: NaiveDate,
        seq: u32,
        remark: Option<String>,
    ) -> Result<()> {
        let actor_id = actor
            .actor_user_id()
            .unwrap_or(crate::middleware::SYSTEM_USER_ID);
        let actor_info: Option<(String, String)> =
            sqlx::query_as("SELECT COALESCE(display_name, email), email FROM users WHERE id = $1")
                .bind(actor_id)
                .fetch_optional(&mut **tx)
                .await?;
        let (actor_name, actor_email) = actor_info.unwrap_or_default();

        let occurred_at = occurred_on
            .and_time(NaiveTime::MIN + chrono::Duration::seconds(seq as i64))
            .and_utc();
        sqlx::query(
            r#"
            INSERT INTO protocol_activities (
                protocol_id, activity_type, actor_id, actor_name, actor_email,
                from_value, to_value, remark, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
            "#,
        )
        .bind(protocol_id)
        .bind(activity_type_for_status(to_status))
        .bind(actor_id)
        .bind(&actor_name)
        .bind(&actor_email)
        .bind(from_status.map(|s| s.as_str().to_string()))
        .bind(to_status.as_str().to_string())
        .bind(&remark)
        .bind(occurred_at)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// 依官方審查流程時序，把 `ImportApprovedProtocolRequest` 提供的歷史里程碑日期
    /// backfill 成 `protocol_activities` 時間軸。只寫有填的里程碑；最終落在 APPROVED。
    pub(super) async fn backfill_import_timeline_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol_id: Uuid,
        req: &ImportApprovedProtocolRequest,
    ) -> Result<()> {
        const MILESTONES: &[(ProtocolStatus, &str)] = &[
            (ProtocolStatus::Submitted, "申請送件"),
            (ProtocolStatus::PreReview, "執行秘書行政預審"),
            (ProtocolStatus::VetReview, "獸醫師審查"),
            (ProtocolStatus::UnderReview, "委員第一次審查"),
            (ProtocolStatus::RevisionRequired, "補件/修訂退回"),
            (ProtocolStatus::UnderReview, "委員第二次審查"),
        ];
        let dates = [
            req.submitted_at,
            req.pre_review_at,
            req.vet_review_at,
            req.committee_first_review_at,
            req.revision_required_at,
            req.committee_second_review_at,
        ];
        let mut prev: Option<ProtocolStatus> = None;
        let mut seq: u32 = 0;
        for ((status, label), date_opt) in MILESTONES.iter().zip(dates) {
            if let Some(d) = date_opt {
                Self::backfill_status_activity_tx(
                    tx,
                    actor,
                    protocol_id,
                    prev,
                    *status,
                    d,
                    seq,
                    Some(format!("[歷史匯入] {label}")),
                )
                .await?;
                prev = Some(*status);
                seq += 1;
            }
        }
        Self::backfill_approved_activity_tx(tx, actor, protocol_id, prev, req, seq).await
    }

    /// `backfill_import_timeline_tx` 的收尾：寫 APPROVED 那筆 activity。
    async fn backfill_approved_activity_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        protocol_id: Uuid,
        prev: Option<ProtocolStatus>,
        req: &ImportApprovedProtocolRequest,
        seq: u32,
    ) -> Result<()> {
        let remark = req
            .remark
            .clone()
            .unwrap_or_else(|| "匯入已核准計劃（跳過審查）".to_string());
        match req.approved_at {
            Some(d) => {
                Self::backfill_status_activity_tx(
                    tx,
                    actor,
                    protocol_id,
                    prev,
                    ProtocolStatus::Approved,
                    d,
                    seq,
                    Some(remark),
                )
                .await
            }
            None => Self::record_activity_tx(
                tx,
                actor,
                protocol_id,
                ProtocolActivityType::Approved,
                prev.map(|s| s.as_str().to_string()),
                Some(ProtocolStatus::Approved.as_str().to_string()),
                None,
                Some(remark),
                None,
            )
            .await
            .map(|_| ()),
        }
    }

    /// 記錄活動
    pub async fn record_activity(
        pool: &PgPool,
        protocol_id: Uuid,
        activity_type: ProtocolActivityType,
        actor_id: Uuid,
        from_value: Option<String>,
        to_value: Option<String>,
        target_entity: Option<(&str, Uuid, &str)>,
        remark: Option<String>,
        extra_data: Option<Value>,
    ) -> Result<ProtocolActivity> {
        // 取得行為者資訊
        let actor_info: Option<(String, String)> =
            sqlx::query_as("SELECT COALESCE(display_name, email), email FROM users WHERE id = $1")
                .bind(actor_id)
                .fetch_optional(pool)
                .await?;

        let (actor_name, actor_email) = actor_info.unwrap_or_default();

        let (target_type, target_id, target_name) = target_entity
            .map(|(t, i, n)| (Some(t.to_string()), Some(i), Some(n.to_string())))
            .unwrap_or((None, None, None));

        let activity = sqlx::query_as::<_, ProtocolActivity>(
            r#"
            INSERT INTO protocol_activities (
                protocol_id, activity_type, actor_id, actor_name, actor_email,
                from_value, to_value, target_entity_type, target_entity_id, target_entity_name,
                remark, extra_data, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NOW())
            RETURNING *
            "#,
        )
        .bind(protocol_id)
        .bind(activity_type)
        .bind(actor_id)
        .bind(&actor_name)
        .bind(&actor_email)
        .bind(&from_value)
        .bind(&to_value)
        .bind(&target_type)
        .bind(target_id)
        .bind(&target_name)
        .bind(&remark)
        .bind(&extra_data)
        .fetch_one(pool)
        .await?;

        // 取得計畫標題用於全域審計日誌
        let protocol_title: String =
            sqlx::query_scalar("SELECT title FROM protocols WHERE id = $1")
                .bind(protocol_id)
                .fetch_optional(pool)
                .await?
                .unwrap_or_else(|| "Unknown Protocol".to_string());

        // 同步記錄到全域審計日誌
        let event_type = event_type_for(activity_type);

        let actor = ActorContext::User(CurrentUser {
            id: actor_id,
            email: String::new(),
            roles: vec![],
            permissions: vec![],
            jti: String::new(),
            exp: 0,
            impersonated_by: None,
        });

        if let Err(e) = AuditService::log_activity_oneshot(
            pool,
            &actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type,
                entity: Some(AuditEntity {
                    entity_type: "protocol",
                    entity_id: protocol_id,
                    entity_display_name: &protocol_title,
                }),
                data_diff: None,
                request_context: None,
            },
        )
        .await
        {
            tracing::error!("寫入 user_activity_logs 失敗 ({}): {}", event_type, e);
        }

        Ok(activity)
    }

    /// 取得版本列表
    pub async fn get_versions(
        pool: &PgPool,
        scope: Scoped<ProtocolId>,
    ) -> Result<Vec<ProtocolVersion>> {
        let versions = sqlx::query_as::<_, ProtocolVersion>(
            "SELECT * FROM protocol_versions WHERE protocol_id = $1 ORDER BY version_no DESC",
        )
        .bind(scope.id())
        .fetch_all(pool)
        .await?;

        Ok(versions)
    }

    /// 取得活動歷程
    pub async fn get_activities(
        pool: &PgPool,
        scope: Scoped<ProtocolId>,
    ) -> Result<Vec<ProtocolActivityResponse>> {
        let activities = sqlx::query_as::<_, ProtocolActivity>(
            "SELECT * FROM protocol_activities WHERE protocol_id = $1 ORDER BY created_at DESC",
        )
        .bind(scope.id())
        .fetch_all(pool)
        .await?;

        Ok(activities
            .into_iter()
            .map(ProtocolActivityResponse::from)
            .collect())
    }
}
