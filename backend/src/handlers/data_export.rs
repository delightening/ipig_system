//! 全庫 IDXF 匯出 / 匯入 Handler
//!
//! GET /admin/data-export
//! POST /admin/data-import

use axum::extract::Multipart;
use axum::{
    body::Body,
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    Extension, Json,
};
use serde::Deserialize;

use uuid::Uuid;

use crate::{
    middleware::{ActorContext, CurrentUser},
    require_permission,
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        export_full_database, import_idxf, AuditService, ExportFormat, ExportParams, ImportMode,
        ImportResult,
    },
    startup::ensure_admin_user_after_import,
    time, AppError, AppState, Result,
};

use super::user::require_reauth_token;

#[derive(Debug, Deserialize)]
pub struct DataExportQuery {
    #[serde(rename = "include_audit")]
    pub include_audit: Option<bool>,
    #[serde(default)]
    pub format: Option<String>,
}

/// 一鍵匯出全庫
/// GET /admin/data-export?include_audit=true&format=json|zip
///
/// R30-19：`include_audit` 預設改為 `true`，以符合 GLP / 21 CFR §11.10(c)
/// 對「準確完整紀錄副本」的要求。明確傳 `include_audit=false` 才會略過稽核大表。
pub async fn full_database_export(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    headers: HeaderMap,
    Query(params): Query<DataExportQuery>,
) -> Result<Response> {
    require_permission!(current_user, "admin.data.export");
    // C5: 全庫匯出屬高度敏感操作，強制要求 reauth（二次密碼確認）
    require_reauth_token(&headers, &state, &current_user)?;

    let include_audit = params.include_audit.unwrap_or(true);
    let format = match params.format.as_deref() {
        Some("zip") => ExportFormat::Zip,
        _ => ExportFormat::Json,
    };
    let export_params = ExportParams {
        include_audit,
        format,
    };

    let bytes = export_full_database(&state.db, export_params).await?;

    let display = format!(
        "全庫匯出 (include_audit={}, format={:?})",
        include_audit, format
    );
    let actor = ActorContext::User(current_user.clone());
    if let Err(e) = AuditService::log_activity_oneshot(
        &state.db,
        &actor,
        ActivityLogEntry {
            event_category: "ADMIN",
            event_type: "DATA_EXPORT",
            entity: Some(AuditEntity::new("database", Uuid::nil(), &display)),
            data_diff: None,
            request_context: None,
        },
    )
    .await
    {
        tracing::error!("審計日誌寫入失敗: {e}");
    }

    let (ext, content_type) = match format {
        ExportFormat::Zip => ("zip", "application/zip"),
        ExportFormat::Json => ("json", "application/json; charset=utf-8"),
    };
    let filename = format!(
        "ipig_export_{}.{}",
        time::now_taiwan().format("%Y%m%d_%H%M%S"),
        ext
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            crate::utils::http::content_disposition_header(&filename),
        )
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(Body::from(bytes))
        .map_err(|e| AppError::Internal(format!("Build response: {e}")))
}

/// 匯入 IDXF JSON 或 Zip
/// POST /admin/data-import (multipart, field: file)
/// 遇重複則取代（ON CONFLICT DO UPDATE）
pub async fn full_database_import(
    State(state): State<AppState>,
    Extension(current_user): Extension<CurrentUser>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Json<ImportResult>> {
    require_permission!(current_user, "admin.data.import");
    require_reauth_token(&headers, &state, &current_user)?;

    let (file_data, _file_name) = parse_import_file(&mut multipart).await?;
    // actor 要在 import 之前就備好：匯入過程中的 TRUNCATE 清理會用它寫一筆同 tx 的
    // 稽核事件（見 data_import::cleanup_partial_unique_tables），不能等到匯入完成後
    // 才建——那時清空早已 commit。
    let actor = ActorContext::User(current_user.clone());
    let mut result = import_idxf(&state.db, &actor, &file_data, ImportMode::Append).await?;

    // 匯入後確保 admin 可登入（重設密碼為 ADMIN_INITIAL_PASSWORD）
    let admin_reset = ensure_admin_user_after_import(&state.db, &state.config).await;
    report_admin_reset_failure(admin_reset, &mut result);

    let display = format!(
        "全庫匯入: {} 表, {} 筆新增, {} 筆略過",
        result.tables_processed, result.rows_inserted, result.rows_skipped
    );
    if let Err(e) = AuditService::log_activity_oneshot(
        &state.db,
        &actor,
        ActivityLogEntry {
            event_category: "ADMIN",
            event_type: "DATA_IMPORT",
            entity: Some(AuditEntity::new("database", Uuid::nil(), &display)),
            data_diff: None,
            request_context: None,
        },
    )
    .await
    {
        tracing::error!("審計日誌寫入失敗: {e}");
    }

    Ok(Json(result))
}

/// 資料已匯入，重設管理員失敗時不回錯誤（否則會被誤認為整批沒匯入），
/// 改列進匯入結果的錯誤清單，由畫面顯示。
fn report_admin_reset_failure<E: std::fmt::Display>(
    outcome: std::result::Result<(), E>,
    result: &mut ImportResult,
) {
    if let Err(e) = outcome {
        tracing::error!("匯入後重設管理員帳號失敗: {e}");
        result.errors.push(
            "資料已匯入，但管理員帳號重設失敗，可能無法以管理員登入。登出前請先確認管理員密碼可用。"
                .to_string(),
        );
    }
}

async fn parse_import_file(multipart: &mut Multipart) -> Result<(Vec<u8>, String)> {
    let mut file_data: Option<Vec<u8>> = None;
    let mut file_name = String::from("unknown");
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::Validation(format!("解析檔案欄位失敗: {}", e)))?
    {
        if field.name() == Some("file") {
            file_name = field
                .file_name()
                .map(String::from)
                .unwrap_or_else(|| "unknown".to_string());
            let data = field
                .bytes()
                .await
                .map_err(|e| AppError::Validation(format!("讀取檔案資料失敗: {}", e)))?;
            file_data = Some(data.to_vec());
        }
    }
    let file_data = file_data.ok_or_else(|| AppError::Validation("未找到檔案".to_string()))?;
    if file_data.len() > crate::constants::FILE_MAX_DATA_IMPORT {
        return Err(AppError::Validation(format!(
            "檔案大小不能超過 {} MB",
            crate::constants::FILE_MAX_DATA_IMPORT / 1024 / 1024
        )));
    }
    Ok((file_data, file_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn import_result() -> ImportResult {
        ImportResult {
            tables_processed: 1,
            rows_inserted: 1,
            rows_skipped: 0,
            errors: vec![],
            skipped_details: vec![],
        }
    }

    #[test]
    fn admin_reset_failure_is_listed_in_the_import_result() {
        let mut result = import_result();
        report_admin_reset_failure(Err("connection refused at 10.0.0.1"), &mut result);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("管理員帳號重設失敗"));
        assert!(!result.errors[0].contains("10.0.0.1"), "不可外洩原始錯誤");
    }

    #[test]
    fn successful_admin_reset_adds_no_error() {
        let mut result = import_result();
        report_admin_reset_failure(Ok::<(), String>(()), &mut result);
        assert!(result.errors.is_empty());
    }
}
