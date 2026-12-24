// 審查管理 Handlers

use axum::{
    extract::{Path, Query, State},
    Extension, Json,
};
use uuid::Uuid;
use validator::Validate;

use crate::{
    middleware::CurrentUser,
    models::{
        AssignReviewerRequest, CreateCommentRequest, ReplyCommentRequest, ReviewAssignment,
        ReviewAssignmentResponse, ReviewComment, ReviewCommentResponse, SaveDraftRequest,
        SubmitReplyRequest,
    },
    require_permission,
    services::{access, ProtocolService},
    AppError, AppState, Result,
};

#[derive(Debug, serde::Deserialize)]
pub struct ProtocolIdQuery {
    pub protocol_id: Option<Uuid>,
    pub protocol_version_id: Option<Uuid>,
}

/// 指派審查委員
#[utoipa::path(post, path = "/api/v1/reviews/assignments", request_body = AssignReviewerRequest, responses((status = 200, description = "指派成功", body = ReviewAssignment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn assign_reviewer(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<AssignReviewerRequest>,
) -> Result<Json<ReviewAssignment>> {
    require_permission!(current_user, "aup.review.assign");
    let assignment = ProtocolService::assign_reviewer(&state.db, &req, current_user.id).await?;

    // 非同步通知：審查指派
    tokio::spawn(ProtocolService::notify_reviewer_assigned(
        state.db.clone(),
        state.config.clone(),
        req.protocol_id,
        req.reviewer_id,
    ));

    Ok(Json(assignment))
}

/// 列出審查委員指派清單
#[utoipa::path(get, path = "/api/v1/reviews/assignments", responses((status = 200, description = "指派清單", body = Vec<ReviewAssignmentResponse>)), tag = "審查管理", security(("bearer" = [])))]
pub async fn list_review_assignments(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(query): Query<ProtocolIdQuery>,
) -> Result<Json<Vec<ReviewAssignmentResponse>>> {
    require_permission!(current_user, "aup.protocol.view_own");
    let protocol_id = query
        .protocol_id
        .ok_or_else(|| AppError::Validation("protocol_id is required".to_string()))?;
    if !access::has_protocol_view_all(&current_user)
        && !current_user.is_admin()
        && !access::is_reviewer_or_vet(&state.db, protocol_id, current_user.id).await?
    {
        return Err(AppError::Forbidden(
            "You don't have permission to view reviewer assignments for this protocol".to_string(),
        ));
    }
    let all_assignments = ProtocolService::list_review_assignments(&state.db, protocol_id).await?;
    Ok(Json(all_assignments))
}

/// 新增審查意見
#[utoipa::path(post, path = "/api/v1/reviews/comments", request_body = CreateCommentRequest, responses((status = 201, description = "建立成功", body = ReviewComment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn create_review_comment(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<CreateCommentRequest>,
) -> Result<Json<ReviewComment>> {
    req.validate()?;
    let has_global_perm = current_user.has_permission("aup.review.comment")
        || current_user.roles.iter().any(|r| {
            [
                crate::constants::ROLE_IACUC_CHAIR,
                crate::constants::ROLE_IACUC_STAFF,
            ]
            .contains(&r.as_str())
        });
    if !has_global_perm {
        let protocol_id =
            ProtocolService::protocol_id_of_version(&state.db, req.protocol_version_id).await?;
        if !access::is_reviewer_or_vet(&state.db, protocol_id, current_user.id).await? {
            require_permission!(current_user, "aup.review.comment");
        }
    }
    let comment = ProtocolService::add_comment(&state.db, &req, current_user.id).await?;
    // 非同步通知
    tokio::spawn(ProtocolService::notify_review_comment_created(
        state.db.clone(),
        req.protocol_version_id,
        current_user.email.clone(),
        req.content.clone(),
    ));
    Ok(Json(comment))
}

