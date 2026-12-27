//! 請求識別碼：讓「新增」類操作重送時不會多出一筆。
//!
//! 前端對同一次操作帶同一個 `Idempotency-Key`（UUID）。識別碼與業務資料在同一個交易內
//! 寫入，因此兩者同生同滅：業務失敗時識別碼一起復原，成功後重送就取回原本那一筆。
//!
//! 兩個相同識別碼同時到達時，後到的 INSERT 會被主鍵索引擋住，等前一個交易結束：
//! 前者提交 → 取回它的結果；前者復原 → 由後者執行。

use axum::http::HeaderMap;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{AppError, Result};

pub const IDEMPOTENCY_KEY_HEADER: &str = "idempotency-key";

/// 識別碼保留天數。重送只會發生在數分鐘內，7 天已遠超過需要。
const RETENTION_DAYS: i32 = 7;

/// 識別碼的作用範圍：同一個碼用在不同操作上互不影響。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdempotentOperation {
    DocumentCreate,
    ApPaymentCreate,
    ArReceiptCreate,
    AnnualLeaveAdjust,
    EuthanasiaOrderCreate,
    LeaveCreate,
    ObservationCreate,
    ObservationCopy,
    SurgeryCreate,
    SurgeryCopy,
    WeightCreate,
    VaccinationCreate,
    BloodTestCreate,
    CareRecordCreate,
    /// 送審通知信：以送審版本的 id 當識別碼，每次送審只通知一次。
    IacucSubmissionNotify,
}

impl IdempotentOperation {
    fn as_str(self) -> &'static str {
        match self {
            Self::DocumentCreate => "document.create",
            Self::ApPaymentCreate => "ap_payment.create",
            Self::ArReceiptCreate => "ar_receipt.create",
            Self::AnnualLeaveAdjust => "annual_leave.adjust",
            Self::EuthanasiaOrderCreate => "euthanasia_order.create",
            Self::LeaveCreate => "leave.create",
            Self::ObservationCreate => "observation.create",
            Self::ObservationCopy => "observation.copy",
            Self::SurgeryCreate => "surgery.create",
            Self::SurgeryCopy => "surgery.copy",
            Self::WeightCreate => "weight.create",
            Self::VaccinationCreate => "vaccination.create",
            Self::BloodTestCreate => "blood_test.create",
            Self::CareRecordCreate => "care_record.create",
            Self::IacucSubmissionNotify => "iacuc_submission.notify",
        }
    }
}

/// 一次請求的識別碼與內容摘要。
#[derive(Debug, Clone)]
pub struct IdempotentRequest {
    key: Uuid,
    request_hash: String,
}

impl IdempotentRequest {
    pub fn new<T: Serialize>(key: Uuid, payload: &T) -> Result<Self> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|e| AppError::Internal(format!("idempotency payload: {e}")))?;
        Ok(Self {
            key,
            request_hash: hex::encode(Sha256::digest(&bytes)),
        })
    }

    /// 由標頭建立；沒有帶識別碼時回 `None`（照舊執行，不做重複檢查）。
    pub fn from_headers<T: Serialize>(headers: &HeaderMap, payload: &T) -> Result<Option<Self>> {
        let Some(value) = headers.get(IDEMPOTENCY_KEY_HEADER) else {
            return Ok(None);
        };
        let key = value
            .to_str()
            .ok()
            .and_then(|v| Uuid::parse_str(v.trim()).ok())
            .ok_or_else(|| AppError::BadRequest("Idempotency-Key 必須是 UUID".into()))?;
        Self::new(key, payload).map(Some)
    }
}

/// 新增的結果。`replayed` 為 true 表示這是重送、資料早已建立，
/// 呼叫端不可再發一次通知。
#[derive(Debug)]
pub struct Created<T> {
    pub record: T,
    pub replayed: bool,
}

impl<T> Created<T> {
    pub fn new(record: T) -> Self {
        Self {
            record,
            replayed: false,
        }
    }

    pub fn replayed(record: T) -> Self {
        Self {
            record,
            replayed: true,
        }
    }
}

pub struct IdempotencyService;

impl IdempotencyService {
    /// 登記識別碼。回傳 `None` 表示第一次執行，呼叫端以 `resource_id` 繼續；
    /// 回傳 `Some(id)` 表示已執行過，`id` 是當時的資料，呼叫端不可再寫入。
    ///
    /// 必須是交易中的第一個寫入，且業務寫入要用同一個 `tx`。
    pub async fn claim_tx(
        tx: &mut Transaction<'_, Postgres>,
        user_id: Uuid,
        operation: IdempotentOperation,
        request: Option<&IdempotentRequest>,
        resource_id: Uuid,
    ) -> Result<Option<Uuid>> {
        let Some(request) = request else {
            return Ok(None);
        };

        let inserted = sqlx::query(
            r#"
            INSERT INTO idempotency_keys
                (user_id, operation, idempotency_key, request_hash, resource_id)
            VALUES ($1, $2, $3, $4, $5)
            ON CONFLICT (user_id, operation, idempotency_key) DO NOTHING
            "#,
        )
        .bind(user_id)
        .bind(operation.as_str())
        .bind(request.key)
        .bind(&request.request_hash)
        .bind(resource_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();
        if inserted == 1 {
            return Ok(None);
        }

        let (request_hash, existing_id): (String, Uuid) = sqlx::query_as(
            r#"
            SELECT request_hash, resource_id FROM idempotency_keys
            WHERE user_id = $1 AND operation = $2 AND idempotency_key = $3
            "#,
        )
        .bind(user_id)
        .bind(operation.as_str())
        .bind(request.key)
        .fetch_one(&mut **tx)
        .await?;

        if request_hash != request.request_hash {
            return Err(AppError::Conflict(
                "這次送出的內容與先前同一次操作不同，請重新整理後再試".into(),
            ));
        }
        tracing::info!(
            operation = operation.as_str(),
            resource_id = %existing_id,
            "idempotency: 重複請求，回傳原本的結果"
        );
        Ok(Some(existing_id))
    }

    /// 清除過期的識別碼，回傳刪除筆數。
    pub async fn cleanup_expired(pool: &PgPool) -> Result<u64> {
        let result = sqlx::query(
            "DELETE FROM idempotency_keys WHERE created_at < NOW() - make_interval(days => $1)",
        )
        .bind(RETENTION_DAYS)
        .execute(pool)
        .await?;
        Ok(result.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(IDEMPOTENCY_KEY_HEADER, value.parse().expect("header value"));
        headers
    }

    #[test]
    fn missing_header_means_no_check() {
        let request = IdempotentRequest::from_headers(&HeaderMap::new(), &1).expect("ok");
        assert!(request.is_none());
    }

    #[test]
    fn invalid_key_is_rejected_instead_of_ignored() {
        assert!(matches!(
            IdempotentRequest::from_headers(&headers("abc"), &1),
            Err(AppError::BadRequest(_))
        ));
    }

    #[test]
    fn hash_follows_content() {
        let headers = headers("6f2c1c9e-6a55-4b0e-9d0b-0a4a3e0f7a11");
        let hash = |payload: i32| {
            IdempotentRequest::from_headers(&headers, &payload)
                .expect("valid")
                .expect("present")
                .request_hash
        };
        assert_eq!(hash(1), hash(1));
        assert_ne!(hash(1), hash(2));
    }
}
