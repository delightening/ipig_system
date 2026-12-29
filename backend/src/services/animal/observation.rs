use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::{AnimalMedicalService, AnimalService};
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, AnimalObservation, CreateObservationRequest, ObservationListItem,
        RecordType, ReviewEmergencyMedicationRequest, UpdateObservationRequest,
    },
    services::{
        access,
        audit::{ActivityLogEntry, AuditEntity},
        refresh_stage_todos, AuditService, Created, IdempotencyService, IdempotentOperation,
        IdempotentRequest, SignatureService, StageEntity,
    },
    utils::jsonb_validation::{validate_equipment_used, validate_treatments},
    AppError, Result,
};

pub struct AnimalObservationService;

impl AnimalObservationService {
    // ============================================
    // 觀察試驗紀錄
    // ============================================

    /// 取得觀察紀錄列表（排除已刪除，支援資料隔離）
    pub async fn list(
        pool: &PgPool,
        animal_id: Uuid,
        after: Option<DateTime<Utc>>,
    ) -> Result<Vec<AnimalObservation>> {
        let observations = sqlx::query_as::<_, AnimalObservation>(
            r#"SELECT o.*, u.display_name as created_by_name, r.display_name as reviewed_by_name
               FROM animal_observations o
               LEFT JOIN users u ON o.created_by = u.id
               LEFT JOIN users r ON o.reviewed_by = r.id
               WHERE o.animal_id = $1 AND o.deleted_at IS NULL AND ($2::timestamptz IS NULL OR o.created_at > $2)
               ORDER BY o.event_date DESC"#
        )
        .bind(animal_id)
        .bind(after)
        .fetch_all(pool)
        .await?;

        Ok(observations)
    }

    /// N+1 修復：一次撈多隻動物的觀察紀錄，供專案層級匯出／列印使用。
    /// 回傳已依 `animal_id` 排序，呼叫端自行分組。
    pub async fn list_for_animals(
        pool: &PgPool,
        animal_ids: &[Uuid],
    ) -> Result<Vec<AnimalObservation>> {
        let observations = sqlx::query_as::<_, AnimalObservation>(
            r#"SELECT o.*, u.display_name as created_by_name
               FROM animal_observations o
               LEFT JOIN users u ON o.created_by = u.id
               WHERE o.animal_id = ANY($1::uuid[]) AND o.deleted_at IS NULL
               ORDER BY o.animal_id, o.event_date DESC"#,
        )
        .bind(animal_ids)
        .fetch_all(pool)
        .await?;

        Ok(observations)
    }

    /// 取得觀察紀錄列表（含獸醫師建議數量，支援資料隔離）
    pub async fn list_with_recommendations(
        pool: &PgPool,
        scope: access::Scoped<access::AnimalRead>,
        after: Option<DateTime<Utc>>,
    ) -> Result<Vec<ObservationListItem>> {
        let animal_id = scope.id();
        let observations = sqlx::query_as::<_, ObservationListItem>(
            r#"
            SELECT 
                o.id, o.animal_id, o.event_date, o.record_type, o.content,
                o.no_medication_needed, o.vet_read, o.vet_read_at,
                o.created_by, o.created_at
            FROM animal_observations o
            WHERE o.animal_id = $1 AND o.deleted_at IS NULL AND ($2::timestamptz IS NULL OR o.created_at > $2)
            ORDER BY o.event_date DESC
            "#
        )
        .bind(animal_id)
        .bind(after)
        .fetch_all(pool)
        .await?;

        Ok(observations)
    }

