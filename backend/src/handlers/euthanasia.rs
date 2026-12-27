use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Extension, Json,
};
use sqlx::FromRow;
use uuid::Uuid;
use validator::Validate;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::{
        ChairDecisionRequest, CreateEuthanasiaAppealRequest, CreateEuthanasiaOrderRequest,
        ExecuteEuthanasiaRequest, PiApproveEuthanasiaRequest, WithdrawEuthanasiaOrderRequest,
    },
    services::{EuthanasiaService, IdempotentRequest},
    AppState,
};

/// 輔助結構：安樂死 Email 通知所需資訊
#[derive(FromRow)]
struct EuthanasiaEmailInfo {
    ear_tag: String,
    iacuc_no: Option<String>,
    email: String,
    display_name: String,
    vet_name: Option<String>,
}

/// 建立安樂死單據 (獸醫)
/// POST /api/euthanasia/orders
pub async fn create_order(
    State(state): State<AppState>,
    Extension(auth): Extension<CurrentUser>,
    headers: HeaderMap,
    Json(req): Json<CreateEuthanasiaOrderRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;

    if !auth.has_permission("animal.euthanasia.create") {
        return Err(AppError::Forbidden("無權限開立安樂死單".to_string()));
    }

    let actor = ActorContext::User(auth);
    let idempotency = IdempotentRequest::from_headers(&headers, &req)?;
    let created =
        EuthanasiaService::create_order(&state.db, &actor, &req, idempotency.as_ref()).await?;
    let order = created.record;
    // 重送：單據與通知在第一次就處理過，不再寄一次信給 PI
    if created.replayed {
        return Ok((StatusCode::CREATED, Json(order)));
    }

    // 發送 Email 通知給 PI（與 service 內 in-app notification 並行；失敗只 log）
    let animal_email_info = sqlx::query_as::<_, EuthanasiaEmailInfo>(
        r#"
        SELECT p.ear_tag, p.iacuc_no, u.email, u.display_name, vu.display_name as vet_name
        FROM animals p
        JOIN users u ON u.id = $1
        JOIN users vu ON vu.id = $2
        WHERE p.id = $3
        "#,
    )
    .bind(order.pi_user_id)
    .bind(order.vet_user_id)
    .bind(order.animal_id)
    .fetch_optional(&state.db)
    .await?;

    if let Some(info) = animal_email_info {
        let deadline = order.deadline_at.format("%Y-%m-%d %H:%M").to_string();
        if let Err(e) = crate::services::EmailService::send_euthanasia_order_email(
            &state.config,
            &info.email,
            &info.display_name,
            &info.ear_tag,
            info.iacuc_no.as_deref(),
            info.vet_name.as_deref().unwrap_or(""),
            &order.reason,
            &deadline,
        )
        .await
        {
            tracing::warn!("發送安樂死通知郵件失敗: {e}");
        }
    }

    Ok((StatusCode::CREATED, Json(order)))
}

/// 取得安樂死單據詳情
/// GET /api/euthanasia/orders/{id}
pub async fn get_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
) -> Result<impl IntoResponse, AppError> {
    let order = EuthanasiaService::get_order_by_id(&state.db, id).await?;

    // IDOR 防護：僅 PI、VET、CHAIR 或管理員可存取
    if !auth.is_admin()
        && !auth.has_permission("animal.euthanasia.arbitrate")
        && order.pi_user_id != auth.id
        && order.vet_user_id != auth.id
    {
        return Err(AppError::Forbidden("無權存取此安樂死單據".into()));
    }

    Ok(Json(order))
}

/// 取得 PI 的待處理安樂死單據
/// GET /api/euthanasia/orders/pending
pub async fn get_pending_orders(
    State(state): State<AppState>,
    Extension(auth): Extension<CurrentUser>,
) -> Result<impl IntoResponse, AppError> {
    let orders = EuthanasiaService::get_pending_orders_for_pi(&state.db, auth.id).await?;

    Ok(Json(orders))
}

