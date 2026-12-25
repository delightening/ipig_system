// QA 計畫管理 Service（稽查報告、不符合事項、SOP 文件、稽查排程）

use chrono::Datelike;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    error::AppError,
    middleware::ActorContext,
    models::{
        audit_diff::{AuditRedact, DataDiff},
        CreateCapaRequest, CreateInspectionRequest, CreateNcRequest, CreateScheduleRequest,
        CreateSopRequest, InspectionQuery, NcDetail, NcQuery, QaAuditSchedule, QaCapa,
        QaInspection, QaInspectionAudit, QaInspectionDetail, QaInspectionWithInspector,
        QaNonConformance, QaNonConformanceWithDetails, QaScheduleDetail, QaSopDocumentWithAck,
        ScheduleQuery, SopQuery, UpdateCapaRequest, UpdateInspectionRequest, UpdateNcRequest,
        UpdateScheduleItemRequest, UpdateScheduleRequest, UpdateSopRequest,
    },
    repositories::qa_plan as repo,
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    Result,
};

pub struct QaPlanService;

/// 寫入一筆品保操作紀錄；與資料變更同一個 tx，兩者一起成功或一起取消。
async fn log_qa_tx<T: serde::Serialize + AuditRedact>(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    event_type: &'static str,
    entity: AuditEntity<'_>,
    before: Option<&T>,
    after: Option<&T>,
) -> Result<()> {
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "QA",
            event_type,
            entity: Some(entity),
            data_diff: Some(DataDiff::compute(before, after)),
            request_context: None,
        },
    )
    .await?;
    Ok(())
}

/// 編號以「現有筆數 + 1」產生，同一類編號的取號與寫入須序列化，否則會撞號。
async fn lock_numbering(conn: &mut sqlx::PgConnection, key: &'static str) -> Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(key)
        .execute(conn)
        .await?;
    Ok(())
}

impl QaPlanService {
    // ============================================================
    // 稽查報告
    // ============================================================

    pub async fn list_inspections(
        pool: &PgPool,
        params: &InspectionQuery,
    ) -> Result<Vec<QaInspectionWithInspector>> {
        repo::find_inspections(pool, params).await
    }

    pub async fn get_inspection(pool: &PgPool, id: Uuid) -> Result<QaInspectionDetail> {
        let inspection = repo::find_inspection_by_id(pool, id)
            .await?
            .ok_or(AppError::NotFound("稽查報告不存在".into()))?;

        let items = repo::find_inspection_items(pool, id).await?;

        Ok(QaInspectionDetail { inspection, items })
    }

    pub async fn create_inspection(
        pool: &PgPool,
        actor: &ActorContext,
        payload: &CreateInspectionRequest,
    ) -> Result<QaInspectionDetail> {
        let inspector_id = actor.require_user()?.id;
        let inspection_type = format!("{:?}", payload.inspection_type).to_lowercase();

        let mut tx = pool.begin().await?;
        let number = Self::generate_inspection_number(&mut tx).await?;
        let inspection = repo::insert_inspection(
            &mut *tx,
            &number,
            &payload.title,
            &inspection_type,
            payload.inspection_date,
            inspector_id,
            payload.related_entity_type.as_deref(),
            payload.related_entity_id,
            payload.findings.as_deref(),
            payload.conclusion.as_deref(),
        )
        .await?;
        let id = inspection.id;
        repo::insert_inspection_items(&mut tx, id, &payload.items).await?;

        let after = Self::inspection_audit(&mut tx, inspection).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_INSPECTION_CREATE",
            AuditEntity::new("qa_inspection", id, &number),
            None,
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Self::get_inspection(pool, id).await
    }

    pub async fn update_inspection(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateInspectionRequest,
    ) -> Result<QaInspectionDetail> {
        let mut tx = pool.begin().await?;
        let existing = repo::lock_inspection(&mut *tx, id)
            .await?
            .ok_or(AppError::NotFound("稽查報告不存在".into()))?;
        let before = Self::inspection_audit(&mut tx, existing).await?;

        let updated = repo::update_inspection(&mut *tx, id, payload).await?;
        if let Some(items) = &payload.items {
            repo::delete_inspection_items(&mut *tx, id).await?;
            repo::insert_inspection_items(&mut tx, id, items).await?;
        }

        let after = Self::inspection_audit(&mut tx, updated).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_INSPECTION_UPDATE",
            AuditEntity::new("qa_inspection", id, &after.inspection.inspection_number),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Self::get_inspection(pool, id).await
    }

