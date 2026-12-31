// 轉讓記錄簽章 Handlers

use axum::{
    extract::{Path, State},
    Extension, Json,
};
use uuid::Uuid;

use crate::{
    middleware::{ActorContext, CurrentUser},
    services::{SignatureService, SignatureType},
    AppState, Result,
};

use super::{
    sign_response, to_signature_infos, SignRecordRequest, SignRecordResponse,
    SignatureStatusResponse,
};

/// 為轉讓記錄簽章（PI 同意 / 完成轉讓）
#[utoipa::path(
    post,
    path = "/api/v1/signatures/transfer/{id}",
    request_body = SignRecordRequest,
    responses(
        (status = 200, description = "簽章成功", body = SignRecordResponse),
        (status = 400, description = "請提供密碼或手寫簽名，或密碼錯誤"),
        (status = 401, description = "未授權"),
        (status = 404, description = "找不到轉讓記錄")
    ),
    params(("id" = Uuid, Path, description = "轉讓記錄 ID")),
    tag = "電子簽章",
    security(("bearer" = []))
)]
pub async fn sign_transfer_record(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(transfer_id): Path<Uuid>,
    Json(req): Json<SignRecordRequest>,
) -> Result<Json<SignRecordResponse>> {
    // CSO #2：轉讓簽章限轉出 / 轉入計劃 PI 或其代理人，非僅計畫成員。不另加權限碼閘的理由見
    // `handlers/animal/transfer.rs::approve_transfer`。
    let parties =
        SignatureService::check_transfer_signing_authority(&state.db, transfer_id, &current_user)
            .await?;

    let content = SignatureService::fetch_transfer_content(&state.db, transfer_id).await?;
    let sig_type = SignatureService::parse_signature_type(
        req.signature_type.as_deref(),
        SignatureType::Confirm,
    );

    // 代理人代簽：簽章綁上授權紀錄。PI 本人（即使同時代理另一方）以自己的身分簽。
    let delegation = parties
        .iter()
        .map(|party| party.delegation)
        .collect::<Option<Vec<_>>>()
        .and_then(|all| all.first().copied());
    let signature = if let Some(delegation) = delegation {
        let actor = ActorContext::User(current_user.clone());
        let mut tx = state.db.begin().await?;
        let signature = SignatureService::sign_record_delegated_tx(
            &mut tx,
            &state.db,
            &actor,
            "transfer",
            &transfer_id.to_string(),
            current_user.id,
            delegation,
            sig_type,
            &content,
            req.password.as_deref(),
            req.handwriting_svg.as_deref(),
            req.stroke_data.as_ref(),
        )
        .await?;
        tx.commit().await?;
        signature
    } else {
        SignatureService::sign_record(
            &state.db,
            "transfer",
            &transfer_id.to_string(),
            current_user.id,
            sig_type,
            &content,
            req.password.as_deref(),
            req.handwriting_svg.as_deref(),
            req.stroke_data.as_ref(),
        )
        .await?
    };

    Ok(Json(sign_response(&signature, false)))
}

/// 取得轉讓記錄簽章狀態
#[utoipa::path(
    get,
    path = "/api/v1/signatures/transfer/{id}",
    responses(
        (status = 200, description = "簽章狀態", body = SignatureStatusResponse),
        (status = 404, description = "找不到記錄")
    ),
    params(("id" = Uuid, Path, description = "轉讓記錄 ID")),
    tag = "電子簽章",
    security(("bearer" = []))
)]
pub async fn get_transfer_signature_status(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(transfer_id): Path<Uuid>,
) -> Result<Json<SignatureStatusResponse>> {
    SignatureService::check_transfer_access(&state.db, transfer_id, &current_user).await?;

    let entity_id = transfer_id.to_string();
    let is_signed = SignatureService::is_signed(&state.db, "transfer", &entity_id).await?;
    let infos = SignatureService::get_signature_infos(&state.db, "transfer", &entity_id).await?;

    Ok(Json(SignatureStatusResponse {
        is_signed,
        is_locked: false,
        signatures: to_signature_infos(infos),
    }))
}
