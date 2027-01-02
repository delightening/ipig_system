//! 換主持人時，`user_protocols` 的 PI 成員列要跟著 `protocols.pi_user_id` 走。
//!
//! 匯入時若還沒有主持人帳號，計畫會先掛在匯入者名下（含一列 PI 成員）。開通主持人帳號後
//! 只改 `pi_user_id`、沒換成員列，匯入者就會一直在「我的計劃」看到這件計畫，
//! 並保留主持人的編輯權與通知，真正的主持人反而沒有成員列。

use serde::Serialize;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::ProtocolService;
use crate::{
    middleware::{ActorContext, SYSTEM_USER_ID},
    models::{
        audit_diff::{AuditRedact, DataDiff},
        ProtocolRole,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// 一件計畫的 PI 成員列要怎麼換。
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PiMembershipFix {
    pub protocol_id: Uuid,
    pub iacuc_no: String,
    title: String,
    importer_id: Uuid,
    pub importer_name: String,
    pi_user_id: Uuid,
    pub pi_name: String,
    /// 匯入者仍留著 PI 成員列
    pub stale: bool,
}

#[derive(Serialize)]
struct PiMembershipSnapshot {
    removed_user_id: Uuid,
    pi_user_id: Uuid,
}
impl AuditRedact for PiMembershipSnapshot {}

/// 把 PI 成員列從 `old_user` 換成 `new_user`。`old_user` 的其他身分（SD、聯絡人等）不動。
pub(super) async fn move_pi_membership_tx(
    tx: &mut Transaction<'_, Postgres>,
    protocol_id: Uuid,
    old_user: Uuid,
    new_user: Uuid,
    granted_by: Uuid,
) -> Result<()> {
    if old_user == new_user {
        return Ok(());
    }
    sqlx::query(
        "DELETE FROM user_protocols WHERE protocol_id = $1 AND user_id = $2 AND role_in_protocol = $3",
    )
    .bind(protocol_id)
    .bind(old_user)
    .bind(ProtocolRole::Pi)
    .execute(&mut **tx)
    .await?;
    // 主持人可能已以聯絡人身分掛在同一件計畫上（每人每件只有一列），此時升為 PI
    sqlx::query(
        "INSERT INTO user_protocols (user_id, protocol_id, role_in_protocol, granted_at, granted_by) \
         VALUES ($1, $2, $3, NOW(), $4) \
         ON CONFLICT (user_id, protocol_id) DO UPDATE SET role_in_protocol = EXCLUDED.role_in_protocol",
    )
    .bind(new_user)
    .bind(protocol_id)
    .bind(ProtocolRole::Pi)
    .bind(granted_by)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn find_fix(conn: &mut sqlx::PgConnection, iacuc_no: &str) -> Result<PiMembershipFix> {
    sqlx::query_as(
        "SELECT p.id AS protocol_id, p.iacuc_no, p.title, \
                p.created_by AS importer_id, c.display_name AS importer_name, \
                p.pi_user_id, u.display_name AS pi_name, \
                p.created_by <> p.pi_user_id AND EXISTS ( \
                    SELECT 1 FROM user_protocols up WHERE up.protocol_id = p.id \
                      AND up.user_id = p.created_by AND up.role_in_protocol = 'PI') AS stale \
         FROM protocols p \
         JOIN users c ON c.id = p.created_by JOIN users u ON u.id = p.pi_user_id \
         WHERE p.iacuc_no = $1 AND p.imported_at IS NOT NULL AND p.status::text <> 'DELETED' \
         FOR UPDATE OF p",
    )
    .bind(iacuc_no.trim())
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::NotFound(format!("找不到匯入的計畫：{iacuc_no}")))
}

impl ProtocolService {
    /// 更正已換過主持人、但匯入者仍留著 PI 成員列的匯入計畫。
    /// 整份清單同一個交易；`apply` 為 false 時只預覽並回滾。沒有殘留的計畫不動，可重跑。
    pub async fn fix_pi_memberships(
        pool: &PgPool,
        actor: &ActorContext,
        iacuc_nos: &[String],
        apply: bool,
    ) -> Result<Vec<PiMembershipFix>> {
        let mut tx = pool.begin().await?;
        let mut out = Vec::new();
        for iacuc_no in iacuc_nos {
            let fix = find_fix(&mut tx, iacuc_no).await?;
            if apply && fix.stale {
                Self::apply_pi_membership_fix_tx(&mut tx, actor, &fix).await?;
            }
            out.push(fix);
        }
        if apply {
            tx.commit().await?;
        } else {
            tx.rollback().await?;
        }
        Ok(out)
    }

    async fn apply_pi_membership_fix_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        fix: &PiMembershipFix,
    ) -> Result<()> {
        move_pi_membership_tx(
            tx,
            fix.protocol_id,
            fix.importer_id,
            fix.pi_user_id,
            SYSTEM_USER_ID,
        )
        .await?;
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "AUP",
                event_type: "PROTOCOL_PI_MEMBERSHIP_MOVED",
                entity: Some(AuditEntity::new("protocol", fix.protocol_id, &fix.title)),
                data_diff: Some(DataDiff::create_only(&PiMembershipSnapshot {
                    removed_user_id: fix.importer_id,
                    pi_user_id: fix.pi_user_id,
                })),
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }
}
