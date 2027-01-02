//! 補正：舊系統手術匯入時，「是否為第一次實驗」與「不需用藥/停止用藥」一律被存成 false。
//!
//! 原值仍在 `legacy_import_records.payload`。這裡只把「原值為是、現值為否」的欄位改回是，
//! 寫入走 `AnimalSurgeryService::update`（版本歷史、簽章鎖定與稽核都沿用既有路徑）。
//! 匯入後有人改過的紀錄（有版本歷史）不自動改，列為待人工，避免蓋掉同仁的更正。

use sqlx::PgPool;
use uuid::Uuid;

use super::AnimalSurgeryService;
use crate::{
    middleware::ActorContext,
    models::UpdateSurgeryRequest,
    services::{
        access::{AnimalWrite, Scoped},
        legacy_import::legacy_flag,
    },
    Result,
};

#[derive(sqlx::FromRow)]
struct Row {
    surgery_id: Uuid,
    animal_id: Uuid,
    ear_tag: String,
    surgery_date: chrono::NaiveDate,
    is_first_experiment: bool,
    no_medication_needed: bool,
    edited: bool,
    payload: serde_json::Value,
}

/// 一筆需要補正的手術紀錄。
pub struct SurgeryFlagFix {
    pub surgery_id: Uuid,
    pub animal_id: Uuid,
    pub ear_tag: String,
    pub surgery_date: chrono::NaiveDate,
    pub set_first_experiment: bool,
    pub set_no_medication: bool,
    /// 匯入後有人改過：只列出，不自動改
    pub edited: bool,
}

/// 找出原值為「是」、現值為「否」的手術紀錄（唯讀）。
pub async fn evaluate(pool: &PgPool) -> Result<Vec<SurgeryFlagFix>> {
    let rows = sqlx::query_as::<_, Row>(
        r#"
        SELECT s.id AS surgery_id, s.animal_id, a.ear_tag, s.surgery_date,
               s.is_first_experiment, s.no_medication_needed,
               EXISTS (
                   SELECT 1 FROM record_versions v
                   WHERE v.record_type = 'surgery' AND v.record_id = s.id
               ) AS edited,
               r.payload
        FROM legacy_import_records r
        JOIN animal_surgeries s ON s.id = r.target_record_id
        JOIN animals a ON a.id = s.animal_id
        WHERE r.record_kind = 'surgery' AND r.status = 'approved'
          AND s.deleted_at IS NULL AND a.deleted_at IS NULL
        ORDER BY a.ear_tag, s.surgery_date, s.id
        "#,
    )
    .fetch_all(pool)
    .await?;

    Ok(rows
        .into_iter()
        .filter_map(|r| {
            let set_first_experiment =
                !r.is_first_experiment && legacy_flag(&r.payload, "is_first_experiment");
            let set_no_medication =
                !r.no_medication_needed && legacy_flag(&r.payload, "no_medication_needed");
            (set_first_experiment || set_no_medication).then_some(SurgeryFlagFix {
                surgery_id: r.surgery_id,
                animal_id: r.animal_id,
                ear_tag: r.ear_tag,
                surgery_date: r.surgery_date,
                set_first_experiment,
                set_no_medication,
                edited: r.edited,
            })
        })
        .collect())
}

/// 補正一筆；沒有要改的欄位一律送 `None`，維持原值。
pub async fn apply_one(pool: &PgPool, actor: &ActorContext, fix: &SurgeryFlagFix) -> Result<()> {
    let scope =
        Scoped::<AnimalWrite>::authorize(pool, actor.require_user()?, fix.animal_id).await?;
    let req = UpdateSurgeryRequest {
        is_first_experiment: fix.set_first_experiment.then_some(true),
        surgery_date: None,
        surgery_site: None,
        induction_anesthesia: None,
        pre_surgery_medication: None,
        positioning: None,
        anesthesia_maintenance: None,
        anesthesia_observation: None,
        vital_signs: None,
        reflex_recovery: None,
        respiration_rate: None,
        post_surgery_medication: None,
        remark: None,
        no_medication_needed: fix.set_no_medication.then_some(true),
    };
    AnimalSurgeryService::update(pool, actor, scope, fix.surgery_id, &req).await?;
    Ok(())
}