    async fn inspection_audit(
        conn: &mut sqlx::PgConnection,
        inspection: QaInspection,
    ) -> Result<QaInspectionAudit> {
        let items = repo::find_inspection_items(conn, inspection.id).await?;
        Ok(QaInspectionAudit {
            inspection,
            items: items.into_iter().map(Into::into).collect(),
        })
    }

    async fn generate_inspection_number(conn: &mut sqlx::PgConnection) -> Result<String> {
        lock_numbering(conn, crate::constants::QA_INSPECTION_NUMBERING_LOCK_KEY).await?;
        let year = chrono::Utc::now().year();
        let count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM qa_inspections WHERE EXTRACT(YEAR FROM created_at) = $1",
        )
        .bind(year)
        .fetch_one(conn)
        .await?;

        Ok(format!("QAI-{year}-{:04}", count.0 + 1))
    }

    // ============================================================
    // 不符合事項
    // ============================================================

    pub async fn list_non_conformances(
        pool: &PgPool,
        params: &NcQuery,
    ) -> Result<Vec<QaNonConformanceWithDetails>> {
        repo::find_non_conformances(pool, params).await
    }

    pub async fn get_non_conformance(pool: &PgPool, id: Uuid) -> Result<NcDetail> {
        let nc = repo::find_nc_by_id(pool, id)
            .await?
            .ok_or(AppError::NotFound("不符合事項不存在".into()))?;

        let capa = repo::find_capa_by_nc(pool, id).await?;

        Ok(NcDetail { nc, capa })
    }

    pub async fn create_non_conformance(
        pool: &PgPool,
        actor: &ActorContext,
        payload: &CreateNcRequest,
    ) -> Result<NcDetail> {
        let created_by = actor.require_user()?.id;
        let mut tx = pool.begin().await?;
        let nc = Self::insert_nc_tx(&mut tx, payload, None, created_by).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "NC_CREATE",
            AuditEntity::new("qa_non_conformance", nc.id, &nc.nc_number),
            None,
            Some(&nc),
        )
        .await?;
        tx.commit().await?;

        Self::get_non_conformance(pool, nc.id).await
    }

    /// 取號並寫入不符合事項；供其他模組在自己的 tx 內開立（例如校正不合格）。
    pub(crate) async fn insert_nc_tx(
        conn: &mut sqlx::PgConnection,
        payload: &CreateNcRequest,
        related_calibration_id: Option<Uuid>,
        created_by: Uuid,
    ) -> Result<QaNonConformance> {
        let number = Self::generate_nc_number(conn).await?;
        repo::insert_non_conformance(conn, &number, payload, related_calibration_id, created_by)
            .await
    }

    pub async fn update_non_conformance(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateNcRequest,
    ) -> Result<NcDetail> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_non_conformance(&mut *tx, id)
            .await?
            .ok_or(AppError::NotFound("不符合事項不存在".into()))?;
        let after = repo::update_non_conformance(&mut *tx, id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "NC_UPDATE",
            AuditEntity::new("qa_non_conformance", id, &after.nc_number),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Self::get_non_conformance(pool, id).await
    }

    pub async fn create_capa(
        pool: &PgPool,
        actor: &ActorContext,
        nc_id: Uuid,
        payload: &CreateCapaRequest,
    ) -> Result<QaCapa> {
        let mut tx = pool.begin().await?;
        let nc = repo::lock_non_conformance(&mut *tx, nc_id)
            .await?
            .ok_or(AppError::NotFound("不符合事項不存在".into()))?;
        let capa = repo::insert_capa(&mut *tx, nc_id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "CAPA_CREATE",
            AuditEntity::new("qa_capa", capa.id, &nc.nc_number),
            None,
            Some(&capa),
        )
        .await?;
        tx.commit().await?;

        Ok(capa)
    }

    pub async fn update_capa(
        pool: &PgPool,
        actor: &ActorContext,
        nc_id: Uuid,
        capa_id: Uuid,
        payload: &UpdateCapaRequest,
    ) -> Result<QaCapa> {
        let mut tx = pool.begin().await?;
        // 與 create_capa 相同，先鎖不符合事項再鎖 CAPA。
        let nc = repo::lock_non_conformance(&mut *tx, nc_id)
            .await?
            .ok_or(AppError::NotFound("不符合事項不存在".into()))?;
        let before = repo::lock_capa(&mut *tx, nc_id, capa_id)
            .await?
            .ok_or(AppError::NotFound("CAPA 不存在".into()))?;
        let after = repo::update_capa(&mut *tx, capa_id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "CAPA_UPDATE",
            AuditEntity::new("qa_capa", capa_id, &nc.nc_number),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Ok(after)
    }

    async fn generate_nc_number(conn: &mut sqlx::PgConnection) -> Result<String> {
        lock_numbering(conn, crate::constants::NC_NUMBERING_LOCK_KEY).await?;
        let year = chrono::Utc::now().year();
        let count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM qa_non_conformances WHERE EXTRACT(YEAR FROM created_at) = $1",
        )
        .bind(year)
        .fetch_one(conn)
        .await?;

        Ok(format!("NC-{year}-{:04}", count.0 + 1))
    }

    // ============================================================
    // SOP 文件
    // ============================================================

    pub async fn list_sop_documents(
        pool: &PgPool,
        params: &SopQuery,
        current_user_id: Uuid,
    ) -> Result<Vec<QaSopDocumentWithAck>> {
        repo::find_sop_documents(pool, params, current_user_id).await
    }

    pub async fn get_sop_document(
        pool: &PgPool,
        id: Uuid,
        current_user_id: Uuid,
    ) -> Result<QaSopDocumentWithAck> {
        repo::find_sop_by_id(pool, id, current_user_id)
            .await?
            .ok_or(AppError::NotFound("SOP 文件不存在".into()))
    }

    pub async fn create_sop(
        pool: &PgPool,
        actor: &ActorContext,
        payload: &CreateSopRequest,
    ) -> Result<QaSopDocumentWithAck> {
        let created_by = actor.require_user()?.id;
        let mut tx = pool.begin().await?;
        let number = Self::generate_sop_number(&mut tx).await?;
        let sop = repo::insert_sop(
            &mut *tx,
            &number,
            &payload.title,
            &payload.version,
            payload.category.as_deref(),
            payload.file_path.as_deref(),
            payload.effective_date,
            payload.review_date,
            payload.description.as_deref(),
            created_by,
        )
        .await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SOP_CREATE",
            AuditEntity::new("qa_sop", sop.id, &sop.document_number),
            None,
            Some(&sop),
        )
        .await?;
        tx.commit().await?;

        Self::get_sop_document(pool, sop.id, created_by).await
    }

    pub async fn update_sop(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateSopRequest,
    ) -> Result<QaSopDocumentWithAck> {
        let current_user_id = actor.require_user()?.id;
        Self::write_sop_update(pool, actor, id, payload).await?;
        Self::get_sop_document(pool, id, current_user_id).await
    }

    async fn write_sop_update(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateSopRequest,
    ) -> Result<()> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_sop(&mut *tx, id)
            .await?
            .ok_or(AppError::NotFound("SOP 文件不存在".into()))?;
        let after = repo::update_sop(&mut *tx, id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SOP_UPDATE",
            AuditEntity::new("qa_sop", id, &after.document_number),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Ok(())
    }

    /// 上傳 SOP 檔案後寫入檔案路徑。失敗時由呼叫端刪除剛上傳的檔案。
    pub async fn set_sop_file_path(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        file_path: &str,
    ) -> Result<()> {
        let payload = UpdateSopRequest {
            title: None,
            version: None,
            category: None,
            file_path: Some(file_path.to_string()),
            effective_date: None,
            review_date: None,
            status: None,
            description: None,
        };
        // 不走 update_sop：它提交後還會再讀一次，那次讀取失敗會讓呼叫端誤刪已生效的檔案。
        Self::write_sop_update(pool, actor, id, &payload).await
    }

    pub async fn acknowledge_sop(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
    ) -> Result<QaSopDocumentWithAck> {
        let user_id = actor.require_user()?.id;
        let mut tx = pool.begin().await?;
        let sop = repo::lock_sop(&mut *tx, id)
            .await?
            .ok_or(AppError::NotFound("SOP 文件不存在".into()))?;
        repo::upsert_sop_acknowledgment(&mut *tx, id, user_id).await?;
        // 閱讀紀錄本身不記版次；把當下的文件內容（含版次）留在操作紀錄。
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SOP_ACKNOWLEDGE",
            AuditEntity::new("qa_sop", id, &sop.document_number),
            None,
            Some(&sop),
        )
        .await?;
        tx.commit().await?;

        Self::get_sop_document(pool, id, user_id).await
    }

    async fn generate_sop_number(conn: &mut sqlx::PgConnection) -> Result<String> {
        lock_numbering(conn, crate::constants::QA_SOP_NUMBERING_LOCK_KEY).await?;
        let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM qa_sop_documents")
            .fetch_one(conn)
            .await?;

        Ok(format!("SOP-{:04}", count.0 + 1))
    }

    // ============================================================
    // 稽查排程
    // ============================================================

    pub async fn list_schedules(
        pool: &PgPool,
        params: &ScheduleQuery,
    ) -> Result<Vec<QaAuditSchedule>> {
        repo::find_schedules(pool, params).await
    }

    pub async fn get_schedule(pool: &PgPool, id: Uuid) -> Result<QaScheduleDetail> {
        let schedule = repo::find_schedule_by_id(pool, id)
            .await?
            .ok_or(AppError::NotFound("稽查排程不存在".into()))?;

        let items = repo::find_schedule_items(pool, id).await?;

        Ok(QaScheduleDetail { schedule, items })
    }

    pub async fn create_schedule(
        pool: &PgPool,
        actor: &ActorContext,
        payload: &CreateScheduleRequest,
    ) -> Result<QaScheduleDetail> {
        let created_by = actor.require_user()?.id;
        let schedule_type = format!("{:?}", payload.schedule_type)
            .to_lowercase()
            .replace("adhoc", "ad_hoc");

        let mut tx = pool.begin().await?;
        let schedule = repo::insert_schedule(
            &mut *tx,
            payload.year,
            &payload.title,
            &schedule_type,
            payload.description.as_deref(),
            created_by,
        )
        .await?;
        repo::insert_schedule_items(&mut tx, schedule.id, &payload.items).await?;
        let items = repo::find_schedule_items(&mut *tx, schedule.id).await?;
        let detail = QaScheduleDetail { schedule, items };
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SCHEDULE_CREATE",
            AuditEntity::new("qa_schedule", detail.schedule.id, &detail.schedule.title),
            None,
            Some(&detail),
        )
        .await?;
        tx.commit().await?;

        Ok(detail)
    }

    pub async fn update_schedule(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        payload: &UpdateScheduleRequest,
    ) -> Result<QaScheduleDetail> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_schedule(&mut *tx, id)
            .await?
            .ok_or(AppError::NotFound("稽查排程不存在".into()))?;
        let after = repo::update_schedule(&mut *tx, id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SCHEDULE_UPDATE",
            AuditEntity::new("qa_schedule", id, &after.title),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Self::get_schedule(pool, id).await
    }

    pub async fn update_schedule_item(
        pool: &PgPool,
        actor: &ActorContext,
        schedule_id: Uuid,
        item_id: Uuid,
        payload: &UpdateScheduleItemRequest,
    ) -> Result<QaScheduleDetail> {
        let mut tx = pool.begin().await?;
        let before = repo::lock_schedule_item(&mut *tx, schedule_id, item_id)
            .await?
            .ok_or(AppError::NotFound("排程項目不存在".into()))?;
        let after = repo::update_schedule_item(&mut *tx, item_id, payload).await?;
        log_qa_tx(
            &mut tx,
            actor,
            "QA_SCHEDULE_ITEM_UPDATE",
            AuditEntity::new("qa_schedule_items", item_id, &after.title),
            Some(&before),
            Some(&after),
        )
        .await?;
        tx.commit().await?;

        Self::get_schedule(pool, schedule_id).await
    }
}
