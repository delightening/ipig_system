// 動物管理 Handlers

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    middleware::{ActorContext, CurrentUser},
    models::{
        Animal, AnimalListItem, AnimalQuery, AnimalStatsResponse, AnimalsByPen,
        AvailablePigListResponse, AvailablePigQuery, BatchAssignRequest, BatchCreateAnimalsRequest,
        BatchCreateAnimalsResponse, CreateAnimalRequest, DeleteRequest, PaginatedResponse,
        UpdateAnimalRequest,
    },
    require_permission,
    services::{
        access, animal_excel_export, AnimalService, BackfillIacucEventDateRequest,
        BackfillIacucEventDateResponse, IacucEventBackfill, QuarantineEndResponse,
        SetQuarantineEndRequest,
    },
    AppError, AppState, Result,
};

/// 列出所有動物
#[utoipa::path(
    get,
    path = "/api/v1/animals",
    responses(
        (status = 200, description = "成功獲取動物列表", body = [AnimalListItem]),
        (status = 401, description = "未授權")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn list_animals(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(query): Query<AnimalQuery>,
) -> Result<Json<PaginatedResponse<AnimalListItem>>> {
    let has_view_all = current_user.has_permission("animal.animal.view_all");
    let has_view_project = current_user.has_permission("animal.animal.view_project");

    if !has_view_all && !has_view_project {
        return Err(AppError::Forbidden(
            "需要 animal.animal.view_all 或 animal.animal.view_project 權限".to_string(),
        ));
    }

    let boundary = animal_list_boundary(&state, &current_user, has_view_all).await?;
    let result = AnimalService::list(&state.db, &query, boundary.as_deref()).await.map_err(|e| {
        tracing::error!(
            "list_animals failed: status={:?} breed={:?} keyword={:?} page={:?} per_page={:?} error={:?}",
            query.status,
            query.breed,
            query.keyword,
            query.page,
            query.per_page,
            e
        );
        e
    })?;

    Ok(Json(result))
}

/// 動物列表類端點（`list_animals` / `list_available_pigs`）的讀取邊界。
///
/// 持 `animal.animal.view_all` 者不限（`None`）；其餘只看得到自己可存取之計畫底下的
/// 動物，未掛計畫的動物一律看不到。
///
/// 判準刻意沿用這兩個端點原本的 `animal.animal.view_all` 閘，而不是
/// `access::animal_read_boundary`：後者會把「可檢視所有計畫、但沒有
/// `animal.animal.view_all`」的人也視為不限，套在這裡會讓他們在列表上多看到
/// 未掛計畫的庫存豬——那是放寬，不是這次修補該做的事。
async fn animal_list_boundary(
    state: &AppState,
    current_user: &CurrentUser,
    has_view_all: bool,
) -> Result<Option<Vec<Uuid>>> {
    if has_view_all {
        return Ok(None);
    }
    let ids = access::accessible_protocol_ids(&state.db, current_user.id).await?;
    Ok(Some(ids))
}

/// 取得動物狀態統計
#[utoipa::path(
    get,
    path = "/api/v1/animals/stats",
    responses(
        (status = 200, description = "動物狀態統計", body = AnimalStatsResponse),
        (status = 401, description = "未授權")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn get_animal_stats(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<AnimalStatsResponse>> {
    let has_view = current_user.has_permission("animal.animal.view_all")
        || current_user.has_permission("animal.animal.view_project");

    if !has_view {
        return Ok(Json(AnimalStatsResponse {
            status_counts: std::collections::HashMap::new(),
            pen_animals_count: 0,
            pen_counts_by_building: std::collections::HashMap::new(),
            total: 0,
        }));
    }

    // 與 list_animals 同一條邊界：持 view_all 者不限，其餘只統計自己可存取計畫底下的動物。
    let has_view_all = current_user.has_permission("animal.animal.view_all");
    let boundary = animal_list_boundary(&state, &current_user, has_view_all).await?;
    let stats = AnimalService::stats(&state.db, boundary.as_deref()).await?;
    Ok(Json(stats))
}

/// R47 — 可用豬隻快速查詢（庫存盤點）
///
/// 回 JSON `AvailablePigListResponse`；若 query `export=xlsx` 則回 Excel 檔案下載。
/// 權限：沿用 `animal.animal.view_all` 或 `animal.animal.view_project`（與 list_animals 同）。
/// 範圍：只有 view_project（無 view_all）者收斂為「自己可存取之計畫」底下的豬隻，
/// 與 list_animals 一致；未指派庫存豬與別人計畫的豬都不回（#386 擋的是前者）。
#[utoipa::path(
    get,
    path = "/api/v1/animals/available",
    params(AvailablePigQuery),
    responses(
        (status = 200, description = "可用豬隻列表 + 統計", body = AvailablePigListResponse),
        (status = 401, description = "未授權"),
        (status = 403, description = "無權限")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn list_available_pigs(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(query): Query<AvailablePigQuery>,
) -> Result<axum::response::Response> {
    use axum::{
        body::Body,
        http::{header, StatusCode},
        response::IntoResponse,
    };

    let has_view_all = current_user.has_permission("animal.animal.view_all");
    let has_view = has_view_all || current_user.has_permission("animal.animal.view_project");
    if !has_view {
        return Err(AppError::Forbidden(
            "需要 animal.animal.view_all 或 animal.animal.view_project 權限".to_string(),
        ));
    }
    let boundary = animal_list_boundary(&state, &current_user, has_view_all).await?;

    let result = AnimalService::list_available_pigs(&state.db, &query, boundary.as_deref()).await?;

    if query.export.as_deref() == Some("xlsx") {
        let bytes = animal_excel_export::build_available_pigs_xlsx(&result.animals)?;
        let filename = format!(
            "available_pigs_{}.xlsx",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        );
        let response = (
            StatusCode::OK,
            [
                (
                    header::CONTENT_TYPE,
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                ),
                (
                    header::CONTENT_DISPOSITION,
                    &format!("attachment; filename=\"{filename}\""),
                ),
            ],
            Body::from(bytes),
        )
            .into_response();
        return Ok(response);
    }

    Ok(Json(result).into_response())
}

/// 按欄位列出所有動物
#[utoipa::path(
    get,
    path = "/api/v1/animals/by-pen",
    responses(
        (status = 200, description = "成功獲取按欄位分類的動物列表", body = [AnimalsByPen]),
        (status = 401, description = "未授權")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn list_animals_by_pen(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<Vec<AnimalsByPen>>> {
    require_permission!(current_user, "animal.animal.view_all");

    let animals = AnimalService::list_by_pen(&state.db).await?;
    Ok(Json(animals))
}

/// 取得單個動物的詳細資訊
#[utoipa::path(
    get,
    path = "/api/v1/animals/{id}",
    responses(
        (status = 200, description = "成功獲取動物詳情", body = Animal),
        (status = 404, description = "找不到動物"),
        (status = 401, description = "未授權")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn get_animal(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<Animal>> {
    // C2: 驗證使用者對此動物所屬計畫的存取權限，防止 IDOR
    access::require_animal_read_access(&state.db, &current_user, id).await?;
    let animal = AnimalService::get_by_id(&state.db, id).await?;
    Ok(Json(animal))
}

/// 取得動物客戶/委託資訊（狀態相依，供匯入體重驗證資訊行）
#[utoipa::path(
    get,
    path = "/api/v1/animals/{id}/client-info",
    params(("id" = Uuid, Path, description = "動物 ID")),
    responses(
        (status = 200, body = crate::models::AnimalClientInfoResponse),
        (status = 401),
        (status = 404)
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn get_animal_client_info(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<crate::models::AnimalClientInfoResponse>> {
    // IDOR：驗證使用者對此動物所屬計畫的存取權限
    access::require_animal_read_access(&state.db, &current_user, id).await?;
    let info = AnimalService::get_client_info(&state.db, id).await?;
    Ok(Json(info))
}

/// 建立新動物
#[utoipa::path(
    post,
    path = "/api/v1/animals",
    request_body = CreateAnimalRequest,
    responses(
        (status = 201, description = "建立成功", body = Animal),
        (status = 400, description = "輸入資料驗證失敗"),
        (status = 401, description = "未授權")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn create_animal(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<CreateAnimalRequest>,
) -> Result<Json<Animal>> {
    require_permission!(current_user, "animal.animal.create");

    tracing::debug!("Create animal request: ear_tag={}, breed={:?}, gender={:?}, entry_date={:?}, birth_date={:?}, entry_weight={:?}", 
        req.ear_tag, req.breed, req.gender, req.entry_date, req.birth_date, req.entry_weight);

    if let Err(validation_errors) = req.validate() {
        let error_messages: Vec<String> = validation_errors
            .field_errors()
            .iter()
            .flat_map(|(field, errors)| {
                errors.iter().map(move |e| {
                    let field_name: &str = match field.as_ref() {
                        "ear_tag" => "耳標",
                        "breed" => "品種",
                        "gender" => "性別",
                        "entry_date" => "入場日期",
                        "birth_date" => "出生日期",
                        "entry_weight" => "入場體重",
                        _ => field.as_ref(),
                    };
                    format!("{}: {}", field_name, e.message.as_ref().unwrap_or(&e.code))
                })
            })
            .collect();
        let error_msg = error_messages.join("; ");
        tracing::warn!("Validation failed: {}", error_msg);
        return Err(AppError::Validation(error_msg));
    }

    // Audit 已收進 service 層（ANIMAL_CREATE with create_only diff，tx 內）
    let actor = ActorContext::User(current_user.clone());
    let animal = AnimalService::create(&state.db, &actor, &req).await?;
    Ok(Json(animal))
}

/// 批次新增動物（批量進豬）— 部分成功，逐隻回報
///
/// 每一筆都是完整的單隻建立請求，與 `POST /animals` 走同一套驗證與稽核；
/// 一隻失敗不影響其他隻。請求本身不合法（空陣列、超過單次上限）才回 400。
#[utoipa::path(
    post,
    path = "/api/v1/animals/batch",
    request_body = BatchCreateAnimalsRequest,
    responses(
        (status = 200, description = "已逐隻處理，結果見 results（部分失敗仍回 200）", body = BatchCreateAnimalsResponse),
        (status = 400, description = "請求不合法（空陣列或超過單次上限）"),
        (status = 401, description = "未授權"),
        (status = 403, description = "無權限")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn batch_create_animals(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<BatchCreateAnimalsRequest>,
) -> Result<Json<BatchCreateAnimalsResponse>> {
    require_permission!(current_user, "animal.animal.create");

    // Audit 已收進 service 層（per-row ANIMAL_CREATE 在各自 tx 內 + summary ANIMAL_BATCH_CREATE）
    let actor = ActorContext::User(current_user.clone());
    let response = AnimalService::batch_create(&state.db, &actor, &req).await?;
    Ok(Json(response))
}

/// 更新動物資訊
#[utoipa::path(
    put,
    path = "/api/v1/animals/{id}",
    request_body = UpdateAnimalRequest,
    responses(
        (status = 200, description = "更新成功", body = Animal),
        (status = 404, description = "找不到動物"),
        (status = 400, description = "輸入資料驗證失敗"),
        (status = 401, description = "未授權")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn update_animal(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateAnimalRequest>,
) -> Result<Json<Animal>> {
    require_permission!(current_user, "animal.animal.edit");
    access::require_animal_access(&state.db, &current_user, id).await?;
    req.validate()?;

    // Audit 已收進 service 層（IACUC_CHANGE + ANIMAL_UPDATE 皆在 tx 內）
    let actor = ActorContext::User(current_user.clone());
    let (animal, _iacuc_change) = AnimalService::update(&state.db, &actor, id, &req).await?;
    Ok(Json(animal))
}

/// 刪除動物（軟刪除 + 刪除原因）- GLP 合規
#[utoipa::path(
    delete,
    path = "/api/v1/animals/{id}",
    request_body = DeleteRequest,
    responses(
        (status = 200, description = "刪除成功"),
        (status = 404, description = "找不到動物"),
        (status = 401, description = "未授權")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn delete_animal(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(req): Json<DeleteRequest>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "animal.animal.delete");
    let scope =
        access::Scoped::<access::AnimalWrite>::authorize(&state.db, &current_user, id).await?;
    req.validate()?;

    // Audit 已收進 service 層（ANIMAL_DELETE with delete_only diff，tx 內）
    let actor = ActorContext::User(current_user.clone());
    AnimalService::delete_with_reason(&state.db, &actor, scope, &req.reason).await?;

    // 清理相關附件檔案
    if let Err(e) = crate::services::FileService::delete_by_entity(&state.db, "animal", &id).await {
        tracing::warn!("清理動物附件失敗 (non-fatal): {}", e);
    }

    Ok(Json(
        serde_json::json!({ "message": "Animal deleted successfully" }),
    ))
}

/// 批次分配動物的耳標
#[utoipa::path(
    post,
    path = "/api/v1/animals/batch/assign",
    request_body = BatchAssignRequest,
    responses(
        (status = 200, description = "批次分配成功", body = [Animal]),
        (status = 401, description = "未授權")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn batch_assign_animals(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<BatchAssignRequest>,
) -> Result<Json<Vec<Animal>>> {
    require_permission!(current_user, "animal.info.assign");

    // Audit 已收進 service 層（N+1：per-row ANIMAL_ASSIGN + summary ANIMAL_BATCH_ASSIGN，tx 內）
    let actor = ActorContext::User(current_user.clone());
    let animals = AnimalService::batch_assign(&state.db, &actor, &req).await?;
    Ok(Json(animals))
}

/// 獸醫師調整隔離結束日（只能延後，不得早於進場後 14 天，需填原因）
#[utoipa::path(
    put,
    path = "/api/v1/animals/{id}/quarantine-end",
    request_body = SetQuarantineEndRequest,
    responses(
        (status = 200, description = "調整成功", body = QuarantineEndResponse),
        (status = 400, description = "原因空白、日期超出範圍，或動物已離場"),
        (status = 401, description = "未授權"),
        (status = 403, description = "沒有獸醫師權限"),
        (status = 404, description = "找不到動物")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn set_animal_quarantine_end(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(req): Json<SetQuarantineEndRequest>,
) -> Result<Json<QuarantineEndResponse>> {
    require_permission!(current_user, "animal.vet.recommend");
    let scope =
        access::Scoped::<access::AnimalWrite>::authorize(&state.db, &current_user, id).await?;

    let actor = ActorContext::User(current_user.clone());
    let res = AnimalService::set_quarantine_end(&state.db, &actor, scope, &req).await?;
    Ok(Json(res))
}

/// 標記動物為獸醫已讀
#[utoipa::path(
    post,
    path = "/api/v1/animals/{id}/vet-read",
    responses(
        (status = 200, description = "標記成功"),
        (status = 404, description = "找不到動物"),
        (status = 401, description = "未授權")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn mark_animal_vet_read(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "animal.vet.read");
    // R75-2: 補動物存取守衛（原僅權限檢查，可對任意 id 標記；vet 具 view_all 仍放行，另獲 404 存在檢查）
    let scope =
        access::Scoped::<access::AnimalRead>::authorize(&state.db, &current_user, id).await?;

    AnimalService::mark_vet_read(&state.db, scope).await?;
    Ok(Json(serde_json::json!({ "message": "Marked as read" })))
}

/// 動物事件回傳結構
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct AnimalEvent {
    pub id: String,
    pub event_type: String,
    pub actor_name: Option<String>,
    pub before_data: Option<serde_json::Value>,
    pub after_data: Option<serde_json::Value>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// 補登的實際變更日期；沒有補登過為 null。
    /// 首次分配事件原本就帶的日期仍在 `after_data.experiment_date`，不會出現在這裡。
    pub actual_date: Option<chrono::NaiveDate>,
    /// 補登資訊（補登人、時間、原因）；沒有補登過為 null
    pub backfill: Option<IacucEventBackfill>,
}

/// 事件列表的一筆查詢結果（含該事件最新一筆補登）
#[derive(sqlx::FromRow)]
struct AnimalEventRow {
    id: String,
    event_type: String,
    actor_display_name: Option<String>,
    before_data: Option<serde_json::Value>,
    after_data: Option<serde_json::Value>,
    created_at: chrono::DateTime<chrono::Utc>,
    entity_display_name: Option<String>,
    backfill_date: Option<chrono::NaiveDate>,
    backfill_at: Option<chrono::DateTime<chrono::Utc>>,
    backfill_reason: Option<String>,
    backfill_by_name: Option<String>,
}

/// 取得動物的 IACUC 變更事件（用於時間軸顯示）
#[utoipa::path(
    get,
    path = "/api/v1/animals/{id}/events",
    responses(
        (status = 200, description = "成功獲取事件列表", body = [AnimalEvent]),
        (status = 404, description = "找不到動物"),
        (status = 401, description = "未授權")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn get_animal_events(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<AnimalEvent>>> {
    // SEC-IDOR: v2 審計發現 — 動物活動事件需驗證計畫歸屬
    access::require_animal_read_access(&state.db, &current_user, id).await?;
    // 補登只新增不覆蓋：LATERAL 取每個事件最新一筆（見 migration 027）
    let rows: Vec<AnimalEventRow> = sqlx::query_as(
        r#"
        SELECT
            l.id::text AS id,
            l.event_type,
            l.actor_display_name,
            l.before_data,
            l.after_data,
            l.created_at,
            l.entity_display_name,
            b.actual_date AS backfill_date,
            b.created_at AS backfill_at,
            b.reason AS backfill_reason,
            u.display_name AS backfill_by_name
        FROM user_activity_logs l
        LEFT JOIN LATERAL (
            SELECT actual_date, reason, created_by, created_at
            FROM animal_event_actual_dates
            WHERE event_id = l.id AND animal_id = l.entity_id
            ORDER BY created_at DESC, id DESC
            LIMIT 1
        ) b ON TRUE
        LEFT JOIN users u ON u.id = b.created_by
        WHERE l.entity_type = 'animal'
          AND l.entity_id = $1
          AND l.event_type = 'IACUC_CHANGE'
        ORDER BY l.created_at DESC
        LIMIT 50
        "#,
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;

    let events = rows
        .into_iter()
        .map(|row| {
            // 修正前寫入的歷史事件沒有 before/after（稽核紀錄不可改），
            // 由顯示文字「[舊 → 新] 耳號」回補，時間軸才不會顯示成「(無) → (無)」。
            let (before_data, after_data) = match (row.before_data, row.after_data) {
                (None, None) => row
                    .entity_display_name
                    .as_deref()
                    .and_then(AnimalService::iacuc_change_data_from_display)
                    .map_or((None, None), |(b, a)| (Some(b), Some(a))),
                present => present,
            };
            let backfill = match (row.backfill_at, row.backfill_reason) {
                (Some(at), Some(reason)) => Some(IacucEventBackfill {
                    by_name: row.backfill_by_name,
                    at,
                    reason,
                }),
                _ => None,
            };
            AnimalEvent {
                id: row.id,
                event_type: row.event_type,
                actor_name: row.actor_display_name,
                before_data,
                after_data,
                created_at: row.created_at,
                actual_date: row.backfill_date,
                backfill,
            }
        })
        .collect();

    Ok(Json(events))
}

/// 為 IACUC 變更事件補登實際日期（只新增不覆蓋，需 animal.field_correction.review 權限）
#[utoipa::path(
    post,
    path = "/api/v1/animals/{id}/events/{event_id}/actual-date",
    request_body = BackfillIacucEventDateRequest,
    responses(
        (status = 200, description = "補登成功", body = BackfillIacucEventDateResponse),
        (status = 400, description = "日期格式錯誤、原因空白，或日期超出該事件允許的範圍"),
        (status = 401, description = "未授權"),
        (status = 403, description = "沒有補登權限"),
        (status = 404, description = "找不到動物，或事件不屬於該動物／不是 IACUC 變更事件")
    ),
    params(
        ("id" = Uuid, Path, description = "動物 ID"),
        ("event_id" = Uuid, Path, description = "IACUC 變更事件 ID（GET /animals/{id}/events 回傳的 id）")
    ),
    tag = "動物管理",
    security(("bearer" = []))
)]
pub async fn backfill_iacuc_event_actual_date(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path((id, event_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<BackfillIacucEventDateRequest>,
) -> Result<Json<BackfillIacucEventDateResponse>> {
    require_permission!(current_user, "animal.field_correction.review");
    // 沿用動物存取守衛：補登權限不等於可存取任意動物
    access::require_animal_read_access(&state.db, &current_user, id).await?;

    let actor = ActorContext::User(current_user.clone());
    let res =
        AnimalService::backfill_iacuc_event_date(&state.db, &actor, id, event_id, &req).await?;
    Ok(Json(res))
}