/// 取得某隻動物的安樂死單（含最新暫緩申請與目前使用者可做的動作）
/// GET /api/v1/euthanasia/orders/by-animal/{animal_id}
///
/// 可見範圍與動作旗標由 service 依 viewer 判定，見
/// `EuthanasiaService::list_orders_for_animal`。
pub async fn list_orders_by_animal(
    State(state): State<AppState>,
    Path(animal_id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
) -> Result<impl IntoResponse, AppError> {
    let orders = EuthanasiaService::list_orders_for_animal(&state.db, &auth, animal_id).await?;
    Ok(Json(orders))
}

/// 取得輪到目前使用者處理的安樂死單（儀表板待辦）
/// GET /api/v1/euthanasia/orders/todo
pub async fn list_todo_orders(
    State(state): State<AppState>,
    Extension(auth): Extension<CurrentUser>,
) -> Result<impl IntoResponse, AppError> {
    let orders = EuthanasiaService::list_actionable_orders(&state.db, &auth).await?;
    Ok(Json(orders))
}

/// 開單獸醫撤回安樂死單（PI 尚未回應前）
/// POST /api/v1/euthanasia/orders/{id}/withdraw
///
/// 物件級授權在 service：只認開單獸醫本人或 admin（`EuthanasiaService::withdraw`）。
pub async fn withdraw_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
    Json(req): Json<WithdrawEuthanasiaOrderRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;
    let actor = ActorContext::User(auth);
    let order = EuthanasiaService::withdraw(&state.db, &actor, id, &req).await?;
    Ok(Json(order))
}

/// PI 同意執行安樂死
/// POST /api/euthanasia/orders/{id}/approve
pub async fn approve_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
    Json(req): Json<PiApproveEuthanasiaRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;
    let actor = ActorContext::User(auth);
    let order = EuthanasiaService::pi_approve(&state.db, &actor, id, &req).await?;
    Ok(Json(order))
}

/// PI 申請暫緩
/// POST /api/euthanasia/orders/{id}/appeal
pub async fn appeal_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
    Json(req): Json<CreateEuthanasiaAppealRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;
    let actor = ActorContext::User(auth);
    let appeal = EuthanasiaService::pi_appeal(&state.db, &actor, id, &req).await?;

    Ok((StatusCode::CREATED, Json(appeal)))
}

/// CHAIR 裁決暫緩申請
/// POST /api/euthanasia/appeals/{id}/decide
pub async fn decide_appeal(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
    Json(req): Json<ChairDecisionRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;
    if !auth.has_permission("animal.euthanasia.arbitrate") {
        return Err(AppError::Forbidden("無權限進行仲裁".to_string()));
    }

    let actor = ActorContext::User(auth);
    let appeal = EuthanasiaService::chair_decide(&state.db, &actor, id, &req).await?;

    Ok(Json(appeal))
}

/// 可執行安樂死的人員清單（執行時選第二位在場人員）
/// GET /api/v1/euthanasia/executors
pub async fn list_executors(
    State(state): State<AppState>,
    Extension(auth): Extension<CurrentUser>,
) -> Result<impl IntoResponse, AppError> {
    if !auth.has_permission("animal.euthanasia.execute") {
        return Err(AppError::Forbidden("無權限執行安樂死".to_string()));
    }
    Ok(Json(EuthanasiaService::list_executors(&state.db).await?))
}

/// 執行安樂死
/// POST /api/euthanasia/orders/{id}/execute
pub async fn execute_order(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Extension(auth): Extension<CurrentUser>,
    Json(req): Json<ExecuteEuthanasiaRequest>,
) -> Result<impl IntoResponse, AppError> {
    req.validate()?;
    if !auth.has_permission("animal.euthanasia.execute") {
        return Err(AppError::Forbidden("無權限執行安樂死".to_string()));
    }

    let actor = ActorContext::User(auth);
    let order = EuthanasiaService::execute(&state.db, &actor, id, &req).await?;

    Ok(Json(order))
}
