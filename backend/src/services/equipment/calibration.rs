// 校正 / 確效 / 查核（calibrations）

use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;
use validator::Validate;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::{
        audit_diff::DataDiff, CalibrationQuery, CalibrationWithEquipment, CreateCalibrationRequest,
        CreateNcRequest, Equipment, EquipmentCalibration, EquipmentStatus, NcSeverity, NcSource,
        PaginatedResponse, UpdateCalibrationRequest,
    },
    repositories,
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, QaPlanService,
    },
    Result,
};

use super::{check_manage_permission, check_view_permission, EquipmentService};

impl EquipmentService {
    pub async fn list_calibrations(
        pool: &PgPool,
        query: &CalibrationQuery,
        current_user: &CurrentUser,
    ) -> Result<PaginatedResponse<CalibrationWithEquipment>> {
        check_view_permission(current_user)?;

        let page = query.page.unwrap_or(1);
        let per_page = query.per_page.unwrap_or(50).min(100);
        let offset = (page - 1) * per_page;

        let total: (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*) FROM equipment_calibrations ec
            INNER JOIN equipment e ON ec.equipment_id = e.id
            WHERE ($1::uuid IS NULL OR ec.equipment_id = $1)
              AND ($2::calibration_type IS NULL OR ec.calibration_type = $2)
            "#,
        )
        .bind(query.equipment_id)
        .bind(&query.calibration_type)
        .fetch_one(pool)
        .await?;

        let data = sqlx::query_as::<_, CalibrationWithEquipment>(
            r#"
            SELECT
                ec.id, ec.equipment_id, e.name AS equipment_name,
                e.serial_number AS equipment_serial_number,
                ec.calibration_type, ec.calibrated_at, ec.next_due_at,
                ec.result, ec.notes, ec.partner_id,
                p.name AS partner_name,
                ec.report_number, ec.inspector,
                ec.certificate_number, ec.performed_by,
                ec.acceptance_criteria, ec.measurement_uncertainty,
                ec.validation_phase, ec.protocol_number,
                ec.created_at
            FROM equipment_calibrations ec
            INNER JOIN equipment e ON ec.equipment_id = e.id
            LEFT JOIN partners p ON ec.partner_id = p.id
            WHERE ($1::uuid IS NULL OR ec.equipment_id = $1)
              AND ($2::calibration_type IS NULL OR ec.calibration_type = $2)
            ORDER BY ec.calibrated_at DESC, ec.created_at DESC
            LIMIT $3 OFFSET $4
            "#,
        )
        .bind(query.equipment_id)
        .bind(&query.calibration_type)
        .bind(per_page)
        .bind(offset)
        .fetch_all(pool)
        .await?;

