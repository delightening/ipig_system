use sqlx::PgPool;
use uuid::Uuid;

use super::super::species_link::SpeciesLink;
use super::super::utils::AnimalUtils;
use super::super::AnimalService;
use super::IacucChangeInfo;
use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::{AuditRedact, DataDiff},
        Animal, AnimalBreed, AnimalStatus, UpdateAnimalRequest,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// `IACUC_CHANGE` 稽核事件的 before/after 快照：只放時間軸要顯示的欄位。
///
/// 為什麼不直接用整隻 `Animal`：完整 diff 已在同一筆更新的 `ANIMAL_UPDATE` 事件裡；
/// 這個事件要讓時間軸（`GET /animals/{id}/events`）直接讀出「舊 → 新」與實際日期。
/// 先前這筆事件的 `data_diff` 是空的，時間軸因此永遠顯示「(無) → (無)」。
#[derive(serde::Serialize)]
struct IacucChangeSnapshot {
    iacuc_no: Option<String>,
    /// 實驗分配日期。**只在首次分配（舊值沒有 IACUC No.）時放**：
    /// `animals.experiment_date` 只有一格，之後轉換計畫時它仍是最初的分配日，
    /// 放進去會讓時間軸把「最初分配日」誤當成「這次轉換的實際日期」。
    #[serde(skip_serializing_if = "Option::is_none")]
    experiment_date: Option<chrono::NaiveDate>,
}

impl AuditRedact for IacucChangeSnapshot {}

impl IacucChangeSnapshot {
    /// 由更新前後的動物組出 (before, after) 快照。
    fn pair(before: &Animal, after: &Animal) -> (Self, Self) {
        let first_assignment = before.iacuc_no.is_none();
        (
            Self {
                iacuc_no: before.iacuc_no.clone(),
                experiment_date: None,
            },
            Self {
                iacuc_no: after.iacuc_no.clone(),
                experiment_date: if first_assignment {
                    after.experiment_date
                } else {
                    None
                },
            },
        )
    }
}

impl AnimalService {
    /// 歷史 `IACUC_CHANGE` 事件的 before/after 回補（給 `GET /animals/{id}/events` 用）。
    /// 解析規則與限制見 [`AnimalUtils::iacuc_change_data_from_display`]。
    pub fn iacuc_change_data_from_display(
        display: &str,
    ) -> Option<(serde_json::Value, serde_json::Value)> {
        AnimalUtils::iacuc_change_data_from_display(display)
    }

    /// 更新動物 — Service-driven audit
    ///
    /// 回傳 (Animal, Option<IacucChangeInfo>)；IACUC 變更時 service 內先寫一筆
    /// IACUC_CHANGE（含 before/after），再寫 ANIMAL_UPDATE（含完整 before/after
    /// diff）。同 tx：UPDATE animal + UPDATE pens.current_count + audit(es)。
    pub async fn update(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateAnimalRequest,
    ) -> Result<(Animal, Option<IacucChangeInfo>)> {
        Self::update_inner(pool, actor, id, req, true).await
    }

    /// 歷史資料補登（Excel 匯入、舊系統犧牲補登）專用：計畫編號可以是已結案或
    /// 不在本系統的舊計畫，因此不檢查計畫是否可分配，也不檢查隔離期；其餘規則與 [`Self::update`] 相同。
    pub(in crate::services::animal) async fn update_from_history(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateAnimalRequest,
    ) -> Result<(Animal, Option<IacucChangeInfo>)> {
        Self::update_inner(pool, actor, id, req, false).await
    }

    /// 這次更新是否因為計畫編號而把「未分配」的動物分配進實驗。
    ///
    /// 計畫有變更就算。計畫原本就在、狀態卻停在未分配的舊資料，要連同**新的**實驗日期一起
    /// 送出才算：只改備註或欄位時不該順便改狀態，也不該替使用者猜分配日。
    fn plan_assigns_animal(
        before: &Animal,
        req: &UpdateAnimalRequest,
        iacuc_no: Option<&str>,
        plan_changed: bool,
    ) -> bool {
        before.status == AnimalStatus::Unassigned
            && matches!(req.status, None | Some(AnimalStatus::Unassigned))
            && iacuc_no.is_some()
            && (plan_changed
                || (req.experiment_date.is_some() && req.experiment_date != before.experiment_date))
    }

