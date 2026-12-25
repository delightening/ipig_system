use axum::{routing::post, Router};

use crate::{handlers, AppState};

/// 檔案上傳路由（套用較嚴格的 upload_rate_limit_middleware）
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/protocols/{id}/attachments",
            post(handlers::upload_protocol_attachment),
        )
        .route("/animals/{id}/photos", post(handlers::upload_animal_photo))
        .route(
            "/animals/{id}/pathology/attachments",
            post(handlers::upload_pathology_report),
        )
        .route(
            "/animals/{id}/sacrifice/photos",
            post(handlers::upload_sacrifice_photo),
        )
        .route(
            "/observations/{id}/attachments",
            post(handlers::upload_observation_attachment),
        )
        .route(
            "/hr/leaves/attachments",
            post(handlers::upload_leave_attachment),
        )
        .route("/animals/import/basic", post(handlers::import_basic_data))
        .route(
            "/animals/import/weights",
            post(handlers::import_weight_data),
        )
        .route(
            "/admin/documents/{id}/upload",
            post(handlers::upload_controlled_document),
        )
        // 資安稽核 L-4：訊息附件上傳自 routes/messaging.rs 移入，改套 upload_rate_limit。
        .route(
            "/messages/attachments",
            post(handlers::messaging::upload_attachment),
        )
}
