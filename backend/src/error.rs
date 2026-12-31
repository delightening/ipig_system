use axum::extract::rejection::JsonRejection;
use axum::{
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use utoipa::ToSchema;

pub type Result<T> = std::result::Result<T, AppError>;

/// API 錯誤回應格式（供 Swagger 文件展示）
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct ErrorResponse {
    /// 錯誤資訊
    pub error: ErrorDetail,
}

/// 錯誤詳細資訊
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct ErrorDetail {
    /// 錯誤訊息
    pub message: String,
    /// HTTP 狀態碼
    pub code: u16,
    /// 是否阻斷操作
    pub blocking: bool,
    /// 業務錯誤代碼（用於前端 i18n key 映射或 telemetry，可選）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Authentication required")]
    Unauthorized,

    /// 登入失敗（帳號或密碼錯誤），回傳 401
    #[error("{0}")]
    InvalidCredentials(String),

    #[error("Permission denied: {0}")]
    Forbidden(String),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Validation error: {0}")]
    Validation(String),

    /// 與 Validation 同義（同樣回 400），但攜帶業務錯誤代碼供前端 i18n / telemetry 使用。
    /// 新增驗證錯誤建議優先用此變體；既有 Validation(String) 為相容性保留。
    #[error("Validation error [{code}]: {message}")]
    ValidationWithCode { code: String, message: String },

    #[error("Bad request: {0}")]
    BadRequest(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Duplicate warning: {message}")]
    DuplicateWarning {
        message: String,
        existing_animals: Vec<serde_json::Value>,
    },

    /// 移除角色時對方身上仍有卡住的單據。帶明細清單供前端逐筆顯示，
    /// 並據以提供「強制移除」選項（僅系統管理員）。
    #[error("Unsettled items: {message}")]
    UnsettledItems { message: String, items: Vec<String> },

    /// 儲位庫存不足而擋下領用。對前端與 `BusinessRule` 完全一致（422 + 原訊息），
    /// 差別只在額外攜帶結構化欄位。
    ///
    /// 為什麼需要這個變體，而不是沿用 `BusinessRule(String)`：
    /// 「領不出來就通知倉管」的通知**只能在 transaction rollback 之後發**——
    /// 擋下的當下整個 tx 會回滾，寫在裡面的通知會一起消失。呼叫端因此得等錯誤
    /// 傳出來、tx 收掉之後才發，而那時它需要知道是哪個儲位、哪個品項、差多少。
    ///
    /// 不靠字串比對去認這件事：那段訊息是寫給現場看的，本來就會被改文案，
    /// 而它一改，通知就會靜默停止發送且沒有任何徵兆。
    #[error("Insufficient stock: {message}")]
    InsufficientStock {
        message: String,
        storage_location_id: uuid::Uuid,
        product_id: uuid::Uuid,
        on_hand: rust_decimal::Decimal,
        required: rust_decimal::Decimal,
    },

    #[error("Business rule violation: {0}")]
    BusinessRule(String),

    #[error("Too many requests: {0}")]
    TooManyRequests(String),

    /// PDF 已產出，但存證（`pdf_artifacts`）寫不進去，因此不交付檔案。回 500，
    /// 與 `Internal` 不同的是訊息會原樣給使用者看：這是刻意擋下，要說明原因。
    /// 內容由 `services::pdf_artifact` 組成，不可放資料庫的原始錯誤。
    #[error("PDF export not archived: {0}")]
    PdfNotArchived(String),

    /// 全庫匯出有資料表讀不出來，因此不交付檔案。回 500，訊息原樣給使用者看：
    /// 缺表的匯出檔看起來跟完整的一樣，不說明就會被當成可用的備份。
    /// 內容只放資料表名稱，不可放資料庫的原始錯誤。
    #[error("Export incomplete: {0}")]
    ExportIncomplete(String),

    #[error("Internal error: {0}")]
    Internal(String),

    #[error(transparent)]
    Database(#[from] sqlx::Error),

    #[error(transparent)]
    Anyhow(#[from] anyhow::Error),
}

impl From<rust_xlsxwriter::XlsxError> for AppError {
    fn from(err: rust_xlsxwriter::XlsxError) -> Self {
        AppError::Internal(format!("Excel generation error: {}", err))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // DuplicateWarning 需要特殊的 JSON 回應格式
        if let AppError::DuplicateWarning {
            message,
            existing_animals,
        } = &self
        {
            let body = Json(json!({
                "error": {
                    "message": message,
                    "code": 409,
                    "blocking": false,
                    "warning_type": "duplicate_ear_tag",
                    "existing_animals": existing_animals
                }
            }));
            return (StatusCode::CONFLICT, body).into_response();
        }

        // UnsettledItems 同樣需要帶明細清單的格式：前端逐筆列出卡住的單據，
        // 並依 warning_type 判斷要不要提供「強制移除」選項（不靠比對訊息字串）。
        if let AppError::UnsettledItems { message, items } = &self {
            let body = Json(json!({
                "error": {
                    "message": message,
                    "code": 409,
                    "blocking": true,
                    "warning_type": "unsettled_items",
                    "items": items
                }
            }));
            return (StatusCode::CONFLICT, body).into_response();
        }

        let (status, error_message) = match &self {
            AppError::Unauthorized => (StatusCode::UNAUTHORIZED, self.to_string()),
            AppError::InvalidCredentials(msg) => (StatusCode::UNAUTHORIZED, msg.clone()),
            AppError::Forbidden(msg) => (StatusCode::FORBIDDEN, msg.clone()),
            AppError::NotFound(msg) => (StatusCode::NOT_FOUND, msg.clone()),
            AppError::Validation(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AppError::ValidationWithCode { message, .. } => {
                (StatusCode::BAD_REQUEST, message.clone())
            }
            AppError::BadRequest(msg) => (StatusCode::BAD_REQUEST, msg.clone()),
            AppError::Conflict(msg) => (StatusCode::CONFLICT, msg.clone()),
            AppError::UnsettledItems { .. } => {
                // 同 DuplicateWarning：已在上方 if let 提前 return，理論上不可達。
                unreachable!("UnsettledItems 應在 IntoResponse 開頭的 if let 中處理")
            }
            AppError::DuplicateWarning { .. } => {
                // LOW-03: 此分支已在上方 if let 提前 return，理論上不可達。
                // 使用 unreachable! 使迴歸在 debug build 中立即 panic 而非靜默繼續。
                unreachable!("DuplicateWarning 應在 IntoResponse 開頭的 if let 中處理")
            }
            // 與 BusinessRule 走同一個狀態碼與同一則訊息：結構化欄位只給
            // commit 邊界外的通知用，前端看到的東西一個字都沒變。
            AppError::InsufficientStock { message, .. } => {
                (StatusCode::UNPROCESSABLE_ENTITY, message.clone())
            }
            AppError::BusinessRule(msg) => (StatusCode::UNPROCESSABLE_ENTITY, msg.clone()),
            AppError::TooManyRequests(msg) => (StatusCode::TOO_MANY_REQUESTS, msg.clone()),
            // 原始錯誤已在 `pdf_artifact` 記 log
            AppError::PdfNotArchived(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg.clone()),
            // 原始錯誤已在 `data_export` 記 log
            AppError::ExportIncomplete(msg) => (StatusCode::INTERNAL_SERVER_ERROR, msg.clone()),
            AppError::Internal(msg) => {
                tracing::error!("Internal error: {}", msg);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
            AppError::Database(e) => {
                tracing::error!("Database error: {}", e);
                // PoolTimedOut、PoolClosed 為暫時性資源不足，回傳 503 建議重試
                if matches!(e, sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed) {
                    let body = Json(json!({
                        "error": {
                            "message": "服務暫時忙碌，請稍後再試",
                            "code": 503,
                            "blocking": false
                        }
                    }));
                    return (
                        StatusCode::SERVICE_UNAVAILABLE,
                        [(header::RETRY_AFTER, "2")],
                        body,
                    )
                        .into_response();
                }
                // 依 DB 錯誤碼回傳正確的 HTTP 狀態碼（而非統一 500）
                let (status, user_msg) = match e {
                    sqlx::Error::Database(ref db_err) => match db_err.code().as_deref() {
                        Some("23505") => (
                            StatusCode::CONFLICT,
                            "資料重複，請檢查輸入欄位是否已存在相同資料".to_string(),
                        ),
                        Some("23503") => (
                            StatusCode::BAD_REQUEST,
                            "關聯資料不存在，請確認參照的資料是否正確".to_string(),
                        ),
                        Some("23502") => (StatusCode::BAD_REQUEST, "必填欄位不可為空".to_string()),
                        Some("23514") => (
                            StatusCode::BAD_REQUEST,
                            "資料不符合欄位限制條件".to_string(),
                        ),
                        _ => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "資料庫操作失敗，請稍後再試".to_string(),
                        ),
                    },
                    sqlx::Error::RowNotFound => (StatusCode::NOT_FOUND, "查無相關資料".to_string()),
                    _ => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "資料庫操作失敗，請稍後再試".to_string(),
                    ),
                };
                (status, user_msg)
            }
            AppError::Anyhow(e) => {
                tracing::error!("Unexpected error: {:?}", e);
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Unexpected error".to_string(),
                )
            }
        };

        // ValidationWithCode 帶業務 error_code，注入到 JSON；其他變體 error_code = None，
        // ErrorDetail 上的 #[serde(skip_serializing_if = "Option::is_none")] 自動省略該欄位
        // → 既有變體 JSON shape 不變（向後相容）。
        let error_code = if let AppError::ValidationWithCode { code, .. } = &self {
            Some(code.clone())
        } else {
            None
        };

        let body = Json(ErrorResponse {
            error: ErrorDetail {
                message: error_message,
                code: status.as_u16(),
                blocking: true,
                error_code,
            },
        });

        (status, body).into_response()
    }
}

// 處理 JSON 反序列化錯誤
impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        tracing::warn!("JSON rejection: {}", rejection);
        let error_message = match rejection {
            JsonRejection::JsonDataError(_) => {
                "請求資料格式錯誤，請確認欄位格式是否正確".to_string()
            }
            JsonRejection::JsonSyntaxError(_) => {
                "請求內容格式有誤，請確認 JSON 語法是否正確".to_string()
            }
            JsonRejection::MissingJsonContentType(_) => {
                "缺少 Content-Type: application/json 標頭".to_string()
            }
            _ => "請求解析失敗，請確認資料格式".to_string(),
        };
        AppError::Validation(error_message)
    }
}

// 處理 validator 驗證錯誤
impl From<validator::ValidationErrors> for AppError {
    fn from(errors: validator::ValidationErrors) -> Self {
        tracing::warn!("Validation failed: {}", errors);
        AppError::Validation("輸入資料驗證失敗，請確認各欄位格式是否正確".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    /// 輔助函式：從 Response 取出 status + JSON body
    async fn extract_response(error: AppError) -> (StatusCode, serde_json::Value) {
        let response = error.into_response();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1024 * 64)
            .await
            .expect("read body");
        let json: serde_json::Value = serde_json::from_slice(&body).expect("parse JSON");
        (status, json)
    }

    #[tokio::test]
    async fn test_unauthorized_returns_401() {
        let (status, json) = extract_response(AppError::Unauthorized).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"]["code"], 401);
        assert_eq!(json["error"]["blocking"], true);
    }

    #[tokio::test]
    async fn test_forbidden_returns_403() {
        let (status, json) = extract_response(AppError::Forbidden("no access".into())).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json["error"]["code"], 403);
        assert_eq!(json["error"]["message"], "no access");
    }

    #[tokio::test]
    async fn test_not_found_returns_404() {
        let (status, json) = extract_response(AppError::NotFound("missing".into())).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], 404);
    }

    #[tokio::test]
    async fn test_validation_returns_400() {
        let (status, _) = extract_response(AppError::Validation("bad input".into())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_conflict_returns_409() {
        let (status, _) = extract_response(AppError::Conflict("duplicate".into())).await;
        assert_eq!(status, StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn test_business_rule_returns_422() {
        let (status, json) = extract_response(AppError::BusinessRule("rule violated".into())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["error"]["code"], 422);
    }

    /// `InsufficientStock` 對前端必須與 `BusinessRule` **無法區分**。
    ///
    /// 這條釘住「加結構化欄位不動 API contract」這個前提。改動的目的只是讓
    /// commit 邊界外的呼叫端拿得到 location/product 去發通知；若有人順手把它
    /// 改成別的狀態碼、或在訊息外面多包一層，現場看到的錯誤就變了，
    /// 而那不是這次改動的意圖。直接比對兩種變體的完整回應，不只比狀態碼。
    #[tokio::test]
    async fn test_insufficient_stock_is_indistinguishable_from_business_rule() {
        let msg = "儲位「A18 貨架8」的「CON-GLV-003 7號無菌手套」帳面只有 5 盒，這張單要領 9 盒。";

        let (status, json) = extract_response(AppError::InsufficientStock {
            message: msg.to_string(),
            storage_location_id: uuid::Uuid::nil(),
            product_id: uuid::Uuid::nil(),
            on_hand: rust_decimal::Decimal::from(5),
            required: rust_decimal::Decimal::from(9),
        })
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(json["error"]["code"], 422);
        assert_eq!(json["error"]["message"], msg);

        let (br_status, br_json) = extract_response(AppError::BusinessRule(msg.to_string())).await;
        assert_eq!(status, br_status);
        assert_eq!(json, br_json, "同一則訊息下，兩個變體的回應必須逐欄相同");
    }

    #[tokio::test]
    async fn test_too_many_requests_returns_429() {
        let (status, json) = extract_response(AppError::TooManyRequests("slow down".into())).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(json["error"]["code"], 429);
    }

    #[tokio::test]
    async fn test_internal_hides_message() {
        let (status, json) =
            extract_response(AppError::Internal("DB connection string leaked".into())).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        // 不應洩漏內部錯誤訊息
        assert_eq!(json["error"]["message"], "Internal server error");
    }

    #[tokio::test]
    async fn test_duplicate_warning_returns_409_with_existing_animals() {
        let animals = vec![json!({"ear_tag": "001", "id": "abc"})];
        let (status, json) = extract_response(AppError::DuplicateWarning {
            message: "ear tag exists".into(),
            existing_animals: animals,
        })
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(json["error"]["blocking"], false);
        assert_eq!(json["error"]["warning_type"], "duplicate_ear_tag");
        assert!(json["error"]["existing_animals"].is_array());
    }

    #[tokio::test]
    async fn test_unsettled_items_returns_409_with_items() {
        let (status, json) = extract_response(AppError::UnsettledItems {
            message: "此使用者身上還有 1 件未結清事項".into(),
            items: vec!["待他確認的職務代理：使用者B 2026-07-24".into()],
        })
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        // blocking=true：與 DuplicateWarning 的警告性質不同，這是真的擋下來了。
        assert_eq!(json["error"]["blocking"], true);
        assert_eq!(json["error"]["warning_type"], "unsettled_items");
        assert_eq!(json["error"]["items"].as_array().map(|a| a.len()), Some(1));
    }

    #[tokio::test]
    async fn test_db_pool_timeout_returns_503_with_retry_after() {
        let error = AppError::Database(sqlx::Error::PoolTimedOut);
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok()),
            Some("2")
        );
    }

    #[tokio::test]
    async fn test_db_row_not_found_returns_404() {
        let (status, json) = extract_response(AppError::Database(sqlx::Error::RowNotFound)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["message"], "查無相關資料");
    }

    #[tokio::test]
    async fn test_validation_with_code_returns_400_and_carries_error_code() {
        let (status, json) = extract_response(AppError::ValidationWithCode {
            code: "doc.line.shelf_required".into(),
            message: "第 1 行：儲位/貨架為必填項".into(),
        })
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(json["error"]["code"], 400);
        assert_eq!(json["error"]["message"], "第 1 行：儲位/貨架為必填項");
        assert_eq!(json["error"]["error_code"], "doc.line.shelf_required");
        assert_eq!(json["error"]["blocking"], true);
    }

    #[tokio::test]
    async fn test_plain_validation_does_not_include_error_code_field() {
        // 向後相容：既有 AppError::Validation(String) 的 JSON shape 不應出現 error_code 欄位
        let (_, json) = extract_response(AppError::Validation("bad input".into())).await;
        assert!(
            json["error"].get("error_code").is_none(),
            "Validation 變體不應序列化 error_code 欄位以保向後相容"
        );
    }

    #[tokio::test]
    async fn test_invalid_credentials_returns_401() {
        let (status, json) =
            extract_response(AppError::InvalidCredentials("wrong password".into())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"]["message"], "wrong password");
    }
}