    async fn update_inner(
        pool: &PgPool,
        actor: &ActorContext,
        id: Uuid,
        req: &UpdateAnimalRequest,
        require_assignable_protocol: bool,
    ) -> Result<(Animal, Option<IacucChangeInfo>)> {
        let user = actor.require_user()?;
        let updated_by = user.id;

        // 實驗日期不可是未來日期（補登過去的分配日期是正常用途，未來日期會讓時間軸與
        // 之後依日期的計算出錯）。只擋請求有帶的值，不回頭檢查既有資料。
        if let Some(experiment_date) = req.experiment_date {
            AnimalUtils::ensure_experiment_date_not_future(
                experiment_date,
                crate::time::today_taiwan_naive(),
            )?;
        }

        // 欄位指派的驗證（可收容、容量）移到取得 before 之後：要知道動物「目前」在哪一欄，
        // 才能分辨「真的換欄」與「原欄原樣回填」——後者不該被容量檢查擋下
        // （滿欄時把自己算成佔位，會讓整份表單的一般儲存失敗）。

        let mut tx = pool.begin().await?;

        // Gemini PR #184 MED：完整 before snapshot 在 tx 內 + FOR UPDATE 鎖行
        // （與 optimistic lock 互補；FOR UPDATE 保證 diff 計算時的 before 與
        // commit 時的 animal 狀態一致）
        let before: Animal =
            sqlx::query_as("SELECT * FROM animals WHERE id = $1 AND deleted_at IS NULL FOR UPDATE")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::NotFound("動物不存在".to_string()))?;

        let current_status = before.status;
        let existing_iacuc = before.iacuc_no.clone();

        // 計畫編號：沒帶＝不變，空字串＝清除（填錯計畫時改回沒有計畫）。
        // 只有未分配的動物能清除；進入實驗後，計畫是紀錄的一部分。
        let requested_iacuc = req.iacuc_no.as_deref().filter(|s| !s.trim().is_empty());
        let clearing_iacuc =
            req.iacuc_no.is_some() && requested_iacuc.is_none() && existing_iacuc.is_some();
        if clearing_iacuc
            && (current_status != AnimalStatus::Unassigned
                || req.status.is_some_and(|s| s != AnimalStatus::Unassigned))
        {
            return Err(AppError::BadRequest(
                "只有維持「未分配」的動物可以清除計畫編號".to_string(),
            ));
        }

        if let Some(new_status) = req.status {
            if current_status != new_status && !current_status.can_transition_to(new_status) {
                return Err(AppError::BadRequest(format!(
                    "無法從「{}」轉換到「{}」",
                    current_status.display_name(),
                    new_status.display_name()
                )));
            }

            if new_status == AnimalStatus::InExperiment
                && requested_iacuc.is_none()
                && existing_iacuc.is_none()
            {
                return Err(AppError::BadRequest(
                    "分配實驗需要指定 IACUC No.".to_string(),
                ));
            }

            if current_status == AnimalStatus::Completed && new_status == AnimalStatus::Transferred
            {
                return Err(AppError::BadRequest("動物轉讓請使用轉讓 API".to_string()));
            }

            // 死亡必須留下對應紀錄，不得直接改狀態（2026-12-24 使用者裁定）。
            if current_status != new_status
                && matches!(
                    new_status,
                    AnimalStatus::Euthanized | AnimalStatus::SuddenDeath
                )
            {
                return Err(AppError::BadRequest(
                    "不可直接將動物改為死亡狀態，請使用安樂死單、犧牲紀錄或猝死登記".to_string(),
                ));
            }
        }

        if current_status == AnimalStatus::InExperiment {
            if let Some(new_iacuc) = requested_iacuc {
                if let Some(ref old) = existing_iacuc {
                    if old != new_iacuc {
                        return Err(AppError::BadRequest(
                            "實驗中的動物不可更改 IACUC No.".to_string(),
                        ));
                    }
                }
            }
        }

        let iacuc_change = if clearing_iacuc {
            Some(IacucChangeInfo {
                old_iacuc_no: existing_iacuc.clone(),
                new_iacuc_no: None,
            })
        } else if let Some(new_iacuc) = requested_iacuc {
            let changed = match &existing_iacuc {
                Some(old) => old != new_iacuc,
                None => true,
            };
            if changed {
                Some(IacucChangeInfo {
                    old_iacuc_no: existing_iacuc.clone(),
                    new_iacuc_no: Some(new_iacuc.to_string()),
                })
            } else {
                None
            }
        } else {
            None
        };

