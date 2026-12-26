//! R32-A6: PDF artifact service — GLP 永久存證寫入。
//!
//! 設計原則：
//! - **Insert-only**：artifact 寫入後不允許 UPDATE / DELETE（GLP §58 audit trail
//!   永久保留要求；類似 user_activity_logs 的 immutability）
//! - **同 tx 寫入**：與「PDF 已產出 + audit log 已寫」放同一個 Transaction，
//!   失敗任一步整批 rollback，避免 partial state
//! - **caller 提供 hash**：本 service 不算 SHA-256，由 caller 在拿到 PDF binary
//!   後直接算（caller 對 binary lifecycle 最清楚）

use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{
    middleware::ActorContext,
    models::pdf_artifact::{CreatePdfArtifact, PdfArtifact, PdfStorageStrategy},
    services::{audit::ActivityLogEntry, AuditService},
    AppError, Result,
};

/// `pdf_artifacts.doc_type` 的值：對應 print-pdf 的 render 路由名稱。
pub mod doc_type {
    pub const MEDICAL_RECORD: &str = "medical_record";
    pub const PROJECT_MEDICAL: &str = "project_medical";
    pub const SURGERY: &str = "surgery";
    pub const BLOOD_TEST: &str = "blood_test";
    pub const AUP: &str = "aup";
    pub const REVIEW_RESULT: &str = "review_result";
    pub const REVIEW_REPLY: &str = "review_reply";
}

/// 一份已產出 PDF 的指紋（SHA-256 與大小）。
///
/// PDF bytes 交給 HTTP 回應之後就被 move 走了，所以要在那之前先算好。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfFingerprint {
    pub sha256_hex: String,
    pub size_bytes: i64,
}

impl PdfFingerprint {
    pub fn of(pdf_bytes: &[u8]) -> Self {
        Self {
            sha256_hex: compute_pdf_hash(pdf_bytes),
            size_bytes: i64::try_from(pdf_bytes.len()).unwrap_or(i64::MAX),
        }
    }
}

/// 一次 PDF 匯出要存證的內容。`resource_type` / `resource_id` 與同一筆稽核事件的
/// entity 相同，日後可以用任一邊查到另一邊。
#[derive(Debug, Clone, Copy)]
pub struct PdfExport<'a> {
    pub resource_type: &'a str,
    pub resource_id: &'a str,
    pub doc_type: &'a str,
    pub fingerprint: &'a PdfFingerprint,
}

/// 記錄一次匯出：寫入稽核事件；`pdf` 為 `Some` 時在**同一個 tx** 內再寫一筆
/// `pdf_artifacts`，其 `hmac_chain_link` 指向剛寫入的那筆稽核。
///
/// 兩者同進退：存證寫不進去時稽核事件也會 rollback，不會留下「有匯出紀錄、
/// 卻沒有檔案指紋」的半套狀態。`pdf` 為 `None`（例如 JSON 格式的匯出）時只寫稽核。
///
/// PDF 沒有另外存檔，`storage_strategy` 一律是 `transient`：留下的是「誰在何時
/// 拿到雜湊為何的檔案」，日後有人拿出一份 PDF 時可以比對是否為系統所出。
///
/// 回傳稽核事件的 id。
pub async fn record_export(
    pool: &PgPool,
    actor: &ActorContext,
    entry: ActivityLogEntry<'_>,
    pdf: Option<PdfExport<'_>>,
) -> Result<Uuid> {
    let request_ip = entry.request_context.as_ref().and_then(|c| c.ip_address);
    let user_agent = entry.request_context.as_ref().and_then(|c| c.user_agent);

    let mut tx = pool.begin().await?;
    let log_id = AuditService::log_activity_tx(&mut tx, actor, entry).await?;

    if let Some(pdf) = pdf {
        let generated_by = actor.actor_user_id().ok_or_else(|| {
            AppError::Internal("PDF 存證需要使用者身分，但 actor 沒有 user id".into())
        })?;
        let link = log_id.to_string();
        insert_artifact_tx(
            &mut tx,
            CreatePdfArtifact {
                resource_type: pdf.resource_type,
                resource_id: pdf.resource_id,
                pdf_blob_hash: &pdf.fingerprint.sha256_hex,
                pdf_size_bytes: pdf.fingerprint.size_bytes,
                doc_type: pdf.doc_type,
                generated_by,
                request_ip,
                user_agent,
                electronic_signature_id: None,
                hmac_chain_link: Some(&link),
                attachment_id: None,
                storage_strategy: PdfStorageStrategy::Transient,
            },
        )
        .await?;
    }

    tx.commit().await?;
    Ok(log_id)
}

