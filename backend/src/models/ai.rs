use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

// ── DB Entities ──

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct AiApiKey {
    pub id: Uuid,
    pub name: String,
    pub key_hash: String,
    pub key_prefix: String,
    pub created_by: Uuid,
    pub scopes: serde_json::Value,
    pub is_active: bool,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub usage_count: i64,
    pub rate_limit_per_minute: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// 桌面儀表要顯示誰的待處理清單；None = 不顯示待辦
    pub todo_user_id: Option<Uuid>,
}

/// 金鑰清單的一列：多帶待辦對象的姓名
#[derive(Debug, FromRow)]
pub struct AiApiKeyRow {
    #[sqlx(flatten)]
    pub key: AiApiKey,
    pub todo_user_name: Option<String>,
}

// `key_hash` 是 SHA-256(raw_key)，雖非 raw key 但仍屬敏感（掃描 DB 就能
// 試出是哪個 key）。audit log 絕不該出現；其他欄位（name / prefix / scopes）
// 安全可直接寫入。
impl crate::models::audit_diff::AuditRedact for AiApiKey {
    fn redacted_fields() -> &'static [&'static str] {
        &["key_hash"]
    }
}

// ── Request DTOs ──

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateAiApiKeyRequest {
    /// API key 名稱（用途描述）
    pub name: String,
    /// 允許的權限範圍
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
    /// 過期時間（可選）
    pub expires_at: Option<DateTime<Utc>>,
    /// 每分鐘請求上限
    #[serde(default = "default_rate_limit")]
    pub rate_limit_per_minute: i32,
    /// 桌面儀表要顯示誰的待處理清單（可選）
    #[serde(default)]
    pub todo_user_id: Option<Uuid>,
}

fn default_scopes() -> Vec<String> {
    vec!["read".to_string()]
}

fn default_rate_limit() -> i32 {
    60
}

/// AI 自然語言查詢請求
#[derive(Debug, Deserialize, ToSchema)]
pub struct AiQueryRequest {
    /// 查詢的資料領域
    pub domain: AiQueryDomain,
    /// 篩選條件
    #[serde(default)]
    pub filters: serde_json::Value,
    /// 分頁：頁碼
    #[serde(default = "default_page")]
    pub page: i64,
    /// 分頁：每頁筆數
    #[serde(default = "default_per_page")]
    pub per_page: i64,
    /// 排序欄位
    pub sort_by: Option<String>,
    /// 排序方向
    #[serde(default = "default_sort_order")]
    pub sort_order: String,
}

fn default_page() -> i64 {
    1
}
fn default_per_page() -> i64 {
    100
}
fn default_sort_order() -> String {
    "desc".to_string()
}

/// AI 可查詢的資料領域
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AiQueryDomain {
    /// 動物基本資料
    Animals,
    /// 觀察紀錄
    Observations,
    /// 手術紀錄
    Surgeries,
    /// 體重紀錄
    Weights,
    /// 實驗計畫 (AUP)
    Protocols,
    /// 設施 / 欄位
    Facilities,
    /// 庫存
    Stock,
    /// 人資概況
    HrSummary,
}

// ── Response DTOs ──

/// 建立 API key 回應（僅此一次回傳完整金鑰）
#[derive(Debug, Serialize, ToSchema)]
pub struct CreateAiApiKeyResponse {
    pub id: Uuid,
    pub name: String,
    /// 完整 API key（僅此一次顯示，請妥善保存）
    pub api_key: String,
    pub scopes: Vec<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub rate_limit_per_minute: i32,
    pub created_at: DateTime<Utc>,
}

/// API key 清單項目（不含完整金鑰）
#[derive(Debug, Serialize, ToSchema)]
pub struct AiApiKeyInfo {
    pub id: Uuid,
    pub name: String,
    pub key_prefix: String,
    pub scopes: Vec<String>,
    pub is_active: bool,
    pub expires_at: Option<DateTime<Utc>>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub usage_count: i64,
    pub rate_limit_per_minute: i32,
    pub created_at: DateTime<Utc>,
    /// 桌面儀表的待辦對象姓名
    pub todo_user_name: Option<String>,
}

