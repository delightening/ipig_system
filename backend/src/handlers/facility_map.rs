//! 場區 3D 圖的內部標記。GET 供 3D 網站跨網域讀取（見 `startup/server.rs::build_cors`）。

use axum::{extract::State, Extension, Json};

use crate::{
    middleware::{ActorContext, CurrentUser},
    models::{FacilityMapData, FacilityMapResponse, FacilityMapStorageItem},
    require_permission,
    services::FacilityMapService,
    AppState, Result,
};

/// 取得現用的場區圖標記
#[utoipa::path(get, path = "/api/v1/facility-map", responses((status = 200, description = "場區圖標記", body = FacilityMapResponse), (status = 401, description = "未登入"), (status = 403, description = "沒有查看場區圖標記的權限")), tag = "設施管理", security(("bearer" = [])))]
pub async fn get_facility_map(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<FacilityMapResponse>> {
    require_permission!(current_user, "facility.map.view");
    let version = FacilityMapService::current(&state.db).await?;
    let updated_at = version.as_ref().map(|v| v.created_at);
    Ok(Json(FacilityMapResponse {
        data: version.map(|v| v.data.0).unwrap_or_default(),
        updated_at,
        can_view_storage: current_user.has_permission("erp.storage.view"),
    }))
}

/// 上傳新的場區圖標記
#[utoipa::path(put, path = "/api/v1/facility-map", request_body = FacilityMapData, responses((status = 200, description = "已成為現用版本", body = FacilityMapResponse), (status = 403, description = "沒有管理場區圖標記的權限")), tag = "設施管理", security(("bearer" = [])))]
pub async fn put_facility_map(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(data): Json<FacilityMapData>,
) -> Result<Json<FacilityMapResponse>> {
    require_permission!(current_user, "facility.map.manage");
    let actor = ActorContext::User(current_user.clone());
    let version = FacilityMapService::publish(&state.db, &actor, data).await?;
    Ok(Json(FacilityMapResponse {
        updated_at: Some(version.created_at),
        data: version.data.0,
        can_view_storage: current_user.has_permission("erp.storage.view"),
    }))
}

/// 場區圖用的儲位庫存
#[utoipa::path(get, path = "/api/v1/facility-map/storage", responses((status = 200, description = "啟用中倉庫各儲位的庫存", body = Vec<FacilityMapStorageItem>), (status = 403, description = "沒有查看場區圖標記或儲位的權限")), tag = "設施管理", security(("bearer" = [])))]
pub async fn list_facility_map_storage(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<Vec<FacilityMapStorageItem>>> {
    require_permission!(current_user, "facility.map.view");
    require_permission!(current_user, "erp.storage.view");
    Ok(Json(FacilityMapService::storage_items(&state.db).await?))
}
