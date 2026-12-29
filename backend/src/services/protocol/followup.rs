//! 計畫的更新提醒：行政交代負責人（SD）要補的資料，負責人處理完後標記完成。
//!
//! 待處理清單由 [`StageEntity::ProtocolFollowup`] 依未完成的項目算出，本檔只管項目本身。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool, Postgres, Transaction};
use utoipa::ToSchema;
use uuid::Uuid;
use validator::Validate;

use super::ProtocolService;
use crate::{
    middleware::{ActorContext, CurrentUser},
    services::{
        access,
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, StageEntity,
    },
    AppError, Result,
};

/// 可以建立提醒、檢視全部提醒的權限；與推進計畫狀態同一個。
pub const MANAGE_FOLLOWUPS: &str = "aup.protocol.change_status";

#[derive(Debug, Deserialize, Validate, ToSchema)]
pub struct CreateFollowupsRequest {
    #[validate(length(min = 1, max = 100, message = "一次請送 1 到 100 筆"), nested)]
    pub items: Vec<FollowupInput>,
}

// Serialize 是 validator 的長度檢查所需（錯誤參數會帶入清單）
#[derive(Debug, Deserialize, Serialize, Validate, ToSchema)]
pub struct FollowupInput {
    #[validate(length(min = 1, max = 50, message = "請填計畫編號"))]
    pub iacuc_no: String,
    #[validate(length(min = 1, max = 1000, message = "內容請在 1 到 1000 字之間"))]
    pub content: String,
}

/// 每一筆的處理結果；對不上的不擋其他筆，由畫面列出來。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FollowupOutcome {
    Created,
    Duplicate,
    NotFound,
    NotActive,
    NoDirector,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct FollowupResult {
    pub iacuc_no: String,
    pub outcome: FollowupOutcome,
    pub director_name: Option<String>,
}

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct ProtocolFollowup {
    pub id: Uuid,
    pub protocol_id: Uuid,
    pub iacuc_no: Option<String>,
    pub director_name: Option<String>,
    pub content: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
    pub completed_by_name: Option<String>,
}

impl ProtocolService {
    pub async fn create_followups(
        pool: &PgPool,
        actor: &ActorContext,
        items: &[FollowupInput],
    ) -> Result<Vec<FollowupResult>> {
        let creator = actor.require_user()?.id;
        let mut tx = pool.begin().await?;
        let mut results = Vec::with_capacity(items.len());
        let mut touched = Vec::new();
        for item in items {
            let (result, protocol_id) = create_one(&mut tx, actor, creator, item).await?;
            results.push(result);
            touched.extend(protocol_id);
        }
        tx.commit().await?;

        touched.sort_unstable();
        touched.dedup();
        for id in touched {
            refresh_stage_todos(pool, StageEntity::ProtocolFollowup(id)).await;
        }
        Ok(results)
    }

    /// 全部未完成的，加上近 30 天完成的。
    pub async fn list_followups(pool: &PgPool) -> Result<Vec<ProtocolFollowup>> {
        Ok(sqlx::query_as(
            r#"SELECT f.id, f.protocol_id, p.iacuc_no, sd.display_name AS director_name,
                      f.content, f.created_at, f.completed_at, c.display_name AS completed_by_name
               FROM protocol_followups f
               JOIN protocols p ON p.id = f.protocol_id
               LEFT JOIN users sd ON sd.id = p.study_director_user_id
               LEFT JOIN users c ON c.id = f.completed_by
               WHERE f.completed_at IS NULL OR f.completed_at > now() - INTERVAL '30 days'
               ORDER BY f.completed_at DESC NULLS FIRST, sd.display_name, p.iacuc_no, f.created_at"#,
        )
        .fetch_all(pool)
        .await?)
    }

