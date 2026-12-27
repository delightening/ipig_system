use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use sqlx::{FromRow, Type};
use uuid::Uuid;
use validator::Validate;

use crate::models::audit_diff::AuditRedact;

/// 安樂死單據狀態
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[sqlx(type_name = "euthanasia_order_status", rename_all = "snake_case")]
#[serde(rename_all = "snake_case")]
pub enum EuthanasiaOrderStatus {
    PendingPi,        // 等待 PI 回應
    Approved,         // PI 同意執行
    Appealed,         // PI 申請暫緩
    ChairArbitration, // CHAIR 仲裁中
    Executed,         // 已執行
    Cancelled,        // 已取消
}

impl EuthanasiaOrderStatus {
    pub fn display_name(&self) -> &'static str {
        match self {
            EuthanasiaOrderStatus::PendingPi => "等待 PI 回應",
            EuthanasiaOrderStatus::Approved => "PI 同意執行",
            EuthanasiaOrderStatus::Appealed => "申請暫緩中",
            EuthanasiaOrderStatus::ChairArbitration => "CHAIR 仲裁中",
            EuthanasiaOrderStatus::Executed => "已執行",
            EuthanasiaOrderStatus::Cancelled => "已取消",
        }
    }
}

/// 安樂死單據
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct EuthanasiaOrder {
    pub id: Uuid,
    pub animal_id: Uuid,
    pub vet_user_id: Uuid,
    pub pi_user_id: Uuid,
    pub reason: String,
    pub status: EuthanasiaOrderStatus,
    pub deadline_at: DateTime<Utc>,
    pub pi_responded_at: Option<DateTime<Utc>>,
    pub executed_at: Option<DateTime<Utc>>,
    pub executed_by: Option<Uuid>,
    /// 執行時在場的第二位合格人員（AD-04-03 §6.4.1）；只有執行相關的查詢會帶出
    #[sqlx(default)]
    pub witness_user_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// R30-A：optimistic lock 版本號（migration 040）
    pub version: i32,
}

impl AuditRedact for EuthanasiaOrder {}

/// 安樂死暫緩申請
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct EuthanasiaAppeal {
    pub id: Uuid,
    pub order_id: Uuid,
    pub pi_user_id: Uuid,
    pub reason: String,
    pub attachment_path: Option<String>,
    pub chair_user_id: Option<Uuid>,
    pub chair_decision: Option<String>,
    pub chair_decided_at: Option<DateTime<Utc>>,
    pub chair_deadline_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// R30-A：optimistic lock 版本號（migration 040）
    pub version: i32,
    /// 非 NULL = `pi_user_id` 是依此筆 `protocol_pi_delegates` 授權**代為**申請暫緩的
    /// 代理人，而非計畫的 PI 本人（migration 010）。
    ///
    /// ⚠️ 這一欄不是裝飾：`lock_order_for_pi` 接受代理人之後，`pi_user_id` 已不再
    /// 保證等於計畫 PI，而暫緩申請又不建立簽章、借不到
    /// `electronic_signatures.delegation_id` 那條證據鏈。少了本欄，事後就只能靠
    /// 時間窗回推「當時他是不是代理人」——授權可撤銷可重發，那種回推不是可靠證據。
    pub delegation_id: Option<Uuid>,
}

impl AuditRedact for EuthanasiaAppeal {}

/// 審查委員決議
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct ReviewerDecision {
    pub id: Uuid,
    pub protocol_version_id: Uuid,
    pub reviewer_id: Uuid,
    pub decision: String,
    pub comment: Option<String>,
    pub decided_at: DateTime<Utc>,
}

/// 全員會議請求
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct MeetingRequest {
    pub id: Uuid,
    pub protocol_id: Uuid,
    pub requested_by: Uuid,
    pub reason: String,
    pub status: String,
    pub meeting_date: Option<DateTime<Utc>>,
    pub chair_decision: Option<String>,
    pub created_at: DateTime<Utc>,
}

// ============================================
// Request/Response DTOs
// ============================================

/// 建立安樂死單據請求
#[derive(Debug, Serialize, Deserialize, Validate)]
pub struct CreateEuthanasiaOrderRequest {
    pub animal_id: Uuid,
    #[validate(length(min = 1, max = 2_000, message = "Reason must be 1-2000 characters"))]
    pub reason: String,
}

/// 安樂死暫緩申請請求
///
/// R30-A：`version` 用於 optimistic lock 防 lost update（PI 同時開兩個 tab 點 appeal）。
#[derive(Debug, Deserialize, Validate)]
pub struct CreateEuthanasiaAppealRequest {
    #[validate(length(min = 1, max = 2_000, message = "Reason must be 1-2000 characters"))]
    pub reason: String,
    #[validate(custom(function = "crate::utils::validation::validate_attachment_path"))]
    pub attachment_path: Option<String>,
    /// 樂觀鎖版本號（從 GET /orders/{id} 取得；缺少則服務端跳過版本檢查）
    pub version: Option<i32>,
}

