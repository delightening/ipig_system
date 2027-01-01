use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, AnimalStatus, AnimalTransfer, AnimalTransferListItem,
        AnimalTransferStatus, AssignTransferPlanRequest, CreateTransferRequest,
        DataBoundaryResponse, RejectTransferRequest, TransferVetEvaluation,
        VetEvaluateTransferRequest,
    },
    repositories::animal::mark_left,
    services::{
        access,
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, SignatureService, StageEntity, TransferParty,
    },
    AppError, Result,
};

pub struct AnimalTransferService;

/// 不受「資料邊界」限制的角色：看得到動物轉移前後的全部紀錄。
///
/// - 管理員：`ROLE_ADMIN_LEGACY`（`admin`，正式資料庫實際使用的代碼）與 `ROLE_SYSTEM_ADMIN`，
///   與 `CurrentUser::is_admin` 同一組。原本這裡寫死字串 `"ADMIN"`，與正式庫的小寫 `admin`
///   對不上，管理員因此被當成受限角色、看不到轉移前的紀錄。
/// - 獸醫、IACUC 工作人員／主席、試驗工作人員。
///
/// 其他角色（PI、委託人 CLIENT、DIRECTOR、REVIEWER…）維持受限：取得該動物最近一筆已完成
/// 轉移的 `completed_at` 作為邊界。
const BOUNDARY_EXEMPT_ROLES: [&str; 6] = [
    crate::constants::ROLE_SYSTEM_ADMIN,
    crate::constants::ROLE_ADMIN_LEGACY,
    crate::constants::ROLE_VET,
    crate::constants::ROLE_IACUC_STAFF,
    crate::constants::ROLE_IACUC_CHAIR,
    crate::constants::ROLE_EXPERIMENT_STAFF,
];

/// 這組角色裡有沒有任何一個不受資料邊界限制。
///
/// 比對**不分大小寫**：角色代碼的大小寫在這個系統裡不一致（管理員在資料庫是小寫 `admin`，
/// 其餘多為大寫），而寫死單一寫法的比對曾經讓管理員被誤判為受限。
fn is_boundary_exempt(roles: &[String]) -> bool {
    roles.iter().any(|r| {
        BOUNDARY_EXEMPT_ROLES
            .iter()
            .any(|exempt| exempt.eq_ignore_ascii_case(r))
    })
}

/// 使用者代表的各方中，還沒同意的那幾方。
///
/// 轉給其他機構時只有轉出方；仍在機構內時兩方都要同意（2027-01-01 使用者裁定）。
fn pending_parties(t: &AnimalTransfer, parties: &[TransferParty]) -> PendingApproval {
    let find = |is_side: fn(&TransferParty) -> bool| parties.iter().copied().find(is_side);
    PendingApproval {
        from: find(|p| p.is_from).filter(|_| t.from_pi_approved_at.is_none()),
        to: find(|p| p.is_to).filter(|_| t.to_pi_approved_at.is_none()),
    }
}

struct PendingApproval {
    from: Option<TransferParty>,
    to: Option<TransferParty>,
}

impl PendingApproval {
    fn is_empty(&self) -> bool {
        self.from.is_none() && self.to.is_none()
    }
}

/// 去除前後空白；空字串視為沒填。
fn trimmed(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|s| !s.is_empty())
}

/// 稽核顯示用的去向：外部為「機構（對方編號）」，內部為計畫編號。
fn transfer_destination(t: &AnimalTransfer) -> String {
    match (t.to_institution.as_deref(), t.to_iacuc_no.as_deref()) {
        (Some(inst), Some(no)) => format!("{inst}（{no}）"),
        (Some(only), None) | (None, Some(only)) => only.to_string(),
        (None, None) => "未知".to_string(),
    }
}

impl AnimalTransferService {
    // ============================================
    // 動物轉讓流程
    // ============================================