        // 未分配的動物填了計畫編號就是分配，自動轉為「實驗中」（使用者 2026-12-26 裁定）。
        // 歷史補登（犧牲補登）不轉：計畫可能早已結案，之後會由犧牲紀錄決定狀態。
        let assigned_by_plan = require_assignable_protocol
            && Self::plan_assigns_animal(&before, req, requested_iacuc, iacuc_change.is_some());
        let new_status = if assigned_by_plan {
            Some(AnimalStatus::InExperiment)
        } else {
            req.status
        };
        let is_assigning_to_experiment = new_status == Some(AnimalStatus::InExperiment);

        // 只驗證「換了計畫」或「因計畫而分配」的情況：整份表單送出會帶原值，
        // 原計畫後來結案不該擋住其他欄位。
        if let Some(iacuc_no) = requested_iacuc
            .filter(|_| require_assignable_protocol && (iacuc_change.is_some() || assigned_by_plan))
        {
            Self::ensure_protocol_assignable(&mut tx, iacuc_no).await?;
        }

        // 隔離期以「實際分配日」判斷，補登過去的分配也適用（TU-03-07 §6.3）。
        if require_assignable_protocol
            && current_status != AnimalStatus::InExperiment
            && (is_assigning_to_experiment || (iacuc_change.is_some() && !clearing_iacuc))
        {
            let assigned_on = req
                .experiment_date
                .or(before.experiment_date)
                .unwrap_or_else(crate::time::today_taiwan_naive);
            Self::ensure_quarantine_done(&mut tx, &[id], assigned_on).await?;
        }

        // 本次更新後的有效狀態（SQL COALESCE($2, status) 的 Rust 對應）。
        // #999 follow-up High 修復：舊 SQL `CASE WHEN status = 'euthanized'` 讀到的是
        // **更新前**的舊值，「正要轉入終態」的那次更新反而落入 ELSE 保留舊 pen_location，
        // 殘留資料持續生成（migration 135 只做過一次歷史清理）。改以有效（新）狀態在
        // Rust 端算出離場旗標（$12，Rust 為單一事實來源，SQL 不寫死狀態字串）：
        // 離場（安樂死/猝死/轉讓）一律強制清空 pen_location，與 medical/euthanasia
        // 專用流程的清除行為一致。
        let effective_status = new_status.unwrap_or(current_status);
        let leaving_facility = !effective_status.is_active_in_facility();

        if leaving_facility {
            if let Some(ref loc) = req.pen_location {
                if !loc.trim().is_empty() {
                    return Err(AppError::BadRequest(
                        "已犧牲、猝死或轉讓的動物無法移動到欄位".to_string(),
                    ));
                }
            }
            // pen_id 同樣拒絕指派（CodeRabbit #1006 Major）：SQL 走 COALESCE($10, pen_id)，
            // 放行會讓離場動物被指到新欄位。**既有** pen_id 刻意保留不清——與
            // medical/euthanasia 專用流程一致（留「死亡時所在欄」FK 供追溯），
            // 欄位計數皆以 status 過濾、不受殘留 pen_id 影響。
            if req.pen_id.is_some() {
                return Err(AppError::BadRequest(
                    "已犧牲、猝死或轉讓的動物無法指派欄位".to_string(),
                ));
            }
        }

