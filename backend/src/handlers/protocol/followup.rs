//! 計畫更新提醒 handlers：行政建立與檢視，負責人（SD）查看與完成。

use axum::{
    extract::{Path, State},
    Extension, Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    middleware::{ActorContext, CurrentUser},
    require_permission,
    services::{
        protocol::followup::{
            CreateFollowupsRequest, FollowupResult, ProtocolFollowup, MANAGE_FOLLOWUPS,
        },
        ProtocolService,
    },
    AppState, Result,
};

/// 一次建立多筆更新提醒；對不上編號或沒有負責人的會在結果中標明，不擋其他筆
#[utoipa::path(post, path = "/api/v1/protocol-followups", request_body = CreateFollowupsRequest, responses((status = 200, description = "每一筆的處理結果", body = Vec<FollowupResult>)), tag = "計畫書管理", security(("bearer" = [])))]
pub async fn create_protocol_followups(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<CreateFollowupsRequest>,
) -> Result<Json<Vec<FollowupResult>>> {
    require_permission!(current_user, MANAGE_FOLLOWUPS);
    req.validate()?;
    let actor = ActorContext::User(current_user);
    Ok(Json(
        ProtocolService::create_followups(&state.db, &actor, req.due_on, &req.items).await?,
    ))
}

/// 全部未完成與近 30 天完成的更新提醒
#[utoipa::path(get, path = "/api/v1/protocol-followups", responses((status = 200, description = "更新提醒", body = Vec<ProtocolFollowup>)), tag = "計畫書管理", security(("bearer" = [])))]
pub async fn list_protocol_followups(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
) -> Result<Json<Vec<ProtocolFollowup>>> {
    require_permission!(current_user, MANAGE_FOLLOWUPS);
    Ok(Json(ProtocolService::list_followups(&state.db).await?))
}

/// 某計畫未完成的更新提醒；不是負責人或行政時回空清單
#[utoipa::path(get, path = "/api/v1/protocols/{id}/followups", params(("id" = Uuid, Path, description = "計畫 ID")), responses((status = 200, description = "未完成的更新提醒", body = Vec<ProtocolFollowup>)), tag = "計畫書管理", security(("bearer" = [])))]
pub async fn get_open_protocol_followups(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<Vec<ProtocolFollowup>>> {
    Ok(Json(
        ProtocolService::open_followups(&state.db, &current_user, id).await?,
    ))
}

/// 標記更新提醒已完成（負責人或行政）
#[utoipa::path(post, path = "/api/v1/protocol-followups/{id}/complete", params(("id" = Uuid, Path, description = "提醒 ID")), responses((status = 204, description = "已完成")), tag = "計畫書管理", security(("bearer" = [])))]
pub async fn complete_protocol_followup(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode> {
    let actor = ActorContext::User(current_user);
    ProtocolService::complete_followup(&state.db, &actor, id).await?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}
