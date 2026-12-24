//! 共用驗證函式。
//!
//! # 慣例：validate-after-trim
//!
//! 本模組所有 string 驗證函式於規則計算前統一 `.trim()`，呼叫端**不需**事前 trim：
//!
//! - `validate_reason_text` / `validate_pen_location` — 內部 `.trim()` 後判定空與長度
//! - `validate_ear_tag` — 純數字格式化檢查，空白會自然 fail（`parse::<u32>()` 拒絕含空白）
//!
//! DB 寫入由呼叫端決定存原始或 trimmed 字串，建議存 trimmed 避免 audit 受 leading/trailing
//! 空白污染（`validate_reason_text` 文件已說明）。

/// R30-9b: 自由文字「理由」欄位上限（HMAC chain v3 binding 一行 row payload，避免暴漲）。
pub const REASON_TEXT_MAX_CHARS: usize = 1000;

/// 驗證自由文字「理由」欄位（撤銷簽章 reason / 變更申請 reason 等）。
///
/// 規則：
/// 1. trim 後不可為空（防只送空白繞過 required 檢查）
/// 2. trim 後字元數 ≤ [`REASON_TEXT_MAX_CHARS`]（用 chars().count() 而非 byte len，
///    支援中文：1000 中文字 = 3000 bytes，bytes 限制會誤拒）
///
/// 設計：以 trim 後規則計算，handler 與 service 規則一致；DB 層另存原始或 trimmed
/// 由呼叫端決定（建議存 trimmed，避免 leading/trailing 空白污染 audit）。
///
/// 給 `#[derive(Validate)]` 用：`#[validate(custom(function = "validate_reason_text"))]`
pub fn validate_reason_text(reason: &str) -> Result<(), validator::ValidationError> {
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        let mut e = validator::ValidationError::new("reason_required");
        e.message = Some(std::borrow::Cow::Borrowed("理由不可為空"));
        return Err(e);
    }
    if trimmed.chars().count() > REASON_TEXT_MAX_CHARS {
        let mut e = validator::ValidationError::new("reason_too_long");
        e.message = Some(std::borrow::Cow::Owned(format!(
            "理由不可超過 {REASON_TEXT_MAX_CHARS} 字"
        )));
        return Err(e);
    }
    Ok(())
}

/// 驗證附件路徑/URL：僅允許 same-origin 相對路徑（/...）或明確的 http(s) URL。
///
/// 防 `javascript:` / `data:` 等危險 scheme 注入（前端會把此值放入 `<a href>`，
/// React 不會自動過濾 href，因此後端在系統邊界先擋一層 defense-in-depth）。
///
/// 給 `#[derive(Validate)]` 用：`#[validate(custom(function = "validate_attachment_path"))]`
pub fn validate_attachment_path(path: &str) -> Result<(), validator::ValidationError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let is_relative = trimmed.starts_with('/') && !trimmed.starts_with("//");
    let is_http = {
        let lower = trimmed.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    };
    if !is_relative && !is_http {
        let mut e = validator::ValidationError::new("attachment_path_scheme");
        e.message = Some(std::borrow::Cow::Borrowed(
            "附件路徑僅允許相對路徑（/...）或 http(s) URL",
        ));
        return Err(e);
    }
    Ok(())
}