    /// 取得資料隔離時間界線
    /// 回傳該動物最近一筆已完成轉讓的 completed_at
    /// 新 PI 應只看到 created_at > boundary 的紀錄
    ///
    /// 轉給其他機構（有 to_institution）不算：沒有新 PI，動物仍歸原計畫，
    /// 原 PI 必須看得到自己計畫的完整紀錄。
    pub async fn get_data_boundary(
        pool: &PgPool,
        animal_id: Uuid,
        _current_user_id: Uuid,
        user_roles: &[String],
    ) -> Result<DataBoundaryResponse> {
        // 管理員 / VET / IACUC / 試驗工作人員可看到所有紀錄（名單與理由見 BOUNDARY_EXEMPT_ROLES）
        if is_boundary_exempt(user_roles) {
            return Ok(DataBoundaryResponse { boundary: None });
        }

        // 查詢該動物最近一筆已完成轉讓的 completed_at
        let boundary = sqlx::query_scalar::<_, DateTime<Utc>>(
            r#"
            SELECT completed_at FROM animal_transfers
            WHERE animal_id = $1 AND status = 'completed' AND completed_at IS NOT NULL
              AND to_institution IS NULL
            ORDER BY completed_at DESC
            LIMIT 1
            "#,
        )
        .bind(animal_id)
        .fetch_optional(pool)
        .await?;

        Ok(DataBoundaryResponse { boundary })
    }

    /// 取得動物的轉讓記錄，並標出 `user_id` 能不能簽目前這筆同意
    pub async fn list_transfers(
        pool: &PgPool,
        scope: access::Scoped<access::AnimalRead>,
        user_id: Uuid,
    ) -> Result<Vec<AnimalTransferListItem>> {
        let animal_id = scope.id();
        let records = sqlx::query_as::<_, AnimalTransfer>(
            "SELECT * FROM animal_transfers WHERE animal_id = $1 ORDER BY created_at DESC",
        )
        .bind(animal_id)
        .fetch_all(pool)
        .await?;

        let mut items = Vec::with_capacity(records.len());
        for transfer in records {
            // 進行中的轉讓最多一筆，只有它需要查簽署權責
            let can_approve = transfer.status == AnimalTransferStatus::PlanAssigned
                && transfer.initiated_by != user_id
                && {
                    let parties =
                        SignatureService::transfer_parties(pool, transfer.id, user_id).await?;
                    !pending_parties(&transfer, &parties).is_empty()
                };
            items.push(AnimalTransferListItem {
                transfer,
                can_approve,
            });
        }
        Ok(items)
    }

    /// 取得單一轉讓記錄
    pub async fn get_transfer(pool: &PgPool, transfer_id: Uuid) -> Result<AnimalTransfer> {
        let record =
            sqlx::query_as::<_, AnimalTransfer>("SELECT * FROM animal_transfers WHERE id = $1")
                .bind(transfer_id)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| AppError::NotFound("轉讓記錄不存在".to_string()))?;