    /// 取得單一觀察紀錄
    pub async fn get_by_id(pool: &PgPool, id: Uuid) -> Result<AnimalObservation> {
        let observation = sqlx::query_as::<_, AnimalObservation>(
            "SELECT * FROM animal_observations WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("Observation not found".to_string()))?;

        Ok(observation)
    }

    /// 建立觀察紀錄 — Service-driven audit
    pub async fn create(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalRead>,
        req: &CreateObservationRequest,
        idempotency: Option<&IdempotentRequest>,
    ) -> Result<Created<AnimalObservation>> {
        let animal_id = scope.id();
        let user = actor.require_user()?;
        let created_by = user.id;

        // 計畫前置需求：試驗性觀察屬 AUP 管制範圍，須先指派計畫；異常/一般觀察免計畫
        if req.record_type == RecordType::Experiment {
            access::require_animal_has_protocol(pool, animal_id).await?;
        }

        // 驗證 JSONB 欄位結構
        if let Some(ref eq) = req.equipment_used {
            validate_equipment_used(eq)?;
        }
        if let Some(ref tr) = req.treatments {
            validate_treatments(tr)?;
        }

        // 如果是緊急給藥，設定狀態為 pending_review
        let emergency_status = if req.is_emergency {
            Some("pending_review".to_string())
        } else {
            None
        };

        // H5：audit display 帶 IACUC + 耳號（與 surgery / blood_test 一致）
        let animal = AnimalService::get_by_id(pool, animal_id).await?;

        let mut tx = pool.begin().await?;

        let id = Uuid::new_v4();
        if let Some(existing) = IdempotencyService::claim_tx(
            &mut tx,
            created_by,
            IdempotentOperation::ObservationCreate,
            idempotency,
            id,
        )
        .await?
        {
            tx.rollback().await?;
            return Ok(Created::replayed(Self::get_by_id(pool, existing).await?));
        }

        let observation = sqlx::query_as::<_, AnimalObservation>(
            r#"
            INSERT INTO animal_observations (
                id, animal_id, event_date, record_type, equipment_used, anesthesia_start,
                anesthesia_end, content, no_medication_needed, treatments, remark,
                is_emergency, emergency_status, emergency_reason,
                created_by, created_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, NOW(), NOW())
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(animal_id)
        .bind(req.event_date)
        .bind(req.record_type)
        .bind(&req.equipment_used)
        .bind(req.anesthesia_start)
        .bind(req.anesthesia_end)
        .bind(&req.content)
        .bind(req.no_medication_needed)
        .bind(&req.treatments)
        .bind(&req.remark)
        .bind(req.is_emergency)
        .bind(&emergency_status)
        .bind(&req.emergency_reason)
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!(
            "[{}] {} @ {}: {:?}",
            iacuc, animal.ear_tag, observation.event_date, observation.record_type
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "OBSERVATION_CREATE",
                entity: Some(AuditEntity::new(
                    "animal_observation",
                    observation.id,
                    &display,
                )),
                data_diff: Some(DataDiff::create_only(&observation)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        if observation.is_emergency == Some(true) {
            refresh_stage_todos(pool, StageEntity::EmergencyMedication(observation.id)).await;
        }
        Ok(Created::new(observation))
    }

    /// 更新觀察紀錄 — Service-driven audit
    ///
    /// 注意：`save_record_version` 目前接 `&PgPool`（GLP 強制版本歷史）。若改 tx 版
    /// 需調整 `AnimalMedicalService`；本 PR 暫以 pool 版本使用，接受版本歷史寫入
    /// 不在 tx 內的輕微風險（失敗僅丟失該版本歷史，主流程繼續 — 與 R26-8 同類
    /// 待進一步 tx 化）。audit log 仍在 tx 內，符合 R26 DoD-1。
    pub async fn update(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalRead>,
        id: Uuid,
        req: &UpdateObservationRequest,
    ) -> Result<AnimalObservation> {
        let user = actor.require_user()?;
        let updated_by = user.id;

        // 驗證 JSONB 欄位結構
        if let Some(ref eq) = req.equipment_used {
            validate_equipment_used(eq)?;
        }
        if let Some(ref tr) = req.treatments {
            validate_treatments(tr)?;
        }

        // C1 (GLP) fail-fast：簽章後鎖定的記錄拒絕修改
        SignatureService::ensure_not_locked_uuid(pool, "observation", id).await?;

        // 先取得原始紀錄用於版本歷史（在 tx 外查詢，pool read OK）
        let before = Self::get_by_id(pool, id).await?;
        // R75 歸屬約束：紀錄須屬於已授權的動物（service 層自我強制）
        if before.animal_id != scope.id() {
            return Err(AppError::Forbidden("此觀察紀錄不屬於已授權的動物".into()));
        }

        // H5：audit display 帶 IACUC + 耳號
        let animal = AnimalService::get_by_id(pool, before.animal_id).await?;

        // 保存版本歷史（目前 pool-based；tx 化歸 R26-8）
        AnimalMedicalService::save_record_version(pool, "observation", id, &before, updated_by)
            .await?;

        let mut tx = pool.begin().await?;

        // C1 atomic：tx 內以 FOR UPDATE 再次驗證，避免 fail-fast 與 UPDATE 之間的 race
        SignatureService::ensure_not_locked_uuid_tx(&mut tx, "observation", id).await?;

        let after = sqlx::query_as::<_, AnimalObservation>(
            r#"
            UPDATE animal_observations SET
                event_date = COALESCE($2, event_date),
                record_type = COALESCE($3, record_type),
                equipment_used = COALESCE($4, equipment_used),
                anesthesia_start = COALESCE($5, anesthesia_start),
                anesthesia_end = COALESCE($6, anesthesia_end),
                content = COALESCE($7, content),
                no_medication_needed = COALESCE($8, no_medication_needed),
                treatments = COALESCE($9, treatments),
                remark = COALESCE($10, remark),
                -- 緊急給藥改過內容就要重新追認；先前的追認結果留在操作紀錄
                emergency_status = CASE WHEN is_emergency THEN 'pending_review' ELSE emergency_status END,
                reviewed_by = CASE WHEN is_emergency THEN NULL ELSE reviewed_by END,
                reviewed_at = CASE WHEN is_emergency THEN NULL ELSE reviewed_at END,
                emergency_review_note = CASE WHEN is_emergency THEN NULL ELSE emergency_review_note END,
                version = version + 1,
                updated_at = NOW()
            WHERE id = $1 AND deleted_at IS NULL
              AND ($11::INT IS NULL OR version = $11)
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(req.event_date)
        .bind(req.record_type)
        .bind(&req.equipment_used)
        .bind(req.anesthesia_start)
        .bind(req.anesthesia_end)
        .bind(&req.content)
        .bind(req.no_medication_needed)
        .bind(&req.treatments)
        .bind(&req.remark)
        .bind(req.version)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::Conflict("觀察紀錄已被其他使用者修改，請重新載入後再試".into()))?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!(
            "[{}] {} @ {}: {:?}",
            iacuc, animal.ear_tag, after.event_date, after.record_type
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "OBSERVATION_UPDATE",
                entity: Some(AuditEntity::new("animal_observation", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        if after.is_emergency == Some(true) {
            refresh_stage_todos(pool, StageEntity::EmergencyMedication(id)).await;
        }
        Ok(after)
    }

    /// 軟刪除觀察紀錄（含刪除原因）— Service-driven audit (GLP 合規)
    pub async fn soft_delete_with_reason(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalRead>,
        id: Uuid,
        reason: &str,
    ) -> Result<()> {
        let user = actor.require_user()?;
        let deleted_by = user.id;

        // C1 (GLP) fail-fast：簽章後鎖定的觀察紀錄拒絕刪除（與 update / 其他 service
        // soft_delete 對齊雙層守衛 pattern：避免空開 tx + 取 row lock 才被擋下）
        SignatureService::ensure_not_locked_uuid(pool, "observation", id).await?;

        // H5（Gemini #209 High）：先在 tx 外查 animal info，避免在 tx 持有連線的
        // 同時呼叫 AnimalService::get_by_id 觸發 connection pool deadlock
        // （tx 用一條連線，get_by_id 又取另一條連線；pool 滿時互等）。
        // 取得 preview snapshot 不必在 tx 內；FOR UPDATE 權威檢查仍在後續 tx 內做。
        let preview = sqlx::query_as::<_, AnimalObservation>(
            "SELECT * FROM animal_observations WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| AppError::NotFound("觀察紀錄不存在或已刪除".into()))?;
        // R75 歸屬約束：紀錄須屬於已授權的動物（service 層自我強制）
        if preview.animal_id != scope.id() {
            return Err(AppError::Forbidden("此觀察紀錄不屬於已授權的動物".into()));
        }
        let animal = AnimalService::get_by_id(pool, preview.animal_id).await?;

        let mut tx = pool.begin().await?;

        // C1 atomic：拒絕刪除已鎖定（已簽章）記錄
        SignatureService::ensure_not_locked_uuid_tx(&mut tx, "observation", id).await?;

        // SELECT FOR UPDATE 取 before；同時守門防止重複刪除（authoritative check）
        let before = sqlx::query_as::<_, AnimalObservation>(
            "SELECT * FROM animal_observations WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("觀察紀錄不存在或已刪除".into()))?;

        // 記錄到 change_reasons 表
        sqlx::query(
            r#"
            INSERT INTO change_reasons (entity_type, entity_id, change_type, reason, changed_by)
            VALUES ('observation', $1::text, 'DELETE', $2, $3)
            "#,
        )
        .bind(id.to_string())
        .bind(reason)
        .bind(deleted_by)
        .execute(&mut *tx)
        .await?;

        // 軟刪除（更新 deleted_at 而非硬刪除）
        let after = sqlx::query_as::<_, AnimalObservation>(
            r#"
            UPDATE animal_observations SET
                deleted_at = NOW(),
                deletion_reason = $2,
                deleted_by = $3,
                updated_at = NOW()
            WHERE id = $1 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(reason)
        .bind(deleted_by)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!(
            "[{}] {} @ {}: {:?} — {}",
            iacuc, animal.ear_tag, before.event_date, before.record_type, reason
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "OBSERVATION_DELETE",
                entity: Some(AuditEntity::new("animal_observation", before.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        if before.is_emergency == Some(true) {
            refresh_stage_todos(pool, StageEntity::EmergencyMedication(id)).await;
        }
        Ok(())
    }

    /// 複製觀察紀錄
    pub async fn copy(
        pool: &PgPool,
        scope: access::Scoped<access::AnimalWrite>,
        source_id: Uuid,
        created_by: Uuid,
        idempotency: Option<&IdempotentRequest>,
    ) -> Result<AnimalObservation> {
        let animal_id = scope.id();
        let source = Self::get_by_id(pool, source_id).await?;

        let mut tx = pool.begin().await?;

        let id = Uuid::new_v4();
        if let Some(existing) = IdempotencyService::claim_tx(
            &mut tx,
            created_by,
            IdempotentOperation::ObservationCopy,
            idempotency,
            id,
        )
        .await?
        {
            tx.rollback().await?;
            return Self::get_by_id(pool, existing).await;
        }

        let observation = sqlx::query_as::<_, AnimalObservation>(
            r#"
            INSERT INTO animal_observations (
                animal_id, event_date, record_type, equipment_used, anesthesia_start,
                anesthesia_end, content, no_medication_needed, treatments, remark,
                created_by, created_at, updated_at, id
            )
            VALUES ($1, $11, $2, $3, $4, $5, $6, $7, $8, $9, $10, NOW(), NOW(), $12)
            RETURNING *
            "#,
        )
        .bind(animal_id)
        .bind(source.record_type)
        .bind(&source.equipment_used)
        .bind(source.anesthesia_start)
        .bind(source.anesthesia_end)
        .bind(&source.content)
        .bind(source.no_medication_needed)
        .bind(&source.treatments)
        .bind(&source.remark)
        .bind(created_by)
        .bind(crate::time::today_taiwan_naive())
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;

        Ok(observation)
    }

    /// 獸醫追認或退回緊急給藥 — Service-driven audit
    pub async fn review_emergency(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalRead>,
        id: Uuid,
        req: &ReviewEmergencyMedicationRequest,
    ) -> Result<AnimalObservation> {
        let reviewer = actor.require_user()?.id;
        let note = req.note.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if !req.approved && note.is_none() {
            return Err(AppError::Validation("退回時請填寫原因".into()));
        }
        let animal = AnimalService::get_by_id(pool, scope.id()).await?;

        let mut tx = pool.begin().await?;
        SignatureService::ensure_not_locked_uuid_tx(&mut tx, "observation", id).await?;
        let before = sqlx::query_as::<_, AnimalObservation>(
            "SELECT * FROM animal_observations WHERE id = $1 AND animal_id = $2 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .bind(scope.id())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("觀察紀錄不存在或已刪除".into()))?;
        if before.emergency_status.as_deref() != Some("pending_review") {
            return Err(AppError::Conflict("這筆紀錄不是待追認的緊急給藥".into()));
        }
        if let Some(recorder) = before.created_by {
            access::assert_not_self_approval(recorder, reviewer, "不可追認自己登錄的緊急給藥")?;
        }

        let after = sqlx::query_as::<_, AnimalObservation>(
            r#"
            UPDATE animal_observations SET
                emergency_status = $2,
                reviewed_by = $3,
                reviewed_at = NOW(),
                emergency_review_note = $4,
                version = version + 1,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(if req.approved { "approved" } else { "rejected" })
        .bind(reviewer)
        .bind(note)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!("[{}] {} @ {}", iacuc, animal.ear_tag, after.event_date);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: if req.approved {
                    "EMERGENCY_MEDICATION_APPROVE"
                } else {
                    "EMERGENCY_MEDICATION_REJECT"
                },
                entity: Some(AuditEntity::new("animal_observation", id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;
        if let Some(recorder) = after.created_by {
            crate::services::NotificationService::notify_emergency_review_result_tx(
                &mut tx,
                recorder,
                animal.id,
                &animal.ear_tag,
                req.approved,
                note,
            )
            .await?;
        }

        tx.commit().await?;
        refresh_stage_todos(pool, StageEntity::EmergencyMedication(id)).await;
        Ok(after)
    }

    /// 標記觀察紀錄獸醫師已讀
    pub async fn mark_vet_read(
        pool: &PgPool,
        scope: access::Scoped<access::AnimalWrite>,
        id: Uuid,
        vet_user_id: Uuid,
    ) -> Result<()> {
        // 更新紀錄本身（R75 歸屬約束：限已授權動物所屬的觀察紀錄）
        let rows = sqlx::query(
            "UPDATE animal_observations SET vet_read = true, vet_read_at = NOW(), updated_at = NOW() WHERE id = $1 AND animal_id = $2"
        )
        .bind(id)
        .bind(scope.id())
        .execute(pool)
        .await?
        .rows_affected();
        // 0 rows = 紀錄不存在或不屬於已授權動物；不寫已讀歷史（避免孤兒 / FK 違規）
        if rows == 0 {
            return Err(AppError::NotFound("觀察紀錄不存在".to_string()));
        }

        // 記錄已讀歷史
        sqlx::query(
            r#"
            INSERT INTO observation_vet_reads (observation_id, vet_user_id, read_at)
            VALUES ($1, $2, NOW())
            ON CONFLICT (observation_id, vet_user_id) DO UPDATE SET read_at = NOW()
            "#,
        )
        .bind(id)
        .bind(vet_user_id)
        .execute(pool)
        .await?;

        Ok(())
    }
}
