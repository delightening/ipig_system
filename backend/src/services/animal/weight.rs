use chrono::{DateTime, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, AnimalStatus, AnimalWeight, AnimalWeightResponse,
        CreateWeightRequest, UpdateWeightRequest,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, IdempotencyService, IdempotentOperation, IdempotentRequest,
    },
    AppError, Result,
};

pub struct AnimalWeightService;

impl AnimalWeightService {
    // ============================================
    // 體重紀錄
    // ============================================

    /// 取得體重紀錄列表（排除已刪除，支援資料隔離）
    pub async fn list(
        pool: &PgPool,
        animal_id: Uuid,
        after: Option<DateTime<Utc>>,
    ) -> Result<Vec<AnimalWeightResponse>> {
        let weights = sqlx::query_as::<_, AnimalWeightResponse>(
            r#"
            SELECT
                w.id, w.animal_id, w.measure_date, w.weight,
                w.created_by, u.display_name as created_by_name, w.created_at
            FROM animal_weights w
            LEFT JOIN users u ON w.created_by = u.id
            WHERE w.animal_id = $1 AND w.deleted_at IS NULL
              AND ($2::timestamptz IS NULL OR w.created_at > $2)
            ORDER BY w.measure_date DESC
            "#,
        )
        .bind(animal_id)
        .bind(after)
        .fetch_all(pool)
        .await?;

        Ok(weights)
    }

    /// N+1 修復：一次撈多隻動物的體重紀錄，供專案層級匯出／列印使用。
    /// 回傳已依 `animal_id` 排序，呼叫端自行分組。
    pub async fn list_for_animals(
        pool: &PgPool,
        animal_ids: &[Uuid],
    ) -> Result<Vec<AnimalWeightResponse>> {
        let weights = sqlx::query_as::<_, AnimalWeightResponse>(
            r#"
            SELECT
                w.id, w.animal_id, w.measure_date, w.weight,
                w.created_by, u.display_name as created_by_name, w.created_at
            FROM animal_weights w
            LEFT JOIN users u ON w.created_by = u.id
            WHERE w.animal_id = ANY($1::uuid[]) AND w.deleted_at IS NULL
            ORDER BY w.animal_id, w.measure_date DESC
            "#,
        )
        .bind(animal_ids)
        .fetch_all(pool)
        .await?;

        Ok(weights)
    }

    /// 建立體重紀錄 — Service-driven audit
    ///
    /// Actor 政策：接受 User（一般建立）與 System（animal create 初始體重 /
    /// batch import）。Anonymous 拒絕。`created_by` 依 actor 取值：User → user.id；
    /// System → SYSTEM_USER_ID 常數。
    pub async fn create(
        pool: &PgPool,
        actor: &ActorContext,
        animal_id: Uuid,
        req: &CreateWeightRequest,
        idempotency: Option<&IdempotentRequest>,
    ) -> Result<AnimalWeight> {
        let created_by = Self::creator(actor)?;

        if req.enforce_active {
            let status: Option<AnimalStatus> = sqlx::query_scalar(
                "SELECT status FROM animals WHERE id = $1 AND deleted_at IS NULL",
            )
            .bind(animal_id)
            .fetch_optional(pool)
            .await?;
            Self::ensure_active(status, req)?;
        }

        let mut tx = pool.begin().await?;

        let id = Uuid::new_v4();
        if let Some(existing) = IdempotencyService::claim_tx(
            &mut tx,
            created_by,
            IdempotentOperation::WeightCreate,
            idempotency,
            id,
        )
        .await?
        {
            tx.rollback().await?;
            return sqlx::query_as("SELECT * FROM animal_weights WHERE id = $1")
                .bind(existing)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| AppError::NotFound("體重紀錄不存在".into()));
        }

