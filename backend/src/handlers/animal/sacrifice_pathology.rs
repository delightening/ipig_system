// 犧牲/安樂死 + 病理報告 Handlers

use axum::{
    extract::{Path, State},
    Extension, Json,
};
use uuid::Uuid;

use crate::{
    middleware::{ActorContext, CurrentUser},
    models::{AnimalPathologyReport, AnimalSacrifice, CreateSacrificeRequest, VoidedSacrifice},
    require_permission,
    services::{access, AnimalMedicalService},
    AppError, AppState, Result,
};

// ============================================
// 犧牲/安樂死記錄管理
// ============================================

/// 取得動物的犧牲記錄
#[utoipa::path(get, path = "/api/v1/animals/{animal_id}/sacrifice", params(("animal_id" = Uuid, Path, description = "動物 ID")), responses((status = 200, description = "犧牲紀錄（尚無則為 null）", body = Option<AnimalSacrifice>), (status = 401, description = "未授權")), tag = "動物子模組", security(("bearer" = [])))]
pub async fn get_animal_sacrifice(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(animal_id): Path<Uuid>,
) -> Result<Json<Option<AnimalSacrifice>>> {
    // SEC-IDOR: v2 審計發現原始修復遺漏此端點
    access::require_animal_read_access(&state.db, &current_user, animal_id).await?;
    let sacrifice = AnimalMedicalService::get_sacrifice(&state.db, animal_id).await?;
    Ok(Json(sacrifice))
}

/// 列出動物已作廢（誤登）的犧牲記錄
#[utoipa::path(get, path = "/api/v1/animals/{animal_id}/sacrifice/voided", params(("animal_id" = Uuid, Path, description = "動物 ID")), responses((status = 200, description = "已作廢的犧牲紀錄", body = [VoidedSacrifice]), (status = 401, description = "未授權")), tag = "動物子模組", security(("bearer" = [])))]
pub async fn list_voided_sacrifices(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(animal_id): Path<Uuid>,
) -> Result<Json<Vec<VoidedSacrifice>>> {
    access::require_animal_read_access(&state.db, &current_user, animal_id).await?;
    let records = AnimalMedicalService::list_voided_sacrifices(&state.db, animal_id).await?;
    Ok(Json(records))
}

/// 建立或更新犧牲記錄
#[utoipa::path(post, path = "/api/v1/animals/{animal_id}/sacrifice", params(("animal_id" = Uuid, Path, description = "動物 ID")), request_body = CreateSacrificeRequest, responses((status = 200, description = "建立或更新成功", body = AnimalSacrifice), (status = 400, description = "驗證失敗"), (status = 401, description = "未授權")), tag = "動物子模組", security(("bearer" = [])))]
pub async fn upsert_animal_sacrifice(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(animal_id): Path<Uuid>,
    Json(req): Json<CreateSacrificeRequest>,
) -> Result<Json<AnimalSacrifice>> {
    require_permission!(current_user, "animal.record.create");
    // R75-2: 計畫綁定紀錄寫入限自己計畫（原 upsert 僅 service has_protocol 前置、缺擁有權守衛）
    let scope =
        access::Scoped::<access::AnimalWrite>::authorize(&state.db, &current_user, animal_id)
            .await?;

    // 確認犧牲即須簽章，權限與單獨簽章端點（POST /signatures/sacrifice/{id}）一致。
    // 歷史補登（backfill_sacrifice_from_legacy）直接走 service，不受此限。
    if req.confirmed_sacrifice {
        require_permission!(current_user, "animal.record.sacrifice");
        if req.signature.as_ref().is_none_or(|s| s.password.is_empty()) {
            return Err(AppError::Validation(
                "確認犧牲時須一併簽名，請輸入登入密碼".into(),
            ));
        }
    }

    // Audit + animal 狀態轉換（若 confirmed_sacrifice）已收進 service 層（SACRIFICE_UPSERT，tx 內）
    let actor = ActorContext::User(current_user.clone());
    let sacrifice = AnimalMedicalService::upsert_sacrifice(&state.db, &actor, scope, &req).await?;
    Ok(Json(sacrifice))
}

// ============================================
// 病理報告管理
// ============================================

/// 取得動物的病理報告
#[utoipa::path(get, path = "/api/v1/animals/{animal_id}/pathology", params(("animal_id" = Uuid, Path, description = "動物 ID")), responses((status = 200, description = "病理報告（尚無則為 null）", body = Option<AnimalPathologyReport>), (status = 401, description = "未授權")), tag = "動物子模組", security(("bearer" = [])))]
pub async fn get_animal_pathology_report(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(animal_id): Path<Uuid>,
) -> Result<Json<Option<AnimalPathologyReport>>> {
    require_permission!(current_user, "animal.pathology.view");
    // SEC-IDOR: v2 審計追加 — 權限檢查外需同時驗證計畫歸屬
    access::require_animal_read_access(&state.db, &current_user, animal_id).await?;

    let report = AnimalMedicalService::get_pathology_report(&state.db, animal_id).await?;
    Ok(Json(report))
}

/// 建立或更新病理報告
#[utoipa::path(post, path = "/api/v1/animals/{animal_id}/pathology", params(("animal_id" = Uuid, Path, description = "動物 ID")), responses((status = 200, description = "建立或更新成功", body = AnimalPathologyReport), (status = 401, description = "未授權")), tag = "動物子模組", security(("bearer" = [])))]
pub async fn upsert_animal_pathology_report(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(animal_id): Path<Uuid>,
) -> Result<Json<AnimalPathologyReport>> {
    require_permission!(current_user, "animal.pathology.upload");
    // R75-2: 計畫綁定紀錄寫入限自己計畫（對齊 get_pathology 的 IDOR 防護，原 upsert 缺守衛）
    let scope =
        access::Scoped::<access::AnimalWrite>::authorize(&state.db, &current_user, animal_id)
            .await?;

    // Audit 已收進 service 層（PATHOLOGY_UPSERT，tx 內）
    let actor = ActorContext::User(current_user.clone());
    let report = AnimalMedicalService::upsert_pathology_report(&state.db, &actor, scope).await?;
    Ok(Json(report))
}
