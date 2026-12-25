// 受控文件（含 SOP）Handlers
//
// 權限分兩層：`dms.document.*` 管理所有文件；`dms.document.read` 給一般同仁，
// 只能閱讀、下載與簽閱已發行的 SOP。

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::Response,
    Extension, Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    error::AppError,
    middleware::{ActorContext, CurrentUser},
    models::controlled_documents::*,
    require_permission,
    services::{controlled_documents::DocumentFile, ControlledDocumentService, FileService},
    AppState, Result,
};

use super::SignRecordRequest;

pub async fn list_controlled_documents(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(params): Query<ControlledDocumentQuery>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "dms.document.view");
    let items = ControlledDocumentService::list(&state.db, &params).await?;
    Ok(Json(serde_json::json!({ "data": items })))
}

pub async fn get_controlled_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "dms.document.view");
    let document = ControlledDocumentService::get(&state.db, id).await?;
    let revisions = ControlledDocumentService::list_revisions(&state.db, id).await?;
    let acknowledgments = ControlledDocumentService::list_acknowledgments(&state.db, id).await?;
    Ok(Json(serde_json::json!({
        "document": document,
        "revisions": revisions,
        "acknowledgments": acknowledgments,
    })))
}

pub async fn create_controlled_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(payload): Json<CreateControlledDocumentRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    require_permission!(current_user, "dms.document.manage");
    payload.validate()?;
    let actor = ActorContext::User(current_user);
    let doc = ControlledDocumentService::create(&state.db, &actor, &payload).await?;
    Ok((StatusCode::CREATED, Json(serde_json::json!(doc))))
}

pub async fn update_controlled_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(payload): Json<UpdateControlledDocumentRequest>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "dms.document.manage");
    payload.validate()?;
    let actor = ActorContext::User(current_user);
    let doc = ControlledDocumentService::update(&state.db, &actor, id, &payload).await?;
    Ok(Json(serde_json::json!(doc)))
}

pub async fn approve_controlled_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(req): Json<SignRecordRequest>,
) -> Result<Json<serde_json::Value>> {
    require_permission!(current_user, "dms.document.approve");
    let actor = ActorContext::User(current_user);
    let doc = ControlledDocumentService::approve(
        &state.db,
        &actor,
        id,
        req.password.as_deref(),
        req.handwriting_svg.as_deref(),
        req.stroke_data.as_ref(),
    )
    .await?;
    Ok(Json(serde_json::json!(doc)))
}

pub async fn create_revision(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
    Json(payload): Json<CreateRevisionRequest>,
) -> Result<(StatusCode, Json<serde_json::Value>)> {
    require_permission!(current_user, "dms.document.manage");
    payload.validate()?;
    let actor = ActorContext::User(current_user);
    let rev = ControlledDocumentService::create_revision(&state.db, &actor, id, &payload).await?;
    Ok((StatusCode::CREATED, Json(serde_json::json!(rev))))
}

/// 下載任一版次的檔案（含草稿與舊版），供管理與稽核。
pub async fn download_revision(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path((id, version)): Path<(Uuid, i32)>,
) -> Result<Response> {
    require_permission!(current_user, "dms.document.view");
    let file = ControlledDocumentService::revision_file(&state.db, id, version).await?;
    file_response(file).await
}

/// 確認可閱讀已發行文件，並回傳是否只限 SOP。
fn require_reader(user: &CurrentUser) -> Result<bool> {
    if user.has_permission("dms.document.view") {
        return Ok(false);
    }
    require_permission!(user, "dms.document.read");
    Ok(true)
}

pub async fn list_released_documents(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<serde_json::Value>> {
    let sop_only = require_reader(&current_user)?;
    let items =
        ControlledDocumentService::list_released(&state.db, current_user.id, sop_only).await?;
    Ok(Json(serde_json::json!({ "data": items })))
}

pub async fn download_released_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let sop_only = require_reader(&current_user)?;
    let file = ControlledDocumentService::released_file(&state.db, id, sop_only).await?;
    file_response(file).await
}

pub async fn acknowledge_document(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>> {
    let sop_only = require_reader(&current_user)?;
    let actor = ActorContext::User(current_user);
    let ack = ControlledDocumentService::acknowledge(&state.db, &actor, id, sop_only).await?;
    Ok(Json(serde_json::json!(ack)))
}

async fn file_response(file: DocumentFile) -> Result<Response> {
    let (data, mime_type) = FileService::read(&file.file_path).await?;
    let ext = std::path::Path::new(&file.file_path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("pdf");
    let name = format!("{}.{ext}", file.download_name);

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_type)
        .header(
            header::CONTENT_DISPOSITION,
            crate::utils::http::content_disposition_header(&name),
        )
        .body(Body::from(data))
        .map_err(|e| AppError::Internal(format!("Failed to build response: {e}")))
}