    /// 某計畫未完成的提醒。只給負責人與可管理提醒的人；其他能看計畫的人（例如委託人）拿到空清單。
    pub async fn open_followups(
        pool: &PgPool,
        user: &CurrentUser,
        protocol_id: Uuid,
    ) -> Result<Vec<ProtocolFollowup>> {
        if !can_handle(pool, user, protocol_id).await? {
            return Ok(Vec::new());
        }
        Ok(sqlx::query_as(
            r#"SELECT f.id, f.protocol_id, p.iacuc_no, sd.display_name AS director_name,
                      f.content, f.created_at, f.completed_at, NULL::text AS completed_by_name
               FROM protocol_followups f
               JOIN protocols p ON p.id = f.protocol_id
               LEFT JOIN users sd ON sd.id = p.study_director_user_id
               WHERE f.protocol_id = $1 AND f.completed_at IS NULL
               ORDER BY f.created_at, f.id"#,
        )
        .bind(protocol_id)
        .fetch_all(pool)
        .await?)
    }

    pub async fn complete_followup(pool: &PgPool, actor: &ActorContext, id: Uuid) -> Result<()> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;
        let row: Option<(Uuid, String, bool)> = sqlx::query_as(
            "SELECT protocol_id, content, completed_at IS NOT NULL \
             FROM protocol_followups WHERE id = $1 FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        let (protocol_id, content, done) =
            row.ok_or_else(|| AppError::NotFound("找不到這則更新提醒".into()))?;
        if !can_handle(pool, user, protocol_id).await? {
            return Err(AppError::Forbidden(
                "只有計畫負責人或行政可以完成這則提醒".into(),
            ));
        }
        // 重複按完成不算錯，也不改掉第一次的完成人
        if done {
            return Ok(());
        }
        sqlx::query(
            "UPDATE protocol_followups SET completed_by = $2, completed_at = now() WHERE id = $1",
        )
        .bind(id)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
        log_followup(&mut tx, actor, "PROTOCOL_FOLLOWUP_COMPLETE", id, &content).await?;
        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::ProtocolFollowup(protocol_id)).await;
        Ok(())
    }
}

async fn can_handle(pool: &PgPool, user: &CurrentUser, protocol_id: Uuid) -> Result<bool> {
    Ok(user.has_permission(MANAGE_FOLLOWUPS)
        || access::is_study_director(pool, protocol_id, user.id).await?)
}

async fn create_one(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    creator: Uuid,
    item: &FollowupInput,
) -> Result<(FollowupResult, Option<Uuid>)> {
    let iacuc_no = item.iacuc_no.trim().to_uppercase();
    let content = item.content.trim();
    let result = |outcome, director_name| FollowupResult {
        iacuc_no: iacuc_no.clone(),
        outcome,
        director_name,
    };
    if content.is_empty() {
        return Err(AppError::Validation(format!("{iacuc_no} 沒有填內容")));
    }

    let row: Option<(Uuid, bool, Option<String>)> = sqlx::query_as(
        "SELECT p.id, p.status::text IN ('APPROVED', 'APPROVED_WITH_CONDITIONS'), u.display_name \
         FROM protocols p \
         LEFT JOIN users u ON u.id = p.study_director_user_id \
             AND u.is_active AND u.deleted_at IS NULL \
         WHERE upper(p.iacuc_no) = $1 AND p.status::text <> 'DELETED'",
    )
    .bind(&iacuc_no)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((protocol_id, active, director)) = row else {
        return Ok((result(FollowupOutcome::NotFound, None), None));
    };
    if !active {
        return Ok((result(FollowupOutcome::NotActive, director), None));
    }
    let Some(director) = director else {
        return Ok((result(FollowupOutcome::NoDirector, None), None));
    };

    let id: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO protocol_followups (protocol_id, content, created_by) VALUES ($1, $2, $3) \
         ON CONFLICT (protocol_id, md5(content)) WHERE completed_at IS NULL DO NOTHING \
         RETURNING id",
    )
    .bind(protocol_id)
    .bind(content)
    .bind(creator)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(id) = id else {
        return Ok((result(FollowupOutcome::Duplicate, Some(director)), None));
    };
    log_followup(tx, actor, "PROTOCOL_FOLLOWUP_CREATE", id, &iacuc_no).await?;
    Ok((
        result(FollowupOutcome::Created, Some(director)),
        Some(protocol_id),
    ))
}

async fn log_followup(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    event_type: &'static str,
    id: Uuid,
    label: &str,
) -> Result<()> {
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "PROTOCOL",
            event_type,
            entity: Some(AuditEntity::new("protocol_followup", id, label)),
            data_diff: None,
            request_context: None,
        },
    )
    .await?;
    Ok(())
}