/// 開單獸醫撤回安樂死單請求
///
/// 理由必填：撤回會讓一張已通知 PI 的單據失效，稽核上必須說得出為什麼。
#[derive(Debug, Deserialize, Validate)]
pub struct WithdrawEuthanasiaOrderRequest {
    #[validate(length(min = 1, max = 2_000, message = "Reason must be 1-2000 characters"))]
    pub reason: String,
    /// 樂觀鎖版本號
    pub version: Option<i32>,
}

/// PI 同意執行安樂死請求（R30-A 新增 — 攜帶簽章與 version）
///
/// 簽章為強制：PI 批准是 21 CFR §11 非否認性節點，必須密碼或手寫驗證身分。
#[derive(Debug, Deserialize, Validate)]
pub struct PiApproveEuthanasiaRequest {
    /// 密碼（密碼驗證模式用）
    pub password: Option<String>,
    /// 手寫簽名 SVG（手寫簽名模式用）
    pub handwriting_svg: Option<String>,
    /// 手寫簽名筆跡點資料
    pub stroke_data: Option<JsonValue>,
    /// 樂觀鎖版本號
    pub version: Option<i32>,
}

/// CHAIR 仲裁決定合法值（21 CFR §11 終決，fail-closed 白名單）。
///
/// service 層 `chair_decide` 與下方 [`validate_chair_decision`] 共用，避免魔術字串散落
/// 與「非法 decision 字串 fall-through 到核准執行安樂死」（Critical / #262 fail-open）。
pub const DECISION_APPROVE_APPEAL: &str = "approve_appeal";
pub const DECISION_REJECT_APPEAL: &str = "reject_appeal";

/// 驗證 CHAIR 仲裁決定：僅允許白名單兩值。
///
/// 給 `#[derive(Validate)]` 用：`#[validate(custom(function = "validate_chair_decision"))]`。
pub fn validate_chair_decision(value: &str) -> Result<(), validator::ValidationError> {
    if value == DECISION_APPROVE_APPEAL || value == DECISION_REJECT_APPEAL {
        return Ok(());
    }
    let mut e = validator::ValidationError::new("chair_decision_invalid");
    e.message = Some(std::borrow::Cow::Borrowed(
        "仲裁決定僅允許 approve_appeal 或 reject_appeal",
    ));
    Err(e)
}

/// CHAIR 裁決請求
///
/// R30-A：仲裁終決必須簽章 + 攜帶 version。
#[derive(Debug, Deserialize, Validate)]
pub struct ChairDecisionRequest {
    #[validate(custom(function = "validate_chair_decision"))]
    pub decision: String, // 'approve_appeal' or 'reject_appeal'
    pub comment: Option<String>,
    /// 密碼（密碼驗證模式用）
    pub password: Option<String>,
    /// 手寫簽名 SVG（手寫簽名模式用）
    pub handwriting_svg: Option<String>,
    /// 手寫簽名筆跡點資料
    pub stroke_data: Option<JsonValue>,
    /// 樂觀鎖版本號（appeal.version）
    pub version: Option<i32>,
}

/// 執行安樂死請求（R30-A 新增 — 攜帶簽章與 version）
///
/// 簽章為強制：執行是不可逆操作。
#[derive(Debug, Deserialize, Validate)]
pub struct ExecuteEuthanasiaRequest {
    /// 在場的第二位合格人員（AD-04-03 §6.4.1 至少兩人），必填且不得為執行者本人
    pub witness_user_id: Option<Uuid>,
    /// 密碼（密碼驗證模式用）
    pub password: Option<String>,
    /// 手寫簽名 SVG（手寫簽名模式用）
    pub handwriting_svg: Option<String>,
    /// 手寫簽名筆跡點資料
    pub stroke_data: Option<JsonValue>,
    /// 樂觀鎖版本號
    pub version: Option<i32>,
}

/// 審查委員決議請求
#[derive(Debug, Deserialize, Validate)]
pub struct CreateReviewerDecisionRequest {
    pub protocol_version_id: Uuid,
    #[validate(length(min = 1, max = 100, message = "Decision must be 1-100 characters"))]
    pub decision: String, // 'approve', 'revision_required', 'reject'
    pub comment: Option<String>,
}

/// 全員會議請求
#[derive(Debug, Deserialize, Validate)]
pub struct CreateMeetingRequest {
    pub protocol_id: Uuid,
    #[validate(length(min = 1, max = 2_000, message = "Reason must be 1-2000 characters"))]
    pub reason: String,
}

/// 安樂死單據回應（含關聯資訊）
#[derive(Debug, Serialize, FromRow)]
pub struct EuthanasiaOrderResponse {
    pub id: Uuid,
    pub animal_id: Uuid,
    pub vet_user_id: Uuid,
    pub pi_user_id: Uuid,
    pub reason: String,
    pub status: EuthanasiaOrderStatus,
    pub deadline_at: DateTime<Utc>,
    pub pi_responded_at: Option<DateTime<Utc>>,
    pub executed_at: Option<DateTime<Utc>>,
    pub executed_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
    // 關聯資訊
    #[sqlx(default)]
    pub animal_ear_tag: Option<String>,
    #[sqlx(default)]
    pub animal_iacuc_no: Option<String>,
    #[sqlx(default)]
    pub vet_name: Option<String>,
    #[sqlx(default)]
    pub pi_name: Option<String>,
    #[sqlx(default)]
    pub executed_by_name: Option<String>,
    /// 執行時在場的第二位合格人員
    #[sqlx(default)]
    pub witness_name: Option<String>,
}