/// 匯出端點交付檔案之前呼叫：記錄這次匯出，**PDF 存證寫不進去就回錯誤，
/// 呼叫端必須以 `?` 中止，不把檔案交給使用者**（使用者 2026-12-26 決定）。
/// 否則外流的 PDF 會沒有任何指紋可以比對是否為系統所出。
///
/// 沒有 PDF 的匯出（`pdf` 為 `None`，例如 JSON）沒有存證可言，稽核寫入失敗時
/// 維持只記 log。
pub async fn record_export_before_delivery(
    pool: &PgPool,
    actor: &ActorContext,
    entry: ActivityLogEntry<'_>,
    pdf: Option<PdfExport<'_>>,
) -> Result<()> {
    let event_type = entry.event_type;
    let Err(e) = record_export(pool, actor, entry, pdf).await else {
        return Ok(());
    };
    let Some(pdf) = pdf else {
        tracing::error!("寫入匯出稽核失敗 ({event_type}): {e}");
        return Ok(());
    };
    tracing::error!(
        resource_type = pdf.resource_type,
        resource_id = pdf.resource_id,
        doc_type = pdf.doc_type,
        "寫入匯出稽核與 PDF 存證失敗，已擋下匯出 ({event_type}): {e}"
    );
    Err(AppError::PdfNotArchived(not_archived_message(&e)))
}

/// 給使用者看的說明。只分「連不上」與「寫不進去」兩種，不帶資料庫的原始錯誤。
fn not_archived_message(cause: &AppError) -> String {
    let reason = match cause {
        AppError::Database(
            sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_),
        ) => "資料庫暫時無法連線",
        _ => "資料庫無法寫入存證紀錄",
    };
    format!(
        "PDF 存證寫入失敗（{reason}），因此沒有匯出檔案。請稍後再試；若持續發生，請通知系統管理員。"
    )
}

/// 在給定 tx 內 INSERT 一筆 pdf_artifact，回傳新 row 的 id。
///
/// 失敗（FK violation / CHECK constraint 等）→ caller drop tx 即 rollback。
pub async fn insert_artifact_tx<'c>(
    tx: &mut Transaction<'c, Postgres>,
    req: CreatePdfArtifact<'_>,
) -> Result<Uuid> {
    if req.pdf_size_bytes < 0 {
        return Err(AppError::Validation("pdf_size_bytes 不可為負".into()));
    }
    // hex 驗證限定 lowercase — 與 compute_pdf_hash 產出一致 + 對齊 migration 053
    // CHECK constraint。任何 caller 自己 hash 應走 compute_pdf_hash，避免大寫變體。
    if req.pdf_blob_hash.len() != 64
        || !req
            .pdf_blob_hash
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    {
        return Err(AppError::Validation(format!(
            "pdf_blob_hash 應為 64 字元 lowercase SHA-256 hex（收到 {} 字元，必須 [0-9a-f]）",
            req.pdf_blob_hash.len()
        )));
    }
    // service 層先驗 storage_strategy / attachment_id 一致性 → 提供清晰錯誤訊息
    // （優於 DB CHECK constraint 拋的 generic constraint error）
    match (req.storage_strategy, req.attachment_id) {
        (PdfStorageStrategy::Attachment, None) => {
            return Err(AppError::Validation(
                "storage_strategy=attachment 必須提供 attachment_id".into(),
            ));
        }
        (PdfStorageStrategy::Transient, Some(_)) => {
            return Err(AppError::Validation(
                "storage_strategy=transient 不可帶 attachment_id".into(),
            ));
        }
        _ => {}
    }

    let storage = req.storage_strategy.as_str();
    let row: (Uuid,) = sqlx::query_as(
        r#"
        INSERT INTO pdf_artifacts (
            resource_type, resource_id, pdf_blob_hash, pdf_size_bytes, doc_type,
            generated_by, request_ip, user_agent,
            electronic_signature_id, hmac_chain_link,
            attachment_id, storage_strategy
        )
        VALUES ($1, $2, $3, $4, $5, $6, $7::inet, $8, $9, $10, $11, $12)
        RETURNING id
        "#,
    )
    .bind(req.resource_type)
    .bind(req.resource_id)
    .bind(req.pdf_blob_hash)
    .bind(req.pdf_size_bytes)
    .bind(req.doc_type)
    .bind(req.generated_by)
    .bind(req.request_ip)
    .bind(req.user_agent)
    .bind(req.electronic_signature_id)
    .bind(req.hmac_chain_link)
    .bind(req.attachment_id)
    .bind(storage)
    .fetch_one(&mut **tx)
    .await?;

    Ok(row.0)
}

/// 計算 PDF binary 的 SHA-256，回傳 64 字元 hex string。
///
/// 抽出 helper 是因為 caller 拿到 PDF 後通常立即算 hash + 寫 artifact，
/// 集中於此確保所有 caller 用同一演算法（避免日後 SHA-512 / Blake3 不一致）。
pub fn compute_pdf_hash(pdf_bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(pdf_bytes);
    let result = hasher.finalize();
    result.iter().map(|b| format!("{:02x}", b)).collect()
}

