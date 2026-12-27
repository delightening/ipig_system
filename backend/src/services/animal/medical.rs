use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::AnimalService;
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::DataDiff, Animal, AnimalImportBatch, AnimalSacrifice, AnimalStatus,
        AnimalSuddenDeath, AnimalVaccination, CreateSacrificeRequest, CreateSuddenDeathRequest,
        CreateVaccinationRequest, ImportStatus, ImportType, UpdateVaccinationRequest,
        VoidedSacrifice,
    },
    repositories::animal::mark_left,
    services::{
        access,
        audit::{ActivityLogEntry, AuditEntity},
        AuditService, IdempotencyService, IdempotentOperation, IdempotentRequest, SignatureService,
        SignatureType,
    },
    AppError, Result,
};

pub struct AnimalMedicalService;

impl AnimalMedicalService {
    // ============================================
    // 疫苗/驅蟲紀錄
    // ============================================

    /// 取得疫苗紀錄列表（排除已刪除，支援資料隔離）
    pub async fn list_vaccinations(
        pool: &PgPool,
        animal_id: Uuid,
        after: Option<DateTime<Utc>>,
    ) -> Result<Vec<AnimalVaccination>> {
        let vaccinations = sqlx::query_as::<_, AnimalVaccination>(
            "SELECT * FROM animal_vaccinations WHERE animal_id = $1 AND deleted_at IS NULL AND ($2::timestamptz IS NULL OR created_at > $2) ORDER BY administered_date DESC"
        )
        .bind(animal_id)
        .bind(after)
        .fetch_all(pool)
        .await?;

        Ok(vaccinations)
    }

    /// N+1 修復：一次撈多隻動物的疫苗紀錄，供專案層級匯出／列印使用。
    /// 回傳已依 `animal_id` 排序，呼叫端自行分組。
    pub async fn list_vaccinations_for_animals(
        pool: &PgPool,
        animal_ids: &[Uuid],
    ) -> Result<Vec<AnimalVaccination>> {
        let vaccinations = sqlx::query_as::<_, AnimalVaccination>(
            "SELECT * FROM animal_vaccinations WHERE animal_id = ANY($1::uuid[]) \
             AND deleted_at IS NULL ORDER BY animal_id, administered_date DESC",
        )
        .bind(animal_ids)
        .fetch_all(pool)
        .await?;

        Ok(vaccinations)
    }