        // B 方案第 2 階段（使用者 2026-11-13 裁定，兩套欄位資料改為以 pen_id 為唯一來源）：
        // 前端移動／編輯只送 pen_location 文字，過去 pen_id 與在欄頭數因此不會跟著動。
        // 現在由後端把代碼解析成 pen_id（找不到或有歧義 → 400），並以解析出的欄位代碼
        // 回寫 pen_location，兩欄在寫入當下一致。離場動物不解析（上面已拒絕指派）。
        //
        // 沒換欄位（含「整份表單原樣送出」帶原值、空白）就完全不解析也不重驗：動物所在的欄位
        // 後來被停用時，重新解析會回 400，使用者連這隻動物的其他欄位都改不了。
        // 解析與容量驗證都用交易連線（`&mut tx`），不再向連線池要第二條連線——
        // 此處已持有動物列鎖，高併發時所有連線都卡在等第二條會逾時。
        // 兩個欄位都給時 `pen_request_is_unchanged` 一律回 false（要解析），但解析只認啟用中的欄位；
        // 所以先確認「帶的是目前的 id 與該欄位的實際代碼」——是的話仍是沒換欄位，停用的欄位也不擋。
        let pen_unchanged = !leaving_facility
            && (Self::pen_request_is_unchanged(
                req.pen_id,
                req.pen_location.as_deref(),
                before.pen_id,
                before.pen_location.as_deref(),
            ) || Self::pen_request_matches_current_pen(
                &mut tx,
                req.pen_id,
                req.pen_location.as_deref(),
                before.pen_id,
            )
            .await?);
        let target_pen = if leaving_facility || pen_unchanged {
            None
        } else {
            Self::resolve_pen_target(&mut tx, req.pen_id, req.pen_location.as_deref()).await?
        };
        if let Some(ref pen) = target_pen {
            if Some(pen.id) != before.pen_id {
                // 驗證前先鎖欄位列（新欄＋原本所在的舊欄，依 id 排序）：容量是現數在欄動物數，
                // 沒有鎖的話兩個請求同時搬進同一個只剩一個空位的欄位會超收；舊欄也要鎖，因為
                // 結尾會重算新舊兩欄的頭數，兩個方向相反的搬移若鎖的順序不同會死鎖。
                let lock_ids: Vec<Uuid> = before.pen_id.into_iter().chain([pen.id]).collect();
                Self::lock_pens_for_assignment(&mut tx, &lock_ids).await?;
                Self::validate_pen_for_assignment(&mut tx, pen.id).await?;
                // 地板面積要靠體重算：完全沒有體重的動物不可放入（只擋換欄位，原欄回填不受影響）
                Self::ensure_animal_has_weight(&mut tx, id).await?;
            }
        }

        // 有解析出欄位 → 以該欄位的代碼回寫；沒解析（離場、沒換欄位、空白）→ 綁 None，
        // SQL 端 `COALESCE($3, pen_location)` 保留原值（離場終態由 SQL 無條件清空，
        // `$3` 不會被讀取，Rust 端綁 None 保持語意一致）。
        // 過去空白位置會落到 `format_pen_location` 變成空字串，造成文字清空而 pen_id 還在的不一致。
        let pen_location_bind = target_pen.as_ref().map(|pen| pen.code.clone());

        let old_pen_id = before.pen_id;

        // R86-5：species_id 是動物種類的真相源，不可讓 COALESCE 直接寫入未經檢查的值
        // （不存在／已停用／非葉節點）。驗證比照建立流程 SpeciesLink::resolve_from_species，
        // 並同步重推 breed——否則會產生 species_id 與 breed 矛盾的列。
        //
        // 只在「真的要換」時才驗證（Qodo review 於 #125 指出）：resolve_from_species 會
        // 拒絕已停用的物種，但合法存在的舊資料可能就是停用物種（例如 LYD 透過
        // resolve_from_breed 的相容路徑建立，刻意不做 is_active 檢查）。若呼叫端只是把
        // 動物目前的 species_id 原樣回填（常見於「整份表單送出」型的編輯流程，即使
        // 沒改這格也會帶原值），不應該讓這次更新因為物種本身停用而 400——那不是使用者
        // 想改的東西。
        let new_breed: Option<AnimalBreed> = match req.species_id {
            Some(species_id) if Some(species_id) != before.species_id => {
                // 先鎖目前欄位，再鎖物種列，與建立流程（欄位 → 物種）的順序一致：
                // 結尾一定會重算目前欄位的頭數而需要它的列鎖，若先拿物種鎖再等欄位鎖，
                // 會和「持有欄位鎖、等物種鎖」的建立互相等待而死鎖。已鎖過的欄位再鎖是無害的。
                if let Some(pen_id) = before.pen_id {
                    Self::lock_pens_for_assignment(&mut tx, &[pen_id]).await?;
                }
                let (_, breed) = SpeciesLink::resolve_from_species(&mut tx, species_id).await?;
                Some(breed)
            }
            _ => None,
        };