/// 用 id 取單筆 artifact。供「重新下載已存證 PDF」場景使用（從 attachments
/// 取 binary + 比對 pdf_blob_hash 確認未被竄改）。R32-A4 endpoint 整合時呼叫。
pub async fn find_artifact_by_id(pool: &sqlx::PgPool, id: Uuid) -> Result<Option<PdfArtifact>> {
    let row = sqlx::query_as::<_, PdfArtifact>(
        r#"SELECT id, resource_type, resource_id, pdf_blob_hash, pdf_size_bytes,
                  doc_type, generated_by, generated_at,
                  request_ip::text AS request_ip, user_agent,
                  electronic_signature_id, hmac_chain_link,
                  attachment_id, storage_strategy, created_at
           FROM pdf_artifacts WHERE id = $1"#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

/// 列出某資源的所有 artifact（DESC by generated_at）。
///
/// 給 GLP 稽核 UI 用：「此 protocol 歷年來被誰下載過幾次 PDF」。後續 admin UI 呼叫。
pub async fn list_artifacts_by_resource(
    pool: &sqlx::PgPool,
    resource_type: &str,
    resource_id: &str,
) -> Result<Vec<PdfArtifact>> {
    let rows = sqlx::query_as::<_, PdfArtifact>(
        r#"
        SELECT id, resource_type, resource_id, pdf_blob_hash, pdf_size_bytes,
               doc_type, generated_by, generated_at,
               request_ip::text AS request_ip, user_agent,
               electronic_signature_id, hmac_chain_link,
               attachment_id, storage_strategy, created_at
        FROM pdf_artifacts
        WHERE resource_type = $1 AND resource_id = $2
        ORDER BY generated_at DESC
        "#,
    )
    .bind(resource_type)
    .bind(resource_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_pdf_hash_returns_64_hex_chars() {
        let hash = compute_pdf_hash(b"test pdf content");
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn compute_pdf_hash_deterministic() {
        let h1 = compute_pdf_hash(b"hello");
        let h2 = compute_pdf_hash(b"hello");
        assert_eq!(h1, h2);
    }

    #[test]
    fn compute_pdf_hash_differs_for_different_input() {
        let h1 = compute_pdf_hash(b"hello");
        let h2 = compute_pdf_hash(b"world");
        assert_ne!(h1, h2);
    }

    #[test]
    fn compute_pdf_hash_only_produces_lowercase_hex() {
        // 對齊 insert_artifact_tx 的 hex 格式驗證 — 大寫 / 非 hex 必拒
        let hash = compute_pdf_hash(b"verify case");
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(hash, hash.to_lowercase(), "compute_pdf_hash 應產 lowercase");
    }

    #[test]
    fn fingerprint_matches_hash_and_length() {
        let bytes = b"%PDF-1.7 fingerprint";
        let fp = PdfFingerprint::of(bytes);
        assert_eq!(fp.sha256_hex, compute_pdf_hash(bytes));
        assert_eq!(fp.size_bytes, bytes.len() as i64);
    }

    #[test]
    fn fingerprint_of_empty_input_is_well_formed() {
        let fp = PdfFingerprint::of(b"");
        assert_eq!(fp.size_bytes, 0);
        assert!(is_valid_lowercase_sha256_hex(&fp.sha256_hex));
    }

    #[test]
    fn storage_strategy_as_str_matches_db_constraint() {
        // 對齊 migration 053 CHECK 約束
        assert_eq!(PdfStorageStrategy::Attachment.as_str(), "attachment");
        assert_eq!(PdfStorageStrategy::Transient.as_str(), "transient");
        assert_eq!(PdfStorageStrategy::S3.as_str(), "s3");
    }

    /// 純驗證 hex 規則（不打 DB）— 與 insert_artifact_tx 內判斷邏輯同步。
    /// 若改 hex 規則時，重複此邏輯維護兩處的成本被測試壓住。
    fn is_valid_lowercase_sha256_hex(s: &str) -> bool {
        s.len() == 64
            && s.chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    }

    #[test]
    fn hex_validation_rejects_uppercase() {
        // 對齊 PR #318 round 2 review：大寫 hex 不該被接受（compute_pdf_hash 產
        // lowercase + DB CHECK 限定 [0-9a-f]）
        let upper = "DEADBEEF".repeat(8); // 64 chars 大寫
        assert!(!is_valid_lowercase_sha256_hex(&upper));
        let lower = "deadbeef".repeat(8);
        assert!(is_valid_lowercase_sha256_hex(&lower));
    }

    #[test]
    fn hex_validation_rejects_wrong_length_or_non_hex() {
        assert!(!is_valid_lowercase_sha256_hex("a")); // too short
        assert!(!is_valid_lowercase_sha256_hex(&"a".repeat(63))); // 63
        assert!(!is_valid_lowercase_sha256_hex(&"g".repeat(64))); // not hex
        assert!(is_valid_lowercase_sha256_hex(&"0".repeat(64))); // valid edge
    }
}