        let weight = Self::insert_tx(&mut tx, actor, animal_id, req, id, created_by).await?;
        tx.commit().await?;
        Ok(weight)
    }

    /// 批次匯入用：同一隻動物已有相同日期、相同體重的紀錄時不再新增，回傳 `None`。
    ///
    /// 讓同一份檔案重複匯入（或上次匯到一半、改好錯誤列再匯一次）不會多出紀錄。
    /// 先鎖動物列，兩份檔案同時匯入時才不會都看到「沒有」而各寫一筆。
    pub async fn create_unless_recorded(
        pool: &PgPool,
        actor: &ActorContext,
        animal_id: Uuid,
        req: &CreateWeightRequest,
    ) -> Result<Option<AnimalWeight>> {
        let created_by = Self::creator(actor)?;

        let mut tx = pool.begin().await?;
        let status: Option<AnimalStatus> = sqlx::query_scalar(
            "SELECT status FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(animal_id)
        .fetch_optional(&mut *tx)
        .await?;

        // 轉成欄位的精度再比，否則檔案裡的 25.04 永遠對不到存成 25.0 的紀錄。
        let recorded: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM animal_weights
                WHERE animal_id = $1 AND measure_date = $2
                  AND weight = $3::numeric(5,1) AND deleted_at IS NULL
            )
            "#,
        )
        .bind(animal_id)
        .bind(req.measure_date)
        .bind(req.weight)
        .fetch_one(&mut *tx)
        .await?;
        if recorded {
            return Ok(None);
        }

        Self::ensure_active(status, req)?;
        let weight =
            Self::insert_tx(&mut tx, actor, animal_id, req, Uuid::new_v4(), created_by).await?;
        tx.commit().await?;
        Ok(Some(weight))
    }

    fn creator(actor: &ActorContext) -> Result<Uuid> {
        // Gemini PR #169 建議：用 ActorContext::actor_user_id() 簡化，
        // None 即 Anonymous（無權建立體重紀錄）。
        actor
            .actor_user_id()
            .ok_or_else(|| AppError::Forbidden("建立體重紀錄須由已登入使用者或系統觸發".into()))
    }

    /// 存活防呆（僅匯入體重路徑啟用）：只允許為「場內存活」動物登錄體重
    /// （排除已死亡／已轉讓／已刪除），作為繞過前端時的防線。詳情頁單筆登錄
    /// 不送 enforce_active，故放行死亡動物補登最後體重。
    /// `status` 由呼叫端以 deleted_at IS NULL 查得：查無（不存在或已刪除）即視為動物不存在。
    fn ensure_active(status: Option<AnimalStatus>, req: &CreateWeightRequest) -> Result<()> {
        if !req.enforce_active {
            return Ok(());
        }
        let status = status.ok_or_else(|| AppError::NotFound("動物不存在或已刪除".into()))?;
        if !status.is_active_in_facility() {
            return Err(AppError::BadRequest(
                "無法為已死亡或已轉讓的動物登錄體重".into(),
            ));
        }
        Ok(())
    }

    /// 寫入體重與稽核紀錄；由呼叫端提交。
    async fn insert_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        animal_id: Uuid,
        req: &CreateWeightRequest,
        id: Uuid,
        created_by: Uuid,
    ) -> Result<AnimalWeight> {
        let weight = sqlx::query_as::<_, AnimalWeight>(
            r#"
            INSERT INTO animal_weights (id, animal_id, measure_date, weight, created_by, created_at)
            VALUES ($1, $2, $3, $4, $5, NOW())
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(animal_id)
        .bind(req.measure_date)
        .bind(req.weight)
        .bind(created_by)
        .fetch_one(&mut **tx)
        .await?;

        let display = format!(
            "animal {} @ {}: {}kg",
            weight.animal_id, weight.measure_date, weight.weight
        );
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "WEIGHT_CREATE",
                entity: Some(AuditEntity::new("animal_weight", weight.id, &display)),
                data_diff: Some(DataDiff::create_only(&weight)),
                request_context: None,
            },
        )
        .await?;

        Ok(weight)
    }

    /// 更新體重紀錄 — Service-driven audit
    pub async fn update(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateWeightRequest,
    ) -> Result<AnimalWeight> {
        let mut tx = pool.begin().await?;
        let after = Self::update_tx(&mut tx, actor, id, req).await?;
        tx.commit().await?;
        Ok(after)
    }

    /// 在呼叫端的交易內更新體重紀錄並留稽核。
    pub(crate) async fn update_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateWeightRequest,
    ) -> Result<AnimalWeight> {
        actor.require_user()?;

        let before = sqlx::query_as::<_, AnimalWeight>(
            "SELECT * FROM animal_weights WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| AppError::NotFound("體重紀錄不存在".into()))?;

        let after = sqlx::query_as::<_, AnimalWeight>(
            r#"
            UPDATE animal_weights SET
                measure_date = COALESCE($2, measure_date),
                weight = COALESCE($3, weight)
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(req.measure_date)
        .bind(req.weight)
        .fetch_one(&mut **tx)
        .await?;

        let display = format!(
            "animal {} @ {}: {}kg",
            after.animal_id, after.measure_date, after.weight
        );
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "WEIGHT_UPDATE",
                entity: Some(AuditEntity::new("animal_weight", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        Ok(after)
    }

    /// 軟刪除體重紀錄（含刪除原因）— Service-driven audit
    ///
    /// GLP 合規：刪除原因寫入 change_reasons 與 animal_weights.deletion_reason，
    /// 並同 tx 寫 audit（event_type 含 RETROACTIVE 尾綴表示含原因）。
    pub async fn soft_delete_with_reason(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        reason: &str,
    ) -> Result<()> {
        let user = actor.require_user()?;
        let deleted_by = user.id;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, AnimalWeight>(
            "SELECT * FROM animal_weights WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("體重紀錄不存在".into()))?;

        sqlx::query(
            r#"
            INSERT INTO change_reasons (entity_type, entity_id, change_type, reason, changed_by)
            VALUES ('weight', $1::text, 'DELETE', $2, $3)
            "#,
        )
        .bind(id.to_string())
        .bind(reason)
        .bind(deleted_by)
        .execute(&mut *tx)
        .await?;

        let after = sqlx::query_as::<_, AnimalWeight>(
            r#"
            UPDATE animal_weights SET
                deleted_at = NOW(),
                deletion_reason = $2,
                deleted_by = $3
            WHERE id = $1 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(reason)
        .bind(deleted_by)
        .fetch_one(&mut *tx)
        .await?;

        let display = format!(
            "animal {} @ {}: {}kg — {}",
            before.animal_id, before.measure_date, before.weight, reason
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "WEIGHT_SOFT_DELETE",
                entity: Some(AuditEntity::new("animal_weight", before.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }
}