        Ok(PaginatedResponse::new(data, total.0, page, per_page))
    }

    pub async fn get_calibration(
        pool: &PgPool,
        id: Uuid,
        current_user: &CurrentUser,
    ) -> Result<EquipmentCalibration> {
        check_view_permission(current_user)?;
        repositories::equipment::find_equipment_calibration_by_id(pool, id)
            .await?
            .ok_or_else(|| AppError::NotFound("校準紀錄不存在".into()))
    }

    pub async fn create_calibration(
        pool: &PgPool,
        payload: &CreateCalibrationRequest,
        actor: &ActorContext,
    ) -> Result<EquipmentCalibration> {
        let current_user = actor.require_user()?;
        check_manage_permission(current_user)?;
        payload.validate()?;

        let mut tx = pool.begin().await?;
        let equipment = lock_equipment(&mut tx, payload.equipment_id).await?;

        let record = sqlx::query_as::<_, EquipmentCalibration>(
            r#"
            INSERT INTO equipment_calibrations
                (equipment_id, calibration_type, calibrated_at, next_due_at, result, notes,
                 partner_id, report_number, inspector, equipment_serial_number,
                 certificate_number, performed_by, acceptance_criteria, measurement_uncertainty,
                 validation_phase, protocol_number)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)
            RETURNING *
            "#,
        )
        .bind(payload.equipment_id)
        .bind(&payload.calibration_type)
        .bind(payload.calibrated_at)
        .bind(payload.next_due_at)
        .bind(&payload.result)
        .bind(&payload.notes)
        .bind(payload.partner_id)
        .bind(&payload.report_number)
        .bind(&payload.inspector)
        .bind(&equipment.serial_number)
        .bind(&payload.certificate_number)
        .bind(&payload.performed_by)
        .bind(&payload.acceptance_criteria)
        .bind(&payload.measurement_uncertainty)
        .bind(&payload.validation_phase)
        .bind(&payload.protocol_number)
        .fetch_one(&mut *tx)
        .await?;
        log_calibration(
            &mut tx,
            actor,
            "CALIBRATION_CREATE",
            &equipment,
            None,
            Some(&record),
        )
        .await?;
        if is_failed_result(record.result.as_deref()) {
            handle_failed_calibration(&mut tx, actor, current_user.id, equipment, &record).await?;
        }
        tx.commit().await?;

        Ok(record)
    }

    pub async fn update_calibration(
        pool: &PgPool,
        id: Uuid,
        payload: &UpdateCalibrationRequest,
        actor: &ActorContext,
    ) -> Result<EquipmentCalibration> {
        let current_user = actor.require_user()?;
        check_manage_permission(current_user)?;
        payload.validate()?;

        let mut tx = pool.begin().await?;
        let existing = lock_calibration(&mut tx, id).await?;
        let equipment = lock_equipment(&mut tx, existing.equipment_id).await?;

        let cal_type = payload
            .calibration_type
            .as_ref()
            .unwrap_or(&existing.calibration_type);
        let calibrated_at = payload.calibrated_at.unwrap_or(existing.calibrated_at);
        let next_due_at = payload.next_due_at.or(existing.next_due_at);
        let result = payload
            .result
            .as_ref()
            .or(existing.result.as_ref())
            .cloned();
        let notes = payload.notes.as_ref().or(existing.notes.as_ref()).cloned();
        let partner_id = payload.partner_id.or(existing.partner_id);
        let report_number = payload
            .report_number
            .as_ref()
            .or(existing.report_number.as_ref())
            .cloned();
        let inspector = payload
            .inspector
            .as_ref()
            .or(existing.inspector.as_ref())
            .cloned();
        let certificate_number = payload
            .certificate_number
            .as_ref()
            .or(existing.certificate_number.as_ref())
            .cloned();
        let performed_by = payload
            .performed_by
            .as_ref()
            .or(existing.performed_by.as_ref())
            .cloned();
        let acceptance_criteria = payload
            .acceptance_criteria
            .as_ref()
            .or(existing.acceptance_criteria.as_ref())
            .cloned();
        let measurement_uncertainty = payload
            .measurement_uncertainty
            .as_ref()
            .or(existing.measurement_uncertainty.as_ref())
            .cloned();
        let validation_phase = payload
            .validation_phase
            .as_ref()
            .or(existing.validation_phase.as_ref())
            .cloned();
        let protocol_number = payload
            .protocol_number
            .as_ref()
            .or(existing.protocol_number.as_ref())
            .cloned();

        let record = sqlx::query_as::<_, EquipmentCalibration>(
            r#"
            UPDATE equipment_calibrations
            SET calibration_type = $2, calibrated_at = $3, next_due_at = $4,
                result = $5, notes = $6, partner_id = $7,
                report_number = $8, inspector = $9,
                certificate_number = $10, performed_by = $11,
                acceptance_criteria = $12, measurement_uncertainty = $13,
                validation_phase = $14, protocol_number = $15,
                updated_at = NOW()
            WHERE id = $1
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(cal_type)
        .bind(calibrated_at)
        .bind(next_due_at)
        .bind(result)
        .bind(notes)
        .bind(partner_id)
        .bind(report_number)
        .bind(inspector)
        .bind(certificate_number)
        .bind(performed_by)
        .bind(acceptance_criteria)
        .bind(measurement_uncertainty)
        .bind(validation_phase)
        .bind(protocol_number)
        .fetch_one(&mut *tx)
        .await?;
        log_calibration(
            &mut tx,
            actor,
            "CALIBRATION_UPDATE",
            &equipment,
            Some(&existing),
            Some(&record),
        )
        .await?;
        // 只有「改成不合格」才觸發：不合格的舊紀錄補填備註，不該再次停用已恢復的設備。
        if is_failed_result(record.result.as_deref())
            && !is_failed_result(existing.result.as_deref())
        {
            handle_failed_calibration(&mut tx, actor, current_user.id, equipment, &record).await?;
        }
        tx.commit().await?;

        Ok(record)
    }

    pub async fn delete_calibration(pool: &PgPool, id: Uuid, actor: &ActorContext) -> Result<()> {
        let current_user = actor.require_user()?;
        check_manage_permission(current_user)?;
        let mut tx = pool.begin().await?;
        let existing = lock_calibration(&mut tx, id).await?;
        let nc_number: Option<String> = sqlx::query_scalar(
            "SELECT nc_number FROM qa_non_conformances WHERE related_calibration_id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(nc_number) = nc_number {
            return Err(AppError::Conflict(format!(
                "此校正紀錄已開立不符合事項 {nc_number}，不能刪除"
            )));
        }
        let equipment = lock_equipment(&mut tx, existing.equipment_id).await?;
        sqlx::query("DELETE FROM equipment_calibrations WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        log_calibration(
            &mut tx,
            actor,
            "CALIBRATION_DELETE",
            &equipment,
            Some(&existing),
            None,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// 結果是否為不合格。畫面以選單送出「不合格」；其餘寫法供既有資料與 API 呼叫端。
/// 刻意整串比對：「無不合格項目」這類說明文字不能被當成不合格。
fn is_failed_result(result: Option<&str>) -> bool {
    let Some(result) = result else { return false };
    matches!(
        result.trim().to_lowercase().as_str(),
        "不合格" | "未通過" | "不通過" | "不符合" | "fail" | "failed"
    )
}

async fn lock_equipment(conn: &mut PgConnection, id: Uuid) -> Result<Equipment> {
    sqlx::query_as::<_, Equipment>("SELECT * FROM equipment WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| AppError::NotFound("設備不存在".into()))
}

async fn lock_calibration(conn: &mut PgConnection, id: Uuid) -> Result<EquipmentCalibration> {
    sqlx::query_as::<_, EquipmentCalibration>(
        "SELECT * FROM equipment_calibrations WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or_else(|| AppError::NotFound("校準紀錄不存在".into()))
}

async fn log_calibration(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    event_type: &'static str,
    equipment: &Equipment,
    before: Option<&EquipmentCalibration>,
    after: Option<&EquipmentCalibration>,
) -> Result<()> {
    let Some(record) = after.or(before) else {
        return Ok(());
    };
    let display = format!("{} {}", equipment.name, record.calibrated_at);
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "EQUIPMENT",
            event_type,
            entity: Some(AuditEntity::new(
                "equipment_calibration",
                record.id,
                &display,
            )),
            data_diff: Some(DataDiff::compute(before, after)),
            request_context: None,
        },
    )
    .await?;
    Ok(())
}

/// 校正不合格：使用中的設備暫停使用，並開立不符合事項（同一筆校正只開一張）。
/// 維修中、已停用或已報廢的設備本來就不能使用，維持原狀態。
async fn handle_failed_calibration(
    tx: &mut Transaction<'_, Postgres>,
    actor: &ActorContext,
    user_id: Uuid,
    equipment: Equipment,
    calibration: &EquipmentCalibration,
) -> Result<()> {
    let already_reported: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM qa_non_conformances WHERE related_calibration_id = $1)",
    )
    .bind(calibration.id)
    .fetch_one(&mut **tx)
    .await?;

    if !already_reported {
        let serial = equipment.serial_number.as_deref().unwrap_or("未填");
        let title: String = format!("設備校正不合格：{}", equipment.name)
            .chars()
            .take(255)
            .collect();
        let nc = QaPlanService::insert_nc_tx(
            tx,
            &CreateNcRequest {
                title,
                description: format!(
                    "設備「{}」（序號：{}）於 {} 的校正、確效或查核結果為不合格，由系統自動開立。\n報告編號：{}\n備註：{}",
                    equipment.name,
                    serial,
                    calibration.calibrated_at,
                    calibration.report_number.as_deref().unwrap_or("未填"),
                    calibration.notes.as_deref().unwrap_or("無"),
                ),
                severity: NcSeverity::Major,
                source: NcSource::SelfReport,
                related_inspection_id: None,
                assignee_id: None,
                due_date: None,
            },
            Some(calibration.id),
            user_id,
        )
        .await?;
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "QA",
                event_type: "NC_AUTO_CREATE",
                entity: Some(AuditEntity::new("qa_non_conformance", nc.id, &nc.nc_number)),
                data_diff: Some(DataDiff::create_only(&nc)),
                request_context: None,
            },
        )
        .await?;
    }

    if equipment.status != EquipmentStatus::Active {
        return Ok(());
    }
    let after = sqlx::query_as::<_, Equipment>(
        "UPDATE equipment SET status = $2, is_active = false, updated_at = NOW() \
         WHERE id = $1 RETURNING *",
    )
    .bind(equipment.id)
    .bind(EquipmentStatus::Inactive)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO equipment_status_logs (equipment_id, old_status, new_status, changed_by, reason) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(equipment.id)
    .bind(&equipment.status)
    .bind(&after.status)
    .bind(user_id)
    .bind("校正不合格，暫停使用")
    .execute(&mut **tx)
    .await?;
    AuditService::log_activity_tx(
        tx,
        actor,
        ActivityLogEntry {
            event_category: "EQUIPMENT",
            event_type: "EQUIPMENT_SUSPEND",
            entity: Some(AuditEntity::new("equipment", after.id, &after.name)),
            data_diff: Some(DataDiff::compute(Some(&equipment), Some(&after))),
            request_context: None,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::is_failed_result;

    #[test]
    fn failed_result_matches_whole_value_only() {
        for failed in ["不合格", " 不合格 ", "Fail", "未通過"] {
            assert!(is_failed_result(Some(failed)), "{failed}");
        }
        for ok in ["合格", "無不合格項目", "pass", ""] {
            assert!(!is_failed_result(Some(ok)), "{ok}");
        }
        assert!(!is_failed_result(None));
    }
}