/// 可執行安樂死的人員（執行時選第二位在場人員用）
#[derive(Debug, Serialize, FromRow)]
pub struct EuthanasiaExecutor {
    pub id: Uuid,
    pub display_name: String,
}

/// 安樂死暫緩回應（含關聯資訊）
#[derive(Debug, Serialize, FromRow)]
pub struct EuthanasiaAppealResponse {
    pub id: Uuid,
    pub order_id: Uuid,
    pub pi_user_id: Uuid,
    pub reason: String,
    pub attachment_path: Option<String>,
    pub chair_user_id: Option<Uuid>,
    pub chair_decision: Option<String>,
    pub chair_decided_at: Option<DateTime<Utc>>,
    pub chair_deadline_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i32,
    #[sqlx(default)]
    pub pi_name: Option<String>,
    #[sqlx(default)]
    pub chair_name: Option<String>,
}

/// 「依動物查安樂死單」回應裡的暫緩申請摘要（每張單最新一筆）。
#[derive(Debug, Clone, Serialize)]
pub struct EuthanasiaAppealSummary {
    pub id: Uuid,
    pub reason: String,
    /// `None` = 申請暫緩當下找不到主席、尚無指定裁決者（見 `pi_appeal`）。
    pub chair_user_id: Option<Uuid>,
    pub chair_name: Option<String>,
    pub chair_decision: Option<String>,
    pub chair_decided_at: Option<DateTime<Utc>>,
    pub chair_deadline_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// 樂觀鎖版本號，裁決時原樣帶回
    pub version: i32,
}

/// 目前使用者對一張安樂死單可做的動作。
///
/// 由後端算好再給前端：PI 代理人、仲裁權、執行權的判準都在後端，前端照抄一份
/// 必然會漂移。旗標只決定按鈕顯不顯示，實際授權仍由各寫入端點自己把關。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct EuthanasiaOrderActions {
    /// PI（或生效中的 PI 代理人）可同意執行／申請暫緩
    pub can_respond: bool,
    /// 可裁決暫緩申請
    pub can_decide: bool,
    /// 可執行安樂死
    pub can_execute: bool,
    /// 開單獸醫可撤回（PI 尚未回應前）
    pub can_withdraw: bool,
}

/// 「依動物查安樂死單」的單筆回應：單據 + 最新一筆暫緩申請 + 可做的動作。
#[derive(Debug, Serialize)]
pub struct EuthanasiaOrderDetail {
    #[serde(flatten)]
    pub order: EuthanasiaOrderResponse,
    pub appeal: Option<EuthanasiaAppealSummary>,
    pub actions: EuthanasiaOrderActions,
}

/// 審查委員決議回應
#[derive(Debug, Serialize, FromRow)]
pub struct ReviewerDecisionResponse {
    pub id: Uuid,
    pub protocol_version_id: Uuid,
    pub reviewer_id: Uuid,
    pub decision: String,
    pub comment: Option<String>,
    pub decided_at: DateTime<Utc>,
    #[sqlx(default)]
    pub reviewer_name: Option<String>,
    #[sqlx(default)]
    pub reviewer_email: Option<String>,
}

/// 全員會議請求回應
#[derive(Debug, Serialize, FromRow)]
pub struct MeetingRequestResponse {
    pub id: Uuid,
    pub protocol_id: Uuid,
    pub requested_by: Uuid,
    pub reason: String,
    pub status: String,
    pub meeting_date: Option<DateTime<Utc>>,
    pub chair_decision: Option<String>,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    pub requester_name: Option<String>,
    #[sqlx(default)]
    pub protocol_no: Option<String>,
    #[sqlx(default)]
    pub protocol_title: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(decision: &str) -> ChairDecisionRequest {
        ChairDecisionRequest {
            decision: decision.to_string(),
            comment: None,
            password: None,
            handwriting_svg: None,
            stroke_data: None,
            version: None,
        }
    }

    #[test]
    fn chair_decision_whitelist_accepts_valid() {
        assert!(req(DECISION_APPROVE_APPEAL).validate().is_ok());
        assert!(req(DECISION_REJECT_APPEAL).validate().is_ok());
    }

    #[test]
    fn chair_decision_whitelist_rejects_invalid() {
        // #262 fail-open regression：非白名單字串（typo / 空字串 / garbage）必須被拒，
        // 不可 fall-through 到「核准執行安樂死」。
        for bad in [
            "",
            "reject_apeal",
            "approve",
            "APPROVE_APPEAL",
            "garbage",
            " approve_appeal",
        ] {
            assert!(
                req(bad).validate().is_err(),
                "非法仲裁決定 {bad:?} 應被拒絕"
            );
        }
    }
}