        let animal = sqlx::query_as::<_, Animal>(
            r#"
            UPDATE animals SET
                status = COALESCE($2, status),
                pen_location = CASE WHEN $12 THEN NULL ELSE COALESCE($3, pen_location) END,
                pen_id = COALESCE($10, pen_id),
                species_id = COALESCE($11, species_id),
                breed = COALESCE($13, breed),
                iacuc_no = CASE WHEN $15 THEN NULL ELSE COALESCE($4, iacuc_no) END,
                -- 首次分配（轉入實驗中且尚無實驗日期）：請求有帶日期就採用（補登過去的分配），
                -- 沒帶才用今天。舊寫法無條件取 CURRENT_DATE，補登時填的過去日期會被蓋掉。
                experiment_date = CASE WHEN $15 THEN NULL WHEN $7 AND experiment_date IS NULL THEN COALESCE($5, $14) ELSE COALESCE($5, experiment_date) END,
                remark = COALESCE($6, remark),
                experiment_assigned_by = CASE WHEN $7 THEN $8 ELSE experiment_assigned_by END,
                -- 正式分配進實驗時清空預約，與 `batch_assign` 一致；留著會擋住原預約計畫結案
                reserved_protocol_id = CASE WHEN $7 THEN NULL ELSE reserved_protocol_id END,
                reserved_planned_experiment_id =
                    CASE WHEN $7 THEN NULL ELSE reserved_planned_experiment_id END,
                version = version + 1,
                updated_at = NOW()
            WHERE id = $1
            AND deleted_at IS NULL
            AND ($9::INT IS NULL OR version = $9)
            RETURNING *
            "#,
        )
        .bind(id)
        .bind(new_status)
        .bind(&pen_location_bind)
        .bind(requested_iacuc)
        .bind(req.experiment_date)
        .bind(&req.remark)
        .bind(is_assigning_to_experiment)
        .bind(updated_by)
        .bind(req.version)
        .bind(target_pen.as_ref().map(|pen| pen.id))
        .bind(req.species_id)
        .bind(leaving_facility)
        .bind(new_breed)
        .bind(crate::time::today_taiwan_naive())
        .bind(clearing_iacuc)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| {
            AppError::Conflict("此記錄已被其他人修改，請重新載入後再試。".to_string())
        })?;

        // 更新 pen current_count（同 tx；舊 pen 和新 pen）
        let new_pen_id = animal.pen_id;
        // 依 id 排序去重：舊寫法用 HashSet，迭代順序不固定；兩個方向相反的搬移若以不同順序
        // UPDATE 這兩個欄位列，會互相等待而死鎖（回 500）。固定順序與上面鎖欄位的順序一致。
        let mut pen_ids_to_update: Vec<Uuid> =
            [old_pen_id, new_pen_id].iter().filter_map(|p| *p).collect();
        pen_ids_to_update.sort();
        pen_ids_to_update.dedup();
        // 重算前先以獨立語句鎖住這些欄位列：重算的子查詢用「語句開始時」的快照，若直接在
        // UPDATE 裡等別人的欄位列鎖，等到之後寫入的頭數會漏掉等待期間提交的動物。先鎖
        // （搬移時已持有則不會等待），下一句 UPDATE 才以新快照計數。
        Self::lock_pens_for_assignment(&mut tx, &pen_ids_to_update).await?;
        for pid in pen_ids_to_update {
            sqlx::query(
                "UPDATE pens SET current_count = (SELECT COUNT(*) FROM animals WHERE pen_id = $1 AND deleted_at IS NULL AND status NOT IN ('euthanized', 'sudden_death', 'transferred')) WHERE id = $1"
            )
            .bind(pid)
            .execute(&mut *tx)
            .await?;
        }

        // IACUC_CHANGE 先寫入（時間軸上可獨立查詢）
        // 完整 before/after diff 在 ANIMAL_UPDATE 事件內；此事件重點在顯示轉換軌跡，
        // 所以 before/after 只放時間軸要用的欄位（見 `IacucChangeSnapshot`）。
        if let Some(ref change) = iacuc_change {
            let old = change.old_iacuc_no.as_deref().unwrap_or("(無)");
            let new = change.new_iacuc_no.as_deref().unwrap_or("(無)");
            let display = format!("[{old} → {new}] {}", animal.ear_tag);
            let (before_snapshot, after_snapshot) = IacucChangeSnapshot::pair(&before, &animal);
            AuditService::log_activity_tx(
                &mut tx,
                actor,
                ActivityLogEntry {
                    event_category: "ANIMAL",
                    event_type: "IACUC_CHANGE",
                    entity: Some(AuditEntity::new("animal", id, &display)),
                    data_diff: Some(DataDiff::compute(
                        Some(&before_snapshot),
                        Some(&after_snapshot),
                    )),
                    request_context: None,
                },
            )
            .await?;
        }

        // 一般 ANIMAL_UPDATE（包含完整 before/after diff）
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "ANIMAL_UPDATE",
                entity: Some(AuditEntity::new("animal", id, &animal.ear_tag)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&animal))),
                request_context: None,
            },
        )
        .await?;

        tx.commit().await?;
        Ok((animal, iacuc_change))
    }
}