/// AI 查詢回應
#[derive(Debug, Serialize, ToSchema)]
pub struct AiQueryResponse {
    pub domain: AiQueryDomain,
    pub data: serde_json::Value,
    pub total: i64,
    pub page: i64,
    pub per_page: i64,
    pub total_pages: i64,
    /// 系統提供的資料摘要，方便 AI 理解
    pub summary: Option<String>,
}

/// AI 可用端點的 schema 描述
#[derive(Debug, Serialize, ToSchema)]
pub struct AiSchemaResponse {
    pub version: String,
    pub domains: Vec<AiDomainSchema>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AiDomainSchema {
    pub name: String,
    pub description: String,
    pub available_filters: Vec<AiFilterField>,
    pub available_sort_fields: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AiFilterField {
    pub field: String,
    pub field_type: String,
    pub description: String,
    pub example: Option<String>,
}

/// 系統概覽（AI 進入時的第一個端點）
#[derive(Debug, Serialize, ToSchema)]
pub struct AiSystemOverview {
    pub system_name: String,
    pub version: String,
    pub total_animals: i64,
    pub active_animals: i64,
    pub total_protocols: i64,
    pub active_protocols: i64,
    pub total_observations_30d: i64,
    pub total_surgeries_30d: i64,
    pub facilities_count: i64,
    pub generated_at: DateTime<Utc>,
}

// ── 桌面工作儀表 ──

/// 桌面工作儀表（`GET /ai/dashboard`）
#[derive(Debug, Serialize, ToSchema)]
pub struct AiDashboardResponse {
    pub pigs: DashboardPigs,
    /// 進行中案子總數（已核准、未結案，不含飼養計畫）
    pub active_cases: i64,
    /// 每位計劃負責人（SD）一列，沒有案子的員工也列出；未指派 SD 的案子歸在最後一列
    pub staff: Vec<DashboardStaff>,
    /// 待辦對象的待處理清單。key 沒有指定對象，或對象已停用時為 None
    pub todos: Option<DashboardTodos>,
    pub generated_at: DateTime<Utc>,
}

/// 某位使用者的待處理清單，內容與網站右上角的驚嘆號相同
#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardTodos {
    pub user_name: String,
    /// 全部件數；`items` 最多只帶前 50 筆
    pub total: i64,
    pub items: Vec<DashboardTodo>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardTodo {
    pub id: Uuid,
    pub title: String,
    pub entity_type: Option<String>,
    pub entity_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// 在場豬隻。三個分項互斥，相加等於 `total`。
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct DashboardPigs {
    pub total: i64,
    /// 實驗中（不含掛在飼養計畫底下的豬）
    pub in_experiment: i64,
    /// 未實驗：已過隔離期、目前沒有在做試驗（含實驗完成、飼養計畫）
    pub idle: i64,
    /// 隔離期內
    pub quarantine: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardStaff {
    /// None = 未指派 SD
    pub id: Option<Uuid>,
    pub name: String,
    /// 進行中的案子
    pub cases: Vec<DashboardCase>,
    /// 已結案的案子，結案日新的在前
    pub closed_cases: Vec<DashboardClosedCase>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardClosedCase {
    pub id: Uuid,
    pub iacuc_no: Option<String>,
    pub title: String,
    /// 委託單位
    pub sponsor_name: Option<String>,
    /// 計畫主持人；同一單位有多件時用來區分
    pub pi_name: Option<String>,
    pub pigs_used: i64,
    /// 結案日（台灣時間）；沒有結案活動紀錄時為 None
    pub closed_on: Option<NaiveDate>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardCase {
    pub id: Uuid,
    pub iacuc_no: Option<String>,
    pub title: String,
    /// 委託單位
    pub sponsor_name: Option<String>,
    /// 計畫主持人；同一單位有多件時用來區分
    pub pi_name: Option<String>,
    /// 計畫書核准的豬數；0 = 計畫書沒有填數量
    pub pigs_approved: i64,
    /// 已分配到本案的豬數（含已完成與離場）
    pub pigs_used: i64,
    /// 計畫書有填手術內容。沒有的案子不會進入手術與追蹤階段
    pub has_surgery: bool,
    pub stage: DashboardStage,
    pub end_date: Option<NaiveDate>,
    /// 已超過結束日的天數；未逾期為 0
    pub overdue_days: i64,
}

impl DashboardCase {
    pub fn from_row(row: DashboardCaseRow, today: NaiveDate) -> Self {
        Self {
            stage: DashboardStage::infer(&row),
            id: row.id,
            iacuc_no: row.iacuc_no,
            title: row.title,
            sponsor_name: row.sponsor_name,
            pi_name: row.pi_name,
            pigs_approved: row.approved,
            pigs_used: row.used,
            has_surgery: row.has_surgery,
            end_date: row.end_date,
            overdue_days: row.end_date.map_or(0, |d| (today - d).num_days().max(0)),
        }
    }
}

/// 案子階段。由現有紀錄推算，不另存。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DashboardStage {
    /// 目前沒有豬在試驗，且名額還沒用完
    Preparing,
    /// 有豬在試驗，計畫書沒有手術內容
    Running,
    /// 有豬在試驗，還有豬沒有手術紀錄
    Surgery,
    /// 在試驗的豬都已有手術紀錄
    FollowUp,
    /// 名額用完，豬都做完了，等報告與結案
    Reporting,
}

impl DashboardStage {
    pub fn infer(row: &DashboardCaseRow) -> Self {
        if row.active > 0 {
            if !row.has_surgery {
                Self::Running
            } else if row.active > row.active_with_surgery {
                Self::Surgery
            } else {
                Self::FollowUp
            }
        } else if row.used > 0 && row.used >= row.approved {
            Self::Reporting
        } else {
            Self::Preparing
        }
    }
}

/// 儀表用的案子原始列
#[derive(Debug, Default, FromRow)]
pub struct DashboardCaseRow {
    pub id: Uuid,
    pub iacuc_no: Option<String>,
    pub title: String,
    pub sponsor_name: Option<String>,
    pub pi_name: Option<String>,
    pub sd_id: Option<Uuid>,
    pub sd_name: Option<String>,
    pub end_date: Option<NaiveDate>,
    pub approved: i64,
    pub has_surgery: bool,
    pub used: i64,
    pub active: i64,
    pub active_with_surgery: i64,
    pub closed: bool,
    pub closed_on: Option<NaiveDate>,
}

#[cfg(test)]
mod dashboard_stage_tests {
    use super::{DashboardCaseRow, DashboardStage as S};

    fn infer(has_surgery: bool, approved: i64, used: i64, active: i64, operated: i64) -> S {
        S::infer(&DashboardCaseRow {
            has_surgery,
            approved,
            used,
            active,
            active_with_surgery: operated,
            ..Default::default()
        })
    }

    #[test]
    fn infers_stage_from_counts() {
        assert_eq!(infer(true, 6, 0, 0, 0), S::Preparing);
        assert_eq!(infer(true, 6, 3, 3, 1), S::Surgery);
        assert_eq!(infer(true, 6, 3, 3, 3), S::FollowUp);
        assert_eq!(infer(true, 6, 3, 0, 0), S::Preparing, "兩批之間");
        assert_eq!(infer(true, 6, 6, 0, 0), S::Reporting);
        assert_eq!(infer(true, 0, 0, 0, 0), S::Preparing, "計畫書沒填數量");
    }

    #[test]
    fn case_without_surgery_skips_surgery_stages() {
        assert_eq!(infer(false, 6, 0, 0, 0), S::Preparing);
        assert_eq!(infer(false, 6, 3, 3, 0), S::Running);
        assert_eq!(infer(false, 6, 6, 0, 0), S::Reporting);
    }
}