        Ok(record)
    }

    /// 取得轉讓的獸醫評估
    pub async fn get_transfer_vet_evaluation(
        pool: &PgPool,
        _scope: access::Scoped<access::AnimalRead>,
        transfer_id: Uuid,
    ) -> Result<Option<TransferVetEvaluation>> {
        let record = sqlx::query_as::<_, TransferVetEvaluation>(
            "SELECT * FROM transfer_vet_evaluations WHERE transfer_id = $1",
        )
        .bind(transfer_id)
        .fetch_optional(pool)
        .await?;

        Ok(record)
    }

    /// R75 歸屬約束：轉讓紀錄須屬於已授權的動物（service 層自我強制，不只信任 handler）。
    fn require_ownership(
        record: &AnimalTransfer,
        scope: &access::Scoped<access::AnimalWrite>,
    ) -> Result<()> {
        if record.animal_id != scope.id() {
            return Err(AppError::Forbidden("此轉讓紀錄不屬於已授權的動物".into()));
        }
        Ok(())
    }

    /// 步驟 1：發起轉讓 — Service-driven audit
    ///
    /// 同 tx：SELECT FOR UPDATE（鎖 animal 列防並發重複發起）、INSERT animal_transfers、log_activity_tx。
    ///
    /// issue #180 起**不再** UPDATE animals.status——動物在簽核期間仍在原欄，狀態維持 `completed`。
    pub async fn initiate_transfer(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        req: &CreateTransferRequest,
    ) -> Result<AnimalTransfer> {
        let animal_id = scope.id();
        let user = actor.require_user()?;
        let initiated_by = user.id;

        let transfer_type = match req.transfer_type.as_str() {
            "external" | "internal" => req.transfer_type.clone(),
            _ => "internal".to_string(),
        };

        let mut tx = pool.begin().await?;

        // Gemini PR #179 HIGH：狀態檢查同 tx 並鎖 animal row，避免兩個並發請求
        // 都看到 Completed 狀態然後都進入 pending transfer。
        let animal: crate::models::Animal =
            sqlx::query_as("SELECT * FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
                .bind(animal_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        if animal.status != AnimalStatus::Completed {
            return Err(AppError::BadRequest(format!(
                "只有「存活完成」狀態的動物可以發起轉讓，當前狀態：{}",
                animal.status.display_name()
            )));
        }

        let from_iacuc = animal.iacuc_no.clone().ok_or_else(|| {
            AppError::BadRequest("動物未指定 IACUC No.，無法發起轉讓".to_string())
        })?;

        // 檢查是否有進行中的轉讓（同 tx 可見性；父層 animal 已鎖）
        let active = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM animal_transfers WHERE animal_id = $1 AND status NOT IN ('completed', 'rejected')"
        )
        .bind(animal_id)
        .fetch_one(&mut *tx)
        .await?;

        if active > 0 {
            return Err(AppError::BadRequest(
                "此動物已有進行中的轉讓申請".to_string(),
            ));
        }

        // issue #180：**刻意不改動 animals.status**。動物在整個簽核期間（發起 → 獸醫評估 →
        // 指派 → PI 同意）仍實際待在原欄，狀態維持 `completed` 才與現實一致。
        // 舊版在此設 'transferred' 作為中間態，衍生三個問題：欄舍頭數立即偏低（須補償 recalc）、
        // 前端得把「已轉讓」特判成「轉讓申請中」、駁回時須回滾狀態。
        // 「轉讓申請中」改由 `animal_transfers` 未結案列表示（見 `AnimalListItem::pending_transfer_status`）。
        // 連帶：pen count 於本步驟不再變動，原補償性 recalc 一併移除。

        let record = sqlx::query_as::<_, AnimalTransfer>(
            r#"
            INSERT INTO animal_transfers (animal_id, from_iacuc_no, status, transfer_type, initiated_by, reason, remark)
            VALUES ($1, $2, 'pending', $3, $4, $5, $6)
            RETURNING *
            "#
        )
        .bind(animal_id)
        .bind(&from_iacuc)
        .bind(&transfer_type)
        .bind(initiated_by)
        .bind(&req.reason)
        .bind(&req.remark)
        .fetch_one(&mut *tx)
        .await?;

        let display = format!("[{}] {} - 發起轉讓", from_iacuc, animal.ear_tag,);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_INITIATE",
                entity: Some(AuditEntity::new("animal_transfers", record.id, &display)),
                data_diff: Some(DataDiff::create_only(&record)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(record.id)).await;
        Ok(record)
    }

    /// 步驟 2：獸醫評估 — Service-driven audit
    pub async fn vet_evaluate_transfer(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        transfer_id: Uuid,
        req: &VetEvaluateTransferRequest,
    ) -> Result<AnimalTransfer> {
        let user = actor.require_user()?;
        let vet_id = user.id;

        let before = Self::get_transfer(pool, transfer_id).await?;
        Self::require_ownership(&before, &scope)?;

        if before.status != AnimalTransferStatus::Pending {
            return Err(AppError::BadRequest(format!(
                "轉讓狀態不正確，需為「待審」，當前：{}",
                before.status.display_name()
            )));
        }

        let mut tx = pool.begin().await?;

        // 建立獸醫評估紀錄
        sqlx::query(
            r#"
            INSERT INTO transfer_vet_evaluations (transfer_id, vet_id, health_status, is_fit_for_transfer, conditions)
            VALUES ($1, $2, $3, $4, $5)
            "#
        )
        .bind(transfer_id)
        .bind(vet_id)
        .bind(&req.health_status)
        .bind(req.is_fit_for_transfer)
        .bind(&req.conditions)
        .execute(&mut *tx)
        .await?;

        // 不適合轉讓即結束本次轉讓（TU-03-19 §6.1.3）；日後狀況改善須重新發起並重新評估。
        let (next_status, rejected_by, rejected_reason) = if req.is_fit_for_transfer {
            (AnimalTransferStatus::VetEvaluated, None, None)
        } else {
            (
                AnimalTransferStatus::Rejected,
                Some(vet_id),
                Some(format!("獸醫評估不適合轉讓：{}", req.health_status)),
            )
        };

        // 更新轉讓狀態（#179：WHERE 帶 status 防並發重複推進）
        let updated = sqlx::query_as::<_, AnimalTransfer>(
            "UPDATE animal_transfers SET status = $2, rejected_by = $3, rejected_reason = $4, updated_at = NOW() WHERE id = $1 AND status = 'pending' RETURNING *"
        )
        .bind(transfer_id)
        .bind(next_status)
        .bind(rejected_by)
        .bind(rejected_reason)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict("此記錄已被其他人修改，請重新載入後再試。".to_string()))?;

        let display = format!(
            "轉讓獸醫評估：{}",
            if req.is_fit_for_transfer {
                "適合轉讓"
            } else {
                "不適合轉讓"
            }
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_VET_EVALUATE",
                entity: Some(AuditEntity::new("animal_transfers", transfer_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(transfer_id)).await;
        Ok(updated)
    }

    /// 步驟 3：指定新計劃 — Service-driven audit
    pub async fn assign_transfer_plan(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        transfer_id: Uuid,
        req: &AssignTransferPlanRequest,
    ) -> Result<AnimalTransfer> {
        let _ = actor.require_user()?;

        let before = Self::get_transfer(pool, transfer_id).await?;
        Self::require_ownership(&before, &scope)?;

        if before.status != AnimalTransferStatus::VetEvaluated {
            return Err(AppError::BadRequest(format!(
                "轉讓狀態不正確，需為「獸醫已評估」，當前：{}",
                before.status.display_name()
            )));
        }

        let mut tx = pool.begin().await?;

        // 舊資料可能停在「獸醫已評估」但結論是不適合，仍不得續行
        let fit: Option<bool> = sqlx::query_scalar(
            "SELECT is_fit_for_transfer FROM transfer_vet_evaluations WHERE transfer_id = $1",
        )
        .bind(transfer_id)
        .fetch_optional(&mut *tx)
        .await?;
        if fit != Some(true) {
            return Err(AppError::BadRequest(
                "獸醫未評估為適合轉讓，不可指定新計劃，請拒絕此轉讓".to_string(),
            ));
        }

        let to_iacuc = trimmed(req.to_iacuc_no.as_deref());
        let to_institution = trimmed(req.to_institution.as_deref());
        let (to_iacuc, to_institution) = if before.transfer_type == "external" {
            // 動物賣給其他機構後不歸本院管理：只登記對方是誰，不對照系統內的計畫。
            let institution = to_institution
                .ok_or_else(|| AppError::Validation("轉讓給其他機構時，請填寫機構名稱".into()))?;
            if institution.chars().count() > 200 {
                return Err(AppError::Validation("機構名稱不可超過 200 字".into()));
            }
            if to_iacuc.is_some_and(|no| no.chars().count() > 20) {
                return Err(AppError::Validation("對方計畫編號不可超過 20 字".into()));
            }
            (to_iacuc, Some(institution))
        } else {
            let no = to_iacuc.ok_or_else(|| AppError::Validation("請選擇轉入的計畫".into()))?;
            // 目標計劃須存在且已核准
            super::AnimalService::ensure_protocol_assignable(&mut tx, no).await?;
            (Some(no), None)
        };

        // #179：WHERE 帶 status 防並發重複推進
        let updated = sqlx::query_as::<_, AnimalTransfer>(
            "UPDATE animal_transfers SET to_iacuc_no = $1, to_institution = $3, status = 'plan_assigned', updated_at = NOW() WHERE id = $2 AND status = 'vet_evaluated' RETURNING *"
        )
        .bind(to_iacuc)
        .bind(transfer_id)
        .bind(to_institution)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict("此記錄已被其他人修改，請重新載入後再試。".to_string()))?;

        let display = format!("轉讓指定去向：{}", transfer_destination(&updated));
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_ASSIGN_PLAN",
                entity: Some(AuditEntity::new("animal_transfers", transfer_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(transfer_id)).await;
        Ok(updated)
    }

    /// 步驟 4：PI 同意 — Service-driven audit
    ///
    /// 仍在機構內的轉讓要轉出、轉入兩方都同意才會推進到「PI 已同意」；第一方同意後狀態
    /// 不變，只記下誰同意了。同一人代表兩方時，一次同意即涵蓋兩方。
    pub async fn approve_transfer(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        transfer_id: Uuid,
        parties: &[TransferParty],
    ) -> Result<AnimalTransfer> {
        let user = actor.require_user()?;
        let mut tx = pool.begin().await?;

        // 鎖列：兩方同時同意時依序處理，後到的一方才看得到前一方已同意。
        let before = sqlx::query_as::<_, AnimalTransfer>(
            "SELECT * FROM animal_transfers WHERE id = $1 FOR UPDATE",
        )
        .bind(transfer_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("轉讓記錄不存在".to_string()))?;
        Self::require_ownership(&before, &scope)?;

        if before.status != AnimalTransferStatus::PlanAssigned {
            return Err(AppError::BadRequest(format!(
                "轉讓狀態不正確，需為「已指定新計劃」，當前：{}",
                before.status.display_name()
            )));
        }

        // #179 SoD：發起轉讓者不得自行核准（職權分離）。簽署權責（轉出入計劃 PI）
        // 由 handler 端 check_transfer_signing_authority 把關。
        if before.initiated_by == user.id {
            return Err(AppError::Forbidden(
                "發起轉讓者不得自行核准（職權分離）".into(),
            ));
        }

        let pending = pending_parties(&before, parties);
        if pending.is_empty() {
            return Err(AppError::Conflict(
                "您代表的一方已經同意過，正在等另一方計劃主持人同意".to_string(),
            ));
        }
        for delegation in [pending.from, pending.to]
            .into_iter()
            .flatten()
            .filter_map(|party| party.delegation)
        {
            SignatureService::assert_delegation_still_valid_tx(&mut tx, delegation, user.id)
                .await?;
        }

        let delegation_id = |party: Option<TransferParty>| party?.delegation.map(|d| d.id);
        let updated = sqlx::query_as::<_, AnimalTransfer>(
            r#"
            UPDATE animal_transfers SET
                from_pi_approved_by = CASE WHEN $3 THEN $2 ELSE from_pi_approved_by END,
                from_pi_approved_at = CASE WHEN $3 THEN NOW() ELSE from_pi_approved_at END,
                from_pi_delegation_id = CASE WHEN $3 THEN $4 ELSE from_pi_delegation_id END,
                to_pi_approved_by = CASE WHEN $5 THEN $2 ELSE to_pi_approved_by END,
                to_pi_approved_at = CASE WHEN $5 THEN NOW() ELSE to_pi_approved_at END,
                to_pi_delegation_id = CASE WHEN $5 THEN $6 ELSE to_pi_delegation_id END,
                status = CASE
                    WHEN ($3 OR from_pi_approved_at IS NOT NULL)
                     AND ($5 OR to_pi_approved_at IS NOT NULL OR transfer_type = 'external')
                    THEN 'pi_approved'::animal_transfer_status
                    ELSE status
                END,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(transfer_id)
        .bind(user.id)
        .bind(pending.from.is_some())
        .bind(delegation_id(pending.from))
        .bind(pending.to.is_some())
        .bind(delegation_id(pending.to))
        .fetch_one(&mut *tx)
        .await?;

        let label = |party: Option<TransferParty>, side: &str| {
            party.map(|p| match p.delegation {
                Some(_) => format!("{side}（代理人）"),
                None => side.to_string(),
            })
        };
        let sides: Vec<String> = [label(pending.from, "轉出方"), label(pending.to, "轉入方")]
            .into_iter()
            .flatten()
            .collect();
        let display = format!("PI 同意轉讓：{}", sides.join("、"));
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_APPROVE",
                entity: Some(AuditEntity::new("animal_transfers", transfer_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(transfer_id)).await;
        Ok(updated)
    }

    /// internal 轉讓完成：動物留在本院，直接由計畫 A 進計畫 B。
    ///
    /// status 落到 `in_experiment`、欄位不動。
    async fn apply_internal_completion_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        animal_id: Uuid,
        to_iacuc: &str,
    ) -> Result<()> {
        sqlx::query(
            "UPDATE animals SET iacuc_no = $1, status = 'in_experiment', updated_at = NOW() WHERE id = $2"
        )
        .bind(to_iacuc)
        .bind(animal_id)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// 步驟 5：完成轉讓（將動物分配到新計劃） — Service-driven audit
    ///
    /// 同 tx：UPDATE animals（改 IACUC 與狀態）、UPDATE animal_transfers 轉 completed、log_activity_tx。
    /// 避免中途失敗留下「transfer.completed 但 animal 狀態未更新」的不一致。
    ///
    /// issue #180：本步驟是**唯一**改動 animals.status 的轉讓步驟。
    /// internal → `in_experiment`（進計畫 B）；external → `transferred`（離場終態）。
    pub async fn complete_transfer(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        transfer_id: Uuid,
    ) -> Result<AnimalTransfer> {
        let _ = actor.require_user()?;

        let before = Self::get_transfer(pool, transfer_id).await?;
        Self::require_ownership(&before, &scope)?;

        if before.status != AnimalTransferStatus::PiApproved {
            return Err(AppError::BadRequest(format!(
                "轉讓狀態不正確，需為「PI 已同意」，當前：{}",
                before.status.display_name()
            )));
        }

        let mut tx = pool.begin().await?;

        // 鎖動物列並重驗狀態：發起時要求 `completed`，且 issue #180 起整個簽核期間狀態不變，
        // 所以走到這裡動物應仍是 `completed`。簽核期間若被登記為犧牲／猝死／已轉出，
        // 下面兩個分支的無條件 UPDATE 會把終態覆寫回 `in_experiment` / `transferred`。
        // 鎖順序（動物 → 轉讓）與 `initiate_transfer` 一致。
        let animal_status: AnimalStatus = sqlx::query_scalar(
            "SELECT status FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(before.animal_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        if animal_status != AnimalStatus::Completed {
            return Err(AppError::Conflict(format!(
                "動物狀態已變更為「{}」，無法完成轉讓，請重新載入後再試。",
                animal_status.display_name()
            )));
        }

        if before.transfer_type.as_str() == "external" {
            // `iacuc_no` 維持轉出計畫：動物此後不歸本院管理，在本院的紀錄仍屬原計畫；
            // 去向記在 `animal_transfers.to_institution` / `to_iacuc_no`。
            mark_left(&mut tx, before.animal_id, AnimalStatus::Transferred).await?;
        } else {
            let to_iacuc = before
                .to_iacuc_no
                .as_deref()
                .ok_or_else(|| AppError::BadRequest("未指定目標 IACUC No.".to_string()))?;
            super::AnimalService::ensure_quarantine_done(
                &mut tx,
                &[before.animal_id],
                crate::time::today_taiwan_naive(),
            )
            .await?;
            Self::apply_internal_completion_tx(&mut tx, before.animal_id, to_iacuc).await?;
        }

        // 更新轉讓狀態為完成（#179：WHERE 帶 status 防並發；0 row → Conflict → 整 tx 回滾，
        // 連同上方 animal 更新一併還原）
        let updated = sqlx::query_as::<_, AnimalTransfer>(
            "UPDATE animal_transfers SET status = 'completed', completed_at = NOW(), updated_at = NOW() WHERE id = $1 AND status = 'pi_approved' RETURNING *"
        )
        .bind(transfer_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict("此記錄已被其他人修改，請重新載入後再試。".to_string()))?;

        let display = format!(
            "轉讓完成：{} → {}",
            updated.from_iacuc_no,
            transfer_destination(&updated)
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_COMPLETE",
                entity: Some(AuditEntity::new("animal_transfers", transfer_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(transfer_id)).await;
        Ok(updated)
    }

    /// 拒絕轉讓 — Service-driven audit
    ///
    /// 同 tx：UPDATE animal_transfers → rejected + log_activity_tx。
    /// issue #180 起**無需回滾 animals.status**：發起轉讓本就不改動物狀態，駁回自然是 no-op，
    /// 一併消掉舊版「回復 completed + 補回 pen count」這條容易漏、且與現實不符的回滾路徑。
    pub async fn reject_transfer(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        transfer_id: Uuid,
        req: &RejectTransferRequest,
    ) -> Result<AnimalTransfer> {
        let user = actor.require_user()?;
        let rejected_by = user.id;

        let before = Self::get_transfer(pool, transfer_id).await?;
        Self::require_ownership(&before, &scope)?;

        if before.status == AnimalTransferStatus::Completed
            || before.status == AnimalTransferStatus::Rejected
        {
            return Err(AppError::BadRequest(format!(
                "轉讓已為終態「{}」，無法拒絕",
                before.status.display_name()
            )));
        }

        let mut tx = pool.begin().await?;

        // issue #180：動物狀態與 pen count 於整個轉讓流程中均未被動過，駁回無須回滾。

        // CodeRabbit #1103：WHERE 帶終態排除防並發（TOCTOU）。上方 `before` 是在 tx 之外讀的，
        // 若 `complete_transfer` 於其間先提交，舊版無條件 UPDATE 會把已完成、`completed_at`
        // 已寫入的轉讓覆寫成 rejected。與同檔其餘四步（#179）的樂觀鎖慣例對齊：0 row → Conflict。
        let updated = sqlx::query_as::<_, AnimalTransfer>(
            "UPDATE animal_transfers SET status = 'rejected', rejected_by = $1, rejected_reason = $2, updated_at = NOW() WHERE id = $3 AND status NOT IN ('completed', 'rejected') RETURNING *"
        )
        .bind(rejected_by)
        .bind(&req.reason)
        .bind(transfer_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict("此記錄已被其他人修改，請重新載入後再試。".to_string()))?;

        let display = format!("拒絕轉讓：{}", req.reason);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "TRANSFER_REJECT",
                entity: Some(AuditEntity::new("animal_transfers", transfer_id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&updated))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::AnimalTransfer(transfer_id)).await;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::is_boundary_exempt;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(|c| c.to_string()).collect()
    }

    /// 正式資料庫的管理員代碼是小寫 `admin`。原本比對寫死大寫 `"ADMIN"`，對不上。
    #[test]
    fn lowercase_admin_in_production_db_is_exempt() {
        assert!(is_boundary_exempt(&roles(&["admin"])));
    }

    #[test]
    fn admin_matching_ignores_case_and_covers_system_admin() {
        assert!(is_boundary_exempt(&roles(&["ADMIN"])));
        assert!(is_boundary_exempt(&roles(&["Admin"])));
        assert!(is_boundary_exempt(&roles(&["SYSTEM_ADMIN"])));
    }

    #[test]
    fn experiment_staff_is_exempt() {
        assert!(is_boundary_exempt(&roles(&["EXPERIMENT_STAFF"])));
    }

    #[test]
    fn vet_and_iacuc_roles_stay_exempt() {
        assert!(is_boundary_exempt(&roles(&["VET"])));
        assert!(is_boundary_exempt(&roles(&["IACUC_STAFF"])));
        assert!(is_boundary_exempt(&roles(&["IACUC_CHAIR"])));
    }

    /// 其他角色維持受限；`ADMIN_STAFF`（行政人員）名字像 admin 但不是管理員，不能被前綴比對放行。
    #[test]
    fn other_roles_remain_restricted() {
        for code in [
            "PI",
            "CLIENT",
            "DIRECTOR",
            "REVIEWER",
            "ADMIN_STAFF",
            "WAREHOUSE_MANAGER",
            "QAU",
            "GUEST",
        ] {
            assert!(!is_boundary_exempt(&roles(&[code])), "{} 應維持受限", code);
        }
    }

    #[test]
    fn empty_roles_are_restricted() {
        assert!(!is_boundary_exempt(&[]));
    }

    /// 多重角色：只要其中一個不受限就不受限（例如同時是 PI 與試驗工作人員）。
    #[test]
    fn any_exempt_role_among_several_is_enough() {
        assert!(is_boundary_exempt(&roles(&["PI", "EXPERIMENT_STAFF"])));
        assert!(!is_boundary_exempt(&roles(&["PI", "CLIENT"])));
    }
}