    /// 建立疫苗紀錄 — Service-driven audit
    pub async fn create_vaccination(
        pool: &PgPool,
        actor: &ActorContext,
        animal_id: Uuid,
        req: &CreateVaccinationRequest,
        idempotency: Option<&IdempotentRequest>,
    ) -> Result<AnimalVaccination> {
        let user = actor.require_user()?;
        let created_by = user.id;

        // 取得動物資訊用於 audit 顯示（Gemini PR #178 pattern）
        let animal = AnimalService::get_by_id(pool, animal_id).await?;

        let mut tx = pool.begin().await?;

        let id = Uuid::new_v4();
        if let Some(existing) = IdempotencyService::claim_tx(
            &mut tx,
            created_by,
            IdempotentOperation::VaccinationCreate,
            idempotency,
            id,
        )
        .await?
        {
            tx.rollback().await?;
            return sqlx::query_as("SELECT * FROM animal_vaccinations WHERE id = $1")
                .bind(existing)
                .fetch_optional(pool)
                .await?
                .ok_or_else(|| AppError::NotFound("疫苗紀錄不存在".into()));
        }

        let vaccination = sqlx::query_as::<_, AnimalVaccination>(
            r#"
            INSERT INTO animal_vaccinations (id, animal_id, administered_date, vaccine, deworming_dose, created_by, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, NOW())
            RETURNING *
            "#
        )
        .bind(id)
        .bind(animal_id)
        .bind(req.administered_date)
        .bind(&req.vaccine)
        .bind(&req.deworming_dose)
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let vaccine_name = vaccination.vaccine.as_deref().unwrap_or("未指定疫苗");
        let display = format!("[{}] {} - {}", iacuc, animal.ear_tag, vaccine_name);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "VACCINATION_CREATE",
                entity: Some(AuditEntity::new(
                    "animal_vaccination",
                    vaccination.id,
                    &display,
                )),
                data_diff: Some(DataDiff::create_only(&vaccination)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(vaccination)
    }

    /// 更新疫苗紀錄 — Service-driven audit
    pub async fn update_vaccination(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateVaccinationRequest,
    ) -> Result<AnimalVaccination> {
        let _ = actor.require_user()?;

        let mut tx = pool.begin().await?;

        // Gemini PR #181 HIGH：before snapshot 在 tx 內 + FOR UPDATE 鎖行，避免
        // 讀取到更新之間記錄被其他請求修改、DataDiff 失準。
        let before = sqlx::query_as::<_, AnimalVaccination>(
            "SELECT * FROM animal_vaccinations WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Vaccination not found".to_string()))?;

        let animal = AnimalService::get_by_id(pool, before.animal_id).await?;

        // Gemini PR #178 pattern：WHERE 加 deleted_at IS NULL 避免更新已軟刪除紀錄
        // vaccine / deworming_dose 刻意不用 COALESCE：前端編輯對話框每次都送出兩欄位的完整現況
        // （不是 sparse patch），null 代表「使用者明確清空」，COALESCE 會誤把清空解讀成「維持舊值」
        // 而讓清空操作靜默失敗（唯一呼叫端就是這個對話框，無其他 sparse-update 用途）
        let vaccination = sqlx::query_as::<_, AnimalVaccination>(
            r#"
            UPDATE animal_vaccinations SET
                administered_date = COALESCE($2, administered_date),
                vaccine = $3,
                deworming_dose = $4
            WHERE id = $1 AND deleted_at IS NULL
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(req.administered_date)
        .bind(&req.vaccine)
        .bind(&req.deworming_dose)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let vaccine_name = vaccination.vaccine.as_deref().unwrap_or("未指定疫苗");
        let display = format!("[{}] {} - {}", iacuc, animal.ear_tag, vaccine_name);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "VACCINATION_UPDATE",
                entity: Some(AuditEntity::new(
                    "animal_vaccination",
                    vaccination.id,
                    &display,
                )),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&vaccination))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(vaccination)
    }

    /// 軟刪除疫苗紀錄（含刪除原因）- GLP 合規 — Service-driven audit
    pub async fn soft_delete_vaccination_with_reason(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        reason: &str,
    ) -> Result<()> {
        let user = actor.require_user()?;
        let deleted_by = user.id;

        let mut tx = pool.begin().await?;

        // Gemini PR #181 HIGH：before snapshot 在 tx 內 + FOR UPDATE
        let before = sqlx::query_as::<_, AnimalVaccination>(
            "SELECT * FROM animal_vaccinations WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::NotFound("Vaccination not found".to_string()))?;

        let animal = AnimalService::get_by_id(pool, before.animal_id).await?;

        // Gemini PR #178 pattern：先 UPDATE + 檢查 rows_affected，避免假刪除審計
        let rows = sqlx::query(
            r#"
            UPDATE animal_vaccinations SET
                deleted_at = NOW(),
                deletion_reason = $2,
                deleted_by = $3
            WHERE id = $1 AND deleted_at IS NULL
            "#,
        )
        .bind(id)
        .bind(reason)
        .bind(deleted_by)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        if rows == 0 {
            return Err(AppError::NotFound("疫苗紀錄不存在或已被刪除".to_string()));
        }

        sqlx::query(
            r#"
            INSERT INTO change_reasons (entity_type, entity_id, change_type, reason, changed_by)
            VALUES ('vaccination', $1::text, 'DELETE', $2, $3)
            "#,
        )
        .bind(id.to_string())
        .bind(reason)
        .bind(deleted_by)
        .execute(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let vaccine_name = before.vaccine.as_deref().unwrap_or("未指定疫苗");
        let display = format!(
            "[{}] {} - {} (原因: {})",
            iacuc, animal.ear_tag, vaccine_name, reason
        );
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "VACCINATION_DELETE",
                entity: Some(AuditEntity::new("animal_vaccination", id, &display)),
                data_diff: Some(DataDiff::delete_only(&before)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(())
    }

    // ============================================
    // 犧牲/採樣紀錄
    // ============================================

    pub async fn get_sacrifice(pool: &PgPool, animal_id: Uuid) -> Result<Option<AnimalSacrifice>> {
        let sacrifice = sqlx::query_as::<_, AnimalSacrifice>(
            "SELECT * FROM animal_sacrifices WHERE animal_id = $1 AND voided_at IS NULL",
        )
        .bind(animal_id)
        .fetch_optional(pool)
        .await?;

        Ok(sacrifice)
    }

    /// 已作廢（誤登）的犧牲紀錄，供追溯原始內容。
    pub async fn list_voided_sacrifices(
        pool: &PgPool,
        animal_id: Uuid,
    ) -> Result<Vec<VoidedSacrifice>> {
        let rows = sqlx::query_as::<_, VoidedSacrifice>(
            "SELECT s.*, u.display_name AS voided_by_name \
             FROM animal_sacrifices s LEFT JOIN users u ON u.id = s.voided_by \
             WHERE s.animal_id = $1 AND s.voided_at IS NOT NULL ORDER BY s.voided_at DESC",
        )
        .bind(animal_id)
        .fetch_all(pool)
        .await?;

        Ok(rows)
    }

    /// N+1 修復：一次撈多隻動物的犧牲紀錄，供專案層級匯出／列印使用。
    /// 一隻動物至多一筆有效紀錄，呼叫端自行以 `animal_id` 建表查詢。
    pub async fn get_sacrifices_for_animals(
        pool: &PgPool,
        animal_ids: &[Uuid],
    ) -> Result<Vec<AnimalSacrifice>> {
        let sacrifices = sqlx::query_as::<_, AnimalSacrifice>(
            "SELECT * FROM animal_sacrifices \
             WHERE animal_id = ANY($1::uuid[]) AND voided_at IS NULL",
        )
        .bind(animal_ids)
        .fetch_all(pool)
        .await?;

        Ok(sacrifices)
    }

    /// 建立或更新犧牲紀錄 — Service-driven audit
    ///
    /// CRIT-02 修補：當 `confirmed_sacrifice = true` 且動物狀態可轉換時，
    /// 動物狀態 UPDATE 與 sacrifice upsert + audit 收歸同 tx，避免原本
    /// handler 層分兩次 pool 呼叫造成「sacrifice 已寫但 animal 未 euthanized」。
    pub async fn upsert_sacrifice(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
        req: &CreateSacrificeRequest,
    ) -> Result<AnimalSacrifice> {
        let animal_id = scope.id();
        let user = actor.require_user()?;
        let created_by = user.id;

        let mut tx = pool.begin().await?;

        // Gemini PR #183 HIGH：animal + before 都在 tx 內讀，animal 加 FOR UPDATE
        // 序列化狀態轉換，避免 race（兩個並發 confirmed_sacrifice 都通過檢查）
        let animal: crate::models::Animal =
            sqlx::query_as("SELECT * FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
                .bind(animal_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        // 無計畫動物的犧牲紀錄：非計畫內死亡（因病安樂死、年限死亡、出售後視同場內犧牲）
        // 本來就沒有 AUP，不能因為沒有計畫就無法登記犧牲、也就無法轉為 euthanized。
        // 與其他「須先有計畫」的紀錄（手術 / 病理 / 觀察 / 照護）不同，這裡改為條件放行：
        // - 僅限 view_all 類角色（`aup.protocol.view_all` 權限或審查／獸醫類角色）；
        //   handler 的 `AnimalWrite` 已先擋掉其他人，這裡於 service 層再驗一次作為縱深防禦。
        // - 確認犧牲（會轉為 euthanized）時，犧牲日期必填：沒有計畫可回溯，日期是唯一的時間依據。
        // 判斷用 tx 內鎖定的 `animal.iacuc_no`，與狀態轉換在同一個一致視圖。
        // 有計畫的動物行為完全不變。
        if animal.iacuc_no.is_none() {
            if !access::has_protocol_view_all(user) {
                return Err(AppError::BusinessRule(
                    "此動物尚未指派計畫（AUP），僅審查或獸醫類角色可登記其犧牲紀錄".into(),
                ));
            }
            if req.confirmed_sacrifice && req.sacrifice_date.is_none() {
                return Err(AppError::BusinessRule(
                    "此動物未指派計畫，確認犧牲時必須填寫犧牲日期".into(),
                ));
            }
        }

        let before = sqlx::query_as::<_, AnimalSacrifice>(
            "SELECT * FROM animal_sacrifices WHERE animal_id = $1 AND voided_at IS NULL",
        )
        .bind(animal_id)
        .fetch_optional(&mut *tx)
        .await?;

        // Gemini PR #183 HIGH：confirmed_sacrifice + 無法轉換時明確拒絕，避免
        // 產生「犧牲紀錄已確認但動物狀態未變更」的不一致（比照 sudden_death）。
        // can_transition_to 內部已處理 terminal 狀態，移除多餘 is_terminal 檢查。
        // 已是 euthanized 且**已有犧牲紀錄**者放行：安樂死單執行時會先轉狀態、並留一筆
        // 未確認的空白犧牲紀錄供執行者補填，若這裡拒絕，那筆紀錄永遠無法確認。
        // 沒有既有紀錄的 euthanized 動物仍拒絕，不得事後憑空新增一筆已確認的犧牲。
        let already_euthanized = animal.status == AnimalStatus::Euthanized && before.is_some();
        if req.confirmed_sacrifice
            && !already_euthanized
            && !animal.status.can_transition_to(AnimalStatus::Euthanized)
        {
            return Err(AppError::BadRequest(format!(
                "無法將「{}」狀態的動物標為安樂死",
                animal.status.display_name()
            )));
        }

        // C1 (GLP)：本函式是 upsert，`ON CONFLICT DO UPDATE` 會覆寫既有那一筆——
        // 已簽章鎖定的犧牲紀錄必須擋下，否則就是「簽章後仍可改」。
        // 其餘四張表的 update/delete 入口都有這道 guard，只有這裡漏掉
        // （2026-09-02 補；DB 層的 check_animal_sacrifices_locked_immutable_trigger
        // 也會擋，但那會是 500，這裡先擋才回得出 409）。
        if let Some(ref existing) = before {
            SignatureService::ensure_not_locked_uuid_tx(&mut tx, "sacrifice", existing.id).await?;
        }

        let sacrifice = sqlx::query_as::<_, AnimalSacrifice>(
            r#"
            INSERT INTO animal_sacrifices (
                animal_id, sacrifice_date, zoletil_dose, method_electrocution,
                method_bloodletting, method_other, sampling, sampling_other,
                blood_volume_ml, confirmed_sacrifice, created_by, created_at, updated_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, NOW(), NOW())
            ON CONFLICT (animal_id) WHERE voided_at IS NULL DO UPDATE SET
                sacrifice_date = EXCLUDED.sacrifice_date,
                zoletil_dose = EXCLUDED.zoletil_dose,
                method_electrocution = EXCLUDED.method_electrocution,
                method_bloodletting = EXCLUDED.method_bloodletting,
                method_other = EXCLUDED.method_other,
                sampling = EXCLUDED.sampling,
                sampling_other = EXCLUDED.sampling_other,
                blood_volume_ml = EXCLUDED.blood_volume_ml,
                confirmed_sacrifice = EXCLUDED.confirmed_sacrifice,
                updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(animal_id)
        .bind(req.sacrifice_date)
        .bind(&req.zoletil_dose)
        .bind(req.method_electrocution)
        .bind(req.method_bloodletting)
        .bind(&req.method_other)
        .bind(&req.sampling)
        .bind(&req.sampling_other)
        .bind(req.blood_volume_ml)
        .bind(req.confirmed_sacrifice)
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await?;

        // 犧牲確認時自動將動物狀態設為 euthanized；animal 已在 tx 內 FOR UPDATE 鎖住，
        // 此 UPDATE 安全。上方已驗過 can_transition_to，這裡無需重複檢查。
        if req.confirmed_sacrifice && !already_euthanized {
            mark_left(&mut tx, animal_id, AnimalStatus::Euthanized).await?;
        }

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let mut methods: Vec<&str> = Vec::new();
        if req.method_electrocution {
            methods.push("電擊");
        }
        if req.method_bloodletting {
            methods.push("放血");
        }
        if let Some(ref m) = req.method_other {
            methods.push(m);
        }
        let method_str = if methods.is_empty() {
            "未指定方式".to_string()
        } else {
            methods.join("+")
        };
        let display = format!("[{}] {} - {}", iacuc, animal.ear_tag, method_str);
        let data_diff = match &before {
            Some(b) => DataDiff::compute(Some(b), Some(&sacrifice)),
            None => DataDiff::create_only(&sacrifice),
        };
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "SACRIFICE_UPSERT",
                entity: Some(AuditEntity::new("animal_sacrifice", sacrifice.id, &display)),
                data_diff: Some(data_diff),
                request_context: None,
            },
        )
        .await?;

        // 簽章與確認同一筆交易：密碼錯誤時整筆回滾，動物狀態也不變。
        if let (true, Some(sig)) = (req.confirmed_sacrifice, &req.signature) {
            let content = SignatureService::fetch_sacrifice_content(&mut *tx, sacrifice.id).await?;
            SignatureService::sign_record_tx(
                &mut tx,
                pool,
                actor,
                "sacrifice",
                &sacrifice.id.to_string(),
                user.id,
                SignatureType::Confirm,
                &content,
                Some(&sig.password),
                sig.handwriting_svg.as_deref(),
                sig.stroke_data.as_ref(),
            )
            .await?;
            SignatureService::lock_record_uuid(&mut *tx, "sacrifice", sacrifice.id, user.id)
                .await?;
        }

        tx.commit().await?;
        Ok(sacrifice)
    }

    // ============================================
    // 猝死記錄
    // ============================================

    /// 取得動物的猝死記錄
    pub async fn get_sudden_death(
        pool: &PgPool,
        animal_id: Uuid,
    ) -> Result<Option<AnimalSuddenDeath>> {
        let record = sqlx::query_as::<_, AnimalSuddenDeath>(
            "SELECT * FROM animal_sudden_deaths WHERE animal_id = $1",
        )
        .bind(animal_id)
        .fetch_optional(pool)
        .await?;

        Ok(record)
    }

    /// 登記猝死 — Service-driven audit（CRIT-02 兩表變更合併為同 tx）
    pub async fn create_sudden_death(
        pool: &PgPool,
        actor: &ActorContext,
        animal_id: Uuid,
        req: &CreateSuddenDeathRequest,
    ) -> Result<AnimalSuddenDeath> {
        let user = actor.require_user()?;
        let created_by = user.id;

        let mut tx = pool.begin().await?;

        // Gemini PR #183 HIGH：animal 在 tx 內 + FOR UPDATE 鎖住，序列化狀態轉換
        let animal: crate::models::Animal =
            sqlx::query_as("SELECT * FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
                .bind(animal_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        // 驗證動物狀態可轉換到 SuddenDeath
        if !animal.status.can_transition_to(AnimalStatus::SuddenDeath) {
            return Err(AppError::BadRequest(format!(
                "無法將「{}」狀態的動物登記為猝死",
                animal.status.display_name()
            )));
        }

        // 建立猝死記錄
        let record = sqlx::query_as::<_, AnimalSuddenDeath>(
            r#"
            INSERT INTO animal_sudden_deaths (
                animal_id, discovered_at, discovered_by, probable_cause,
                iacuc_no, location, remark, requires_pathology, created_at
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NOW())
            RETURNING *
            "#,
        )
        .bind(animal_id)
        .bind(req.discovered_at)
        .bind(created_by)
        .bind(&req.probable_cause)
        .bind(&animal.iacuc_no)
        .bind(&req.location)
        .bind(&req.remark)
        .bind(req.requires_pathology)
        .fetch_one(&mut *tx)
        .await?;

        // animal 已鎖，此處無需額外 status check。
        mark_left(&mut tx, animal_id, AnimalStatus::SuddenDeath).await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!("[{}] {} - 猝死", iacuc, animal.ear_tag);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "SUDDEN_DEATH",
                entity: Some(AuditEntity::new(
                    "animal_sudden_deaths",
                    record.id,
                    &display,
                )),
                data_diff: Some(DataDiff::create_only(&record)),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(record)
    }

    // ============================================
    // 獸醫師功能
    // ============================================

    /// 標記獸醫師已讀
    pub async fn mark_vet_read(pool: &PgPool, animal_id: Uuid) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE animals SET
                vet_last_viewed_at = NOW(),
                updated_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(animal_id)
        .execute(pool)
        .await?;

        Ok(())
    }

    // add/get_vet_recommendation* 已隨 vet_recommendations 功能退役移除
    // （獸醫建議單一來源改為 animal_vet_advice_records，見 VetAdviceRecordService）。

    // ============================================
    // 版本歷史功能
    // ============================================

    /// 保存紀錄版本歷史
    pub(super) async fn save_record_version<T: serde::Serialize>(
        pool: &PgPool,
        record_type: &str,
        record_id: Uuid,
        snapshot: &T,
        changed_by: Uuid,
    ) -> Result<()> {
        let mut conn = pool.acquire().await?;
        Self::save_record_version_tx(&mut conn, record_type, record_id, snapshot, changed_by).await
    }

    /// 同 `save_record_version`，但寫在呼叫端的交易內。
    pub(super) async fn save_record_version_tx<T: serde::Serialize>(
        conn: &mut sqlx::PgConnection,
        record_type: &str,
        record_id: Uuid,
        snapshot: &T,
        changed_by: Uuid,
    ) -> Result<()> {
        // 取得當前最大版本號（migration 013 為 ASSIGNMENT cast，避免 text::version_record_type 遞迴，改為 record_type::text 比較）
        let max_version: Option<i32> = sqlx::query_scalar(
            "SELECT MAX(version_no) FROM record_versions WHERE record_type::text = $1 AND record_id = $2",
        )
        .bind(record_type)
        .bind(record_id)
        .fetch_one(&mut *conn)
        .await?;

        let next_version = max_version.unwrap_or(0) + 1;
        let snapshot_json = serde_json::to_value(snapshot).unwrap_or(serde_json::Value::Null);

        sqlx::query(
            r#"
            INSERT INTO record_versions (record_type, record_id, version_no, snapshot, changed_by, changed_at)
            VALUES ($1::version_record_type, $2, $3, $4, $5, NOW())
            "#
        )
        .bind(record_type)
        .bind(record_id)
        .bind(next_version)
        .bind(snapshot_json)
        .bind(changed_by)
        .execute(&mut *conn)
        .await?;

        Ok(())
    }

    // 版本歷史「讀取」單一實作為 `AnimalService::get_record_versions`
    // （services/animal/core/query.rs，供 observation/surgery handler 使用，
    // 有 animal_record_versions_type_cast 回歸測試）。此處原有的重複 reader 已移除，
    // 只保留 writer `save_record_version`（GLP 強制版本歷史）。

    // ============================================
    // 匯入功能
    // ============================================

    /// 建立匯入批次記錄
    pub async fn create_import_batch(
        pool: &PgPool,
        import_type: ImportType,
        file_name: &str,
        total_rows: i32,
        created_by: Uuid,
    ) -> Result<AnimalImportBatch> {
        let batch = sqlx::query_as::<_, AnimalImportBatch>(
            r#"
            INSERT INTO animal_import_batches (id, import_type, file_name, total_rows, status, created_by, created_at)
            VALUES ($1, $2, $3, $4, $5, $6, NOW())
            RETURNING *
            "#
        )
        .bind(Uuid::new_v4())
        .bind(import_type)
        .bind(file_name)
        .bind(total_rows)
        .bind(ImportStatus::Processing)
        .bind(created_by)
        .fetch_one(pool)
        .await?;

        Ok(batch)
    }

    /// 取得匯入批次列表
    pub async fn list_import_batches(pool: &PgPool, limit: i32) -> Result<Vec<AnimalImportBatch>> {
        let batches = sqlx::query_as::<_, AnimalImportBatch>(
            "SELECT * FROM animal_import_batches ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit)
        .fetch_all(pool)
        .await?;

        Ok(batches)
    }

    // ============================================
    // 匯出功能
    // ============================================
    // 匯出稽核走 user_activity_logs（handler 端 EXPORT_MEDICAL）。
    // 原 animal_export_records 從未有 migration 建表，寫入一律失敗，已移除。

    /// 取得動物完整病歷資料（用於匯出）
    pub async fn get_animal_medical_data(
        pool: &PgPool,
        animal_id: Uuid,
    ) -> Result<serde_json::Value> {
        let animal = AnimalService::get_by_id(pool, animal_id).await?;
        let observations = super::AnimalObservationService::list(pool, animal_id, None).await?;
        let surgeries = super::AnimalSurgeryService::list(pool, animal_id, None).await?;
        let weights = super::AnimalWeightService::list(pool, animal_id, None).await?;
        let vaccinations = Self::list_vaccinations(pool, animal_id, None).await?;
        let sacrifice = Self::get_sacrifice(pool, animal_id).await?;

        // R32-A8e（coderabbit PR #332）：JOIN source name 在 service 層；
        // handler 不再寫 SQL。為單動物匯出，single round-trip 即可。
        let mut animal_value = serde_json::to_value(&animal).unwrap_or_default();
        if let Some(obj) = animal_value.as_object_mut() {
            if let Some(source_id) = animal.source_id {
                let name: Option<String> =
                    sqlx::query_scalar("SELECT name FROM animal_sources WHERE id = $1")
                        .bind(source_id)
                        .fetch_optional(pool)
                        .await?;
                if let Some(name) = name {
                    obj.insert("source_name".into(), serde_json::Value::String(name));
                }
            }
        }

        let data = serde_json::json!({
            "animal": animal_value,
            "observations": observations,
            "surgeries": surgeries,
            "weights": weights,
            "vaccinations": vaccinations,
            "sacrifice": sacrifice,
        });

        Ok(data)
    }

    /// 取得計劃下所有動物病歷資料（用於匯出）
    ///
    /// R32-A8e bug fix（coderabbit PR #332）：source name 改 batch query
    /// （`WHERE id = ANY($1::uuid[])`），避免 N animals → N round-trips。
    pub async fn get_project_medical_data(
        pool: &PgPool,
        iacuc_no: &str,
    ) -> Result<serde_json::Value> {
        let animals = sqlx::query_as::<_, Animal>(
            "SELECT * FROM animals WHERE iacuc_no = $1 AND deleted_at IS NULL ORDER BY id",
        )
        .bind(iacuc_no)
        .fetch_all(pool)
        .await?;

        // 一次撐所有 source names
        let source_ids: Vec<Uuid> = animals.iter().filter_map(|a| a.source_id).collect();
        let source_map: std::collections::HashMap<Uuid, String> = if source_ids.is_empty() {
            std::collections::HashMap::new()
        } else {
            sqlx::query_as::<_, (Uuid, String)>(
                "SELECT id, name FROM animal_sources WHERE id = ANY($1::uuid[])",
            )
            .bind(&source_ids)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
        };

        // N+1 修復：原本每隻動物各打 5 次查詢（觀察／手術／體重／疫苗／犧牲），
        // 一個計畫 N 隻動物就是 5N 次 round-trip。改為五次批次查詢後在記憶體分組，
        // 總查詢數固定為 2 + 5。（source name 的 batch 化早在 PR #332 就做過，
        // 這五個當時沒跟上。）
        let animal_ids: Vec<Uuid> = animals.iter().map(|a| a.id).collect();

        let mut observations_by_animal: std::collections::HashMap<Uuid, Vec<_>> =
            std::collections::HashMap::new();
        for o in super::AnimalObservationService::list_for_animals(pool, &animal_ids).await? {
            observations_by_animal
                .entry(o.animal_id)
                .or_default()
                .push(o);
        }
        let mut surgeries_by_animal: std::collections::HashMap<Uuid, Vec<_>> =
            std::collections::HashMap::new();
        for s in super::AnimalSurgeryService::list_for_animals(pool, &animal_ids).await? {
            surgeries_by_animal.entry(s.animal_id).or_default().push(s);
        }
        let mut weights_by_animal: std::collections::HashMap<Uuid, Vec<_>> =
            std::collections::HashMap::new();
        for w in super::AnimalWeightService::list_for_animals(pool, &animal_ids).await? {
            weights_by_animal.entry(w.animal_id).or_default().push(w);
        }
        let mut vaccinations_by_animal: std::collections::HashMap<Uuid, Vec<_>> =
            std::collections::HashMap::new();
        for v in Self::list_vaccinations_for_animals(pool, &animal_ids).await? {
            vaccinations_by_animal
                .entry(v.animal_id)
                .or_default()
                .push(v);
        }
        let mut sacrifice_by_animal: std::collections::HashMap<Uuid, AnimalSacrifice> =
            Self::get_sacrifices_for_animals(pool, &animal_ids)
                .await?
                .into_iter()
                .map(|s| (s.animal_id, s))
                .collect();

        let mut animal_data = Vec::new();
        for animal in animals {
            // 查無紀錄的動物不會出現在批次結果中，取空 Vec / None 與原本逐隻查詢等價。
            let observations = observations_by_animal
                .remove(&animal.id)
                .unwrap_or_default();
            let surgeries = surgeries_by_animal.remove(&animal.id).unwrap_or_default();
            let weights = weights_by_animal.remove(&animal.id).unwrap_or_default();
            let vaccinations = vaccinations_by_animal
                .remove(&animal.id)
                .unwrap_or_default();
            let sacrifice = sacrifice_by_animal.remove(&animal.id);

            let mut animal_value = serde_json::to_value(&animal).unwrap_or_default();
            if let Some(obj) = animal_value.as_object_mut() {
                if let Some(sid) = animal.source_id {
                    if let Some(name) = source_map.get(&sid) {
                        obj.insert(
                            "source_name".into(),
                            serde_json::Value::String(name.clone()),
                        );
                    }
                }
            }

            animal_data.push(serde_json::json!({
                "animal": animal_value,
                "observations": observations,
                "surgeries": surgeries,
                "weights": weights,
                "vaccinations": vaccinations,
                "sacrifice": sacrifice,
            }));
        }

        Ok(serde_json::json!({
            "iacuc_no": iacuc_no,
            "animals": animal_data,
        }))
    }

    // ============================================
    // 病理報告功能
    // ============================================

    /// 取得病理報告
    pub async fn get_pathology_report(
        pool: &PgPool,
        animal_id: Uuid,
    ) -> Result<Option<crate::models::AnimalPathologyReport>> {
        let report = sqlx::query_as::<_, crate::models::AnimalPathologyReport>(
            "SELECT * FROM animal_pathology_reports WHERE animal_id = $1",
        )
        .bind(animal_id)
        .fetch_optional(pool)
        .await?;

        Ok(report)
    }

    /// 建立或更新病理報告 — Service-driven audit
    pub async fn upsert_pathology_report(
        pool: &PgPool,
        actor: &ActorContext,
        scope: access::Scoped<access::AnimalWrite>,
    ) -> Result<crate::models::AnimalPathologyReport> {
        let animal_id = scope.id();
        let user = actor.require_user()?;
        let created_by = user.id;

        // 計畫前置需求：病理報告為 AUP 管制的實驗結果，須先指派計畫
        access::require_animal_has_protocol(pool, animal_id).await?;

        let animal = AnimalService::get_by_id(pool, animal_id).await?;
        let before = Self::get_pathology_report(pool, animal_id).await?;

        let mut tx = pool.begin().await?;

        let report = sqlx::query_as::<_, crate::models::AnimalPathologyReport>(
            r#"
            INSERT INTO animal_pathology_reports (animal_id, created_by, created_at, updated_at)
            VALUES ($1, $2, NOW(), NOW())
            ON CONFLICT (animal_id) DO UPDATE SET updated_at = NOW()
            RETURNING *
            "#,
        )
        .bind(animal_id)
        .bind(created_by)
        .fetch_one(&mut *tx)
        .await?;

        let iacuc = animal.iacuc_no.as_deref().unwrap_or("未指派");
        let display = format!("[{}] {}", iacuc, animal.ear_tag);
        let data_diff = match &before {
            Some(b) => DataDiff::compute(Some(b), Some(&report)),
            None => DataDiff::create_only(&report),
        };
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "PATHOLOGY_UPSERT",
                entity: Some(AuditEntity::new("animal_pathology", report.id, &display)),
                data_diff: Some(data_diff),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok(report)
    }
    // ============================================
    // 匯入匯出批次管理
    // ============================================

    /// 更新匯入批次狀態
    pub async fn update_import_batch_status(
        pool: &PgPool,
        id: Uuid,
        status: crate::models::ImportStatus,
        success_count: i32,
        error_count: i32,
        error_details: Option<&serde_json::Value>,
    ) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE animal_import_batches SET
                status = $2,
                success_count = $3,
                error_count = $4,
                error_details = $5,
                completed_at = NOW()
            WHERE id = $1
            "#,
        )
        .bind(id)
        .bind(status)
        .bind(success_count)
        .bind(error_count)
        .bind(error_details)
        .execute(pool)
        .await?;

        Ok(())
    }
}