/// 列出審查意見清單
#[utoipa::path(get, path = "/api/v1/reviews/comments", responses((status = 200, description = "意見清單", body = Vec<ReviewCommentResponse>)), tag = "審查管理", security(("bearer" = [])))]
pub async fn list_review_comments(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Query(query): Query<ProtocolIdQuery>,
) -> Result<Json<Vec<ReviewCommentResponse>>> {
    let protocol_id = if let Some(pid) = query.protocol_id {
        pid
    } else if let Some(pvid) = query.protocol_version_id {
        ProtocolService::protocol_id_of_version(&state.db, pvid).await?
    } else {
        return Err(AppError::Validation(
            "protocol_id or protocol_version_id is required".to_string(),
        ));
    };
    let scope =
        access::Scoped::<access::ProtocolId>::authorize(&state.db, &current_user, protocol_id)
            .await?;
    let mut comments = ProtocolService::get_comments(&state.db, scope).await?;
    // #55 盲審：審查者真實身分僅對 IACUC / 審查委員 / 獸醫 / admin 可見；其餘（含 PI、委託人）
    // 後端裁剪 reviewer_name/email，避免直接呼叫 API 繞過前端匿名讀到審查者真名/email。
    // 角色清單對齊前端 useProtocolDetail.ts 的 shouldAnonymizeReviewers。reviewer_id 保留供
    // 前端做穩定的「審查者 A/B/C」匿名分組。
    let can_see_reviewer = current_user.has_permission("aup.review.identity_view");
    if !can_see_reviewer {
        for c in &mut comments {
            c.reviewer_name = "審查者".to_string();
            c.reviewer_email = None;
        }
    }
    Ok(Json(comments))
}

/// 標記審查意見為已解決
#[utoipa::path(post, path = "/api/v1/reviews/comments/{id}/resolve", params(("id" = Uuid, Path, description = "意見 ID")), responses((status = 200, description = "標記成功", body = ReviewComment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn resolve_review_comment(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(id): Path<Uuid>,
) -> Result<Json<ReviewComment>> {
    let comment = ProtocolService::resolve_comment(&state.db, &current_user, id).await?;

    // 非同步檢查：是否所有意見都已解決 → 觸發 all_comments_resolved
    if let Some(protocol_id) = comment.protocol_id {
        tokio::spawn(ProtocolService::notify_if_all_comments_resolved(
            state.db.clone(),
            protocol_id,
        ));
    }

    Ok(Json(comment))
}

/// 回覆審查意見
#[utoipa::path(post, path = "/api/v1/reviews/comments/reply", request_body = ReplyCommentRequest, responses((status = 200, description = "回覆成功", body = ReviewComment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn reply_review_comment(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<ReplyCommentRequest>,
) -> Result<Json<ReviewComment>> {
    req.validate()?;
    access::require_review_reply_access(&state.db, &current_user, req.parent_comment_id).await?;
    let comment = ProtocolService::reply_comment(&state.db, &req, current_user.id).await?;
    Ok(Json(comment))
}

/// 儲存草稿回覆
#[utoipa::path(post, path = "/api/v1/reviews/comments/draft", request_body = SaveDraftRequest, responses((status = 200, description = "儲存成功", body = ReviewComment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn save_reply_draft(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<SaveDraftRequest>,
) -> Result<Json<ReviewComment>> {
    req.validate()?;
    access::require_review_reply_access(&state.db, &current_user, req.comment_id).await?;
    let comment = ProtocolService::save_reply_draft(
        &state.db,
        req.comment_id,
        &req.draft_content,
        current_user.id,
    )
    .await?;
    Ok(Json(comment))
}

/// 取得草稿回覆
#[utoipa::path(get, path = "/api/v1/reviews/comments/{id}/draft", params(("id" = Uuid, Path, description = "意見 ID")), responses((status = 200, description = "草稿內容")), tag = "審查管理", security(("bearer" = [])))]
pub async fn get_reply_draft(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Path(comment_id): Path<Uuid>,
) -> Result<Json<Option<String>>> {
    access::require_review_reply_access(&state.db, &current_user, comment_id).await?;
    let draft = ProtocolService::get_reply_draft(&state.db, comment_id).await?;
    Ok(Json(draft))
}

/// 正式送出草稿回覆
#[utoipa::path(post, path = "/api/v1/reviews/comments/submit-draft", request_body = SubmitReplyRequest, responses((status = 200, description = "送出成功", body = ReviewComment)), tag = "審查管理", security(("bearer" = [])))]
pub async fn submit_reply_from_draft(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    Json(req): Json<SubmitReplyRequest>,
) -> Result<Json<ReviewComment>> {
    ProtocolService::ensure_can_submit_reply_from_draft(&state.db, req.comment_id, current_user.id)
        .await?;
    let comment =
        ProtocolService::submit_reply_from_draft(&state.db, req.comment_id, current_user.id)
            .await?;
    Ok(Json(comment))
}
