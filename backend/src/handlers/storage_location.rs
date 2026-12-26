use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    middleware::CurrentUser,
    models::{
        CreateStorageLocationRequest, StorageLocation, StorageLocationInventoryItem,
        StorageLocationQuery, StorageLocationWithWarehouse, UpdateStorageLayoutRequest,
        UpdateStorageLocationRequest,
    },
    require_permission,
    services::StorageLocationService,
    AppState, Result,
};

/// 建立儲位
#[utoipa::path(
    post,
    path = "/api/v1/storage-locations",
    request_body = CreateStorageLocationRequest,
    responses(
        (status = 200, description = "建立成功", body = StorageLocation),
        (status = 400, description = "驗證失敗"),
        (status = 401, description = "未認證"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn create_storage_location(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<CreateStorageLocationRequest>,
) -> Result<Json<StorageLocation>> {
    require_permission!(current_user, "erp.storage.create");
    req.validate()?;

    let location = StorageLocationService::create(&state.db, &req).await?;
    Ok(Json(location))
}

/// 列出儲位
#[utoipa::path(
    get,
    path = "/api/v1/storage-locations",
    params(StorageLocationQuery),
    responses(
        (status = 200, description = "儲位清單", body = Vec<StorageLocationWithWarehouse>),
        (status = 401, description = "未認證"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn list_storage_locations(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(query): Query<StorageLocationQuery>,
) -> Result<Json<Vec<StorageLocationWithWarehouse>>> {
    require_permission!(current_user, "erp.storage.view");

    let locations = StorageLocationService::list(&state.db, &query).await?;
    Ok(Json(locations))
}

/// 取得單一儲位
#[utoipa::path(
    get,
    path = "/api/v1/storage-locations/{id}",
    params(("id" = Uuid, Path, description = "儲位 ID")),
    responses(
        (status = 200, description = "儲位詳細", body = StorageLocationWithWarehouse),
        (status = 401, description = "未認證"),
        (status = 404, description = "找不到儲位"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn get_storage_location(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<StorageLocationWithWarehouse>> {
    require_permission!(current_user, "erp.storage.view");

    let location = StorageLocationService::get_by_id(&state.db, id).await?;
    Ok(Json(location))
}

/// 更新儲位
#[utoipa::path(
    put,
    path = "/api/v1/storage-locations/{id}",
    params(("id" = Uuid, Path, description = "儲位 ID")),
    request_body = UpdateStorageLocationRequest,
    responses(
        (status = 200, description = "更新成功", body = StorageLocation),
        (status = 400, description = "驗證失敗"),
        (status = 401, description = "未認證"),
        (status = 404, description = "找不到儲位"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn update_storage_location(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateStorageLocationRequest>,
) -> Result<Json<StorageLocation>> {
    require_permission!(current_user, "erp.storage.edit");
    req.validate()?;

    let location = StorageLocationService::update(&state.db, id, &req).await?;
    Ok(Json(location))
}

/// 批次更新倉庫佈局
#[utoipa::path(
    put,
    path = "/api/v1/warehouses/{warehouse_id}/layout",
    params(("warehouse_id" = Uuid, Path, description = "倉庫 ID")),
    request_body = UpdateStorageLayoutRequest,
    responses(
        (status = 200, description = "更新成功", body = Vec<StorageLocation>),
        (status = 401, description = "未認證"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn update_warehouse_layout(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(warehouse_id): Path<Uuid>,
    Json(req): Json<UpdateStorageLayoutRequest>,
) -> Result<Json<Vec<StorageLocation>>> {
    require_permission!(current_user, "erp.storage.edit");

    let locations = StorageLocationService::update_layout(&state.db, warehouse_id, &req).await?;
    Ok(Json(locations))
}

/// 刪除儲位
#[utoipa::path(
    delete,
    path = "/api/v1/storage-locations/{id}",
    params(("id" = Uuid, Path, description = "儲位 ID")),
    responses(
        (status = 200, description = "刪除成功"),
        (status = 401, description = "未認證"),
        (status = 404, description = "找不到儲位"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn delete_storage_location(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "erp.storage.delete");

    StorageLocationService::delete(&state.db, id).await?;
    Ok(Json(
        serde_json::json!({ "message": "Storage location deleted successfully" }),
    ))
}

/// 產生儲位代碼
#[utoipa::path(
    get,
    path = "/api/v1/storage-locations/generate-code/{warehouse_id}",
    params(("warehouse_id" = Uuid, Path, description = "倉庫 ID")),
    responses(
        (status = 200, description = "代碼 { code }"),
        (status = 401, description = "未認證"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn generate_storage_location_code(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(warehouse_id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "erp.storage.create");

    let code = StorageLocationService::generate_code(&state.db, warehouse_id).await?;
    Ok(Json(serde_json::json!({ "code": code })))
}

/// 取得儲位庫存明細
#[utoipa::path(
    get,
    path = "/api/v1/storage-locations/{id}/inventory",
    params(("id" = Uuid, Path, description = "儲位 ID")),
    responses(
        (status = 200, description = "庫存明細", body = Vec<StorageLocationInventoryItem>),
        (status = 401, description = "未認證"),
        (status = 404, description = "找不到儲位"),
    ),
    tag = "儲位管理",
    security(("bearer" = []))
)]
pub async fn get_storage_location_inventory(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<StorageLocationInventoryItem>>> {
    require_permission!(current_user, "erp.storage.view");

    let items = StorageLocationService::get_inventory(&state.db, id).await?;
    Ok(Json(items))
}
