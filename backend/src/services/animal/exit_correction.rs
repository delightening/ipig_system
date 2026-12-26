//! 更正誤登離場：把誤登為犧牲、實際仍在場內的動物改回在場狀態。
//!
//! 不是獨立流程，而是動物欄位修正（`AnimalFieldCorrectionService`）的 `exit_status` 項目，
//! 沿用「一人申請、另一人核准」。核准時在同一筆交易內改回狀態與欄位、作廢犧牲紀錄、
//! 註記相關觀察紀錄；所有原始內容都保留。

use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{AnimalMedicalService, AnimalService};
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, Animal, AnimalObservation, AnimalSacrifice, AnimalStatus,
        ExitStatusCorrection,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, SignatureService,
    },
    AppError, Result,
};

/// 存在申請列 `details` 的內容。日期與觀察內容是申請當下的快照，供核准者判斷。
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ExitCorrectionDetails {
    pub pen_id: Uuid,
    pub pen_code: String,
    pub sacrifice_date: Option<chrono::NaiveDate>,
    pub observations: Vec<ObservationRef>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ObservationRef {
    pub id: Uuid,
    pub event_date: chrono::NaiveDate,
    pub content: String,
}

/// 更正後可用的狀態。有計畫的動物只能回到實驗中或實驗完成，沒有計畫的只能回到未分配。
pub(super) fn parse_target_status(value: &str, has_protocol: bool) -> Result<AnimalStatus> {
    match (value, has_protocol) {
        ("in_experiment", true) => Ok(AnimalStatus::InExperiment),
        ("completed", true) => Ok(AnimalStatus::Completed),
        ("unassigned", false) => Ok(AnimalStatus::Unassigned),
        (_, true) => Err(AppError::Validation(
            "此動物已指派計畫，更正後的狀態須為「實驗中」或「實驗完成」".into(),
        )),
        (_, false) => Err(AppError::Validation(
            "此動物未指派計畫，更正後的狀態須為「未分配」".into(),
        )),
    }
}

pub(super) struct ExitCorrection;

impl ExitCorrection {
    /// 建立申請前的檢查，回傳要存入申請列的 `details`。`animal` 必須已在同一交易內鎖定。
    pub(super) async fn prepare_tx(
        tx: &mut Transaction<'_, Postgres>,
        animal: &Animal,
        new_value: &str,
        input: &ExitStatusCorrection,
    ) -> Result<ExitCorrectionDetails> {
        let target = parse_target_status(new_value, animal.iacuc_no.is_some())?;
        let pen = AnimalService::resolve_pen_target(tx, None, Some(input.pen_location.as_str()))
            .await?
            .ok_or_else(|| AppError::Validation("請填寫動物目前所在的欄位".into()))?;
        let sacrifice = Self::check_tx(&mut *tx, animal, target, pen.id).await?;

        let already_pending: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM animal_field_correction_requests \
             WHERE animal_id = $1 AND field_name = 'exit_status' AND status = 'pending')",
        )
        .bind(animal.id)
        .fetch_one(&mut **tx)
        .await?;
        if already_pending {
            return Err(AppError::Conflict(
                "此動物已有待審核的離場更正申請".to_string(),
            ));
        }

        let observations =
            Self::lock_observations_tx(&mut *tx, animal.id, &input.observation_ids).await?;
        Ok(ExitCorrectionDetails {
            pen_id: pen.id,
            pen_code: pen.code,
            sacrifice_date: sacrifice.and_then(|s| s.sacrifice_date),
            observations: observations
                .into_iter()
                .map(|o| ObservationRef {
                    id: o.id,
                    event_date: o.event_date,
                    content: o.content,
                })
                .collect(),
        })
    }

    /// 核准時套用。申請與核准之間資料可能已變動，所以全部重驗一次。
    pub(super) async fn apply_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        animal: &Animal,
        new_value: &str,
        details: &ExitCorrectionDetails,
        reason: &str,
    ) -> Result<()> {
        let approver = actor.require_user()?.id;
        let target = parse_target_status(new_value, animal.iacuc_no.is_some())?;

        let pen_ids: Vec<Uuid> = animal.pen_id.into_iter().chain([details.pen_id]).collect();
        AnimalService::lock_pens_for_assignment(tx, &pen_ids).await?;
        let sacrifice = Self::check_tx(&mut *tx, animal, target, details.pen_id).await?;

        sqlx::query(
            "UPDATE animals SET status = $2, pen_id = $3, \
             pen_location = (SELECT code FROM pens WHERE id = $3), \
             version = version + 1, updated_at = NOW() WHERE id = $1",
        )
        .bind(animal.id)
        .bind(target)
        .bind(details.pen_id)
        .execute(&mut **tx)
        .await?;
        AnimalService::refresh_pen_counts_tx(tx, &pen_ids).await?;

        if let Some(before) = sacrifice {
            Self::void_sacrifice_tx(&mut *tx, actor, animal, &before, approver, reason).await?;
        }
        let ids: Vec<Uuid> = details.observations.iter().map(|o| o.id).collect();
        for before in Self::lock_observations_tx(&mut *tx, animal.id, &ids).await? {
            Self::annotate_observation_tx(&mut *tx, actor, animal, &before, approver, reason)
                .await?;
        }
        Ok(())
    }

    /// 申請與核准共用的條件；通過時回傳要作廢的犧牲紀錄（可能沒有）。
    async fn check_tx(
        tx: &mut Transaction<'_, Postgres>,
        animal: &Animal,
        target: AnimalStatus,
        pen_id: Uuid,
    ) -> Result<Option<AnimalSacrifice>> {
        if animal.status != AnimalStatus::Euthanized {
            return Err(AppError::BusinessRule(format!(
                "只有登記為犧牲的動物可以更正離場，目前狀態為「{}」",
                animal.status.display_name()
            )));
        }

        // 有簽章或執行紀錄代表當時有人確認過死亡，不屬於誤登，不能用這個流程翻案。
        let (order_executed, has_samples): (bool, bool) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM euthanasia_orders \
                            WHERE animal_id = $1 AND status = 'executed'), \
                    EXISTS (SELECT 1 FROM euthanasia_byproduct_samples \
                            WHERE animal_id = $1 AND deleted_at IS NULL)",
        )
        .bind(animal.id)
        .fetch_one(&mut **tx)
        .await?;
        if order_executed {
            return Err(AppError::BusinessRule(
                "此動物有已執行的安樂死單，不可更正為在場".into(),
            ));
        }
        if has_samples {
            return Err(AppError::BusinessRule(
                "此動物有犧牲後的採樣紀錄，不可更正為在場".into(),
            ));
        }
        let sacrifice = sqlx::query_as::<_, AnimalSacrifice>(
            "SELECT * FROM animal_sacrifices \
             WHERE animal_id = $1 AND voided_at IS NULL FOR UPDATE",
        )
        .bind(animal.id)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some(ref s) = sacrifice {
            SignatureService::ensure_not_locked_uuid_tx(&mut *tx, "sacrifice", s.id).await?;
        }

        // 耳號會重複使用；同耳號同生日已有在場動物時，改回在場會變成兩筆同一隻。
        let duplicated: bool = sqlx::query_scalar(concat!(
            "SELECT EXISTS (SELECT 1 FROM animals \
             WHERE id <> $1 AND ear_tag = $2 AND birth_date IS NOT DISTINCT FROM $3 \
               AND deleted_at IS NULL \
               AND ",
            crate::animal_on_site!("status"),
            ")"
        ))
        .bind(animal.id)
        .bind(&animal.ear_tag)
        .bind(animal.birth_date)
        .fetch_one(&mut **tx)
        .await?;
        if duplicated {
            return Err(AppError::BusinessRule(
                "已有相同耳號與出生日期的在場動物，請先確認是否為同一隻".into(),
            ));
        }

        // 回到「實驗中」等於繼續試驗，計畫必須仍有效；「實驗完成」只是反映動物還在場。
        if let (AnimalStatus::InExperiment, Some(iacuc_no)) = (target, &animal.iacuc_no) {
            AnimalService::ensure_protocol_assignable(tx, iacuc_no).await?;
        }
        AnimalService::validate_pen_for_assignment(tx, pen_id).await?;
        AnimalService::ensure_animal_has_weight(tx, animal.id).await?;
        Ok(sacrifice)
    }

    /// 鎖定要註記的觀察紀錄，並確認都屬於這隻動物、未刪除、未簽章鎖定。
    async fn lock_observations_tx(
        tx: &mut Transaction<'_, Postgres>,
        animal_id: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<AnimalObservation>> {
        let mut unique = ids.to_vec();
        unique.sort();
        unique.dedup();
        let rows = sqlx::query_as::<_, AnimalObservation>(
            "SELECT * FROM animal_observations \
             WHERE id = ANY($1) AND animal_id = $2 AND deleted_at IS NULL ORDER BY id FOR UPDATE",
        )
        .bind(&unique)
        .bind(animal_id)
        .fetch_all(&mut **tx)
        .await?;
        if rows.len() != unique.len() {
            return Err(AppError::Validation(
                "選取的觀察紀錄不存在、已刪除或不屬於此動物".into(),
            ));
        }
        for row in &rows {
            SignatureService::ensure_not_locked_uuid_tx(&mut *tx, "observation", row.id).await?;
        }
        Ok(rows)
    }

    async fn void_sacrifice_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        animal: &Animal,
        before: &AnimalSacrifice,
        approver: Uuid,
        reason: &str,
    ) -> Result<()> {
        let after = sqlx::query_as::<_, AnimalSacrifice>(
            "UPDATE animal_sacrifices \
             SET voided_at = NOW(), voided_by = $2, void_reason = $3, updated_at = NOW() \
             WHERE id = $1 RETURNING *",
        )
        .bind(before.id)
        .bind(approver)
        .bind(reason)
        .fetch_one(&mut **tx)
        .await?;
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "SACRIFICE_VOID",
                entity: Some(AuditEntity::new(
                    "animal_sacrifice",
                    before.id,
                    &animal.ear_tag,
                )),
                data_diff: Some(DataDiff::compute(Some(before), Some(&after))),
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }

    /// 只在備註後面加註，觀察內容不動；修改前的版本存入版本歷史。
    async fn annotate_observation_tx(
        tx: &mut Transaction<'_, Postgres>,
        actor: &ActorContext,
        animal: &Animal,
        before: &AnimalObservation,
        approver: Uuid,
        reason: &str,
    ) -> Result<()> {
        AnimalMedicalService::save_record_version_tx(
            tx,
            "observation",
            before.id,
            before,
            approver,
        )
        .await?;
        let note = format!(
            "【更正誤登離場 {}】此筆所載離場為誤登，動物仍在場內。原因：{reason}",
            crate::time::today_taiwan_naive()
        );
        let after = sqlx::query_as::<_, AnimalObservation>(
            "UPDATE animal_observations \
             SET remark = CONCAT_WS(E'\\n', NULLIF(remark, ''), $2::text), \
                 version = version + 1, updated_at = NOW() \
             WHERE id = $1 RETURNING *",
        )
        .bind(before.id)
        .bind(&note)
        .fetch_one(&mut **tx)
        .await?;
        AuditService::log_activity_tx(
            tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "OBSERVATION_UPDATE",
                entity: Some(AuditEntity::new(
                    "animal_observation",
                    before.id,
                    &animal.ear_tag,
                )),
                data_diff: Some(DataDiff::compute(Some(before), Some(&after))),
                request_context: None,
            },
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_status_depends_on_protocol() {
        for (value, has_protocol, expected) in [
            ("completed", true, Some(AnimalStatus::Completed)),
            ("in_experiment", true, Some(AnimalStatus::InExperiment)),
            ("unassigned", true, None),
            ("unassigned", false, Some(AnimalStatus::Unassigned)),
            ("completed", false, None),
            ("euthanized", true, None),
        ] {
            assert_eq!(
                parse_target_status(value, has_protocol).ok(),
                expected,
                "{value} / {has_protocol}"
            );
        }
    }
}
