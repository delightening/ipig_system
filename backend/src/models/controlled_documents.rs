// 受控文件（含 SOP）— 版次、發行與簽閱

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use uuid::Uuid;
use validator::Validate;

use crate::models::audit_diff::AuditRedact;

impl AuditRedact for ControlledDocument {}
impl AuditRedact for DocumentRevision {}
impl AuditRedact for DocumentAcknowledgment {}

#[derive(Debug, Serialize, FromRow)]
pub struct ControlledDocument {
    pub id: Uuid,
    pub doc_number: String,
    pub title: String,
    pub doc_type: String,
    pub category: Option<String>,
    pub description: Option<String>,
    /// 編輯中的版次序號；`version_label` 是同一版次的文字（例如 B）。
    pub current_version: i32,
    pub version_label: Option<String>,
    /// 同仁目前應閱讀的版次；從未核准過時為 `None`。
    pub released_version: Option<i32>,
    pub status: String,
    pub effective_date: Option<NaiveDate>,
    pub review_due_date: Option<NaiveDate>,
    pub owner_id: Option<Uuid>,
    pub approved_by: Option<Uuid>,
    pub approved_at: Option<DateTime<Utc>>,
    pub obsoleted_at: Option<DateTime<Utc>>,
    pub retention_years: Option<i32>,
    pub file_path: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct ControlledDocumentWithOwner {
    pub id: Uuid,
    pub doc_number: String,
    pub title: String,
    pub doc_type: String,
    pub category: Option<String>,
    pub description: Option<String>,
    pub current_version: i32,
    pub version_label: Option<String>,
    pub released_version: Option<i32>,
    pub released_version_label: Option<String>,
    pub has_file: bool,
    /// 已簽閱「目前發行版次」的人數。
    pub ack_count: i64,
    pub status: String,
    pub effective_date: Option<NaiveDate>,
    pub review_due_date: Option<NaiveDate>,
    pub owner_id: Option<Uuid>,
    pub owner_name: Option<String>,
    pub approved_by: Option<Uuid>,
    pub approved_at: Option<DateTime<Utc>>,
    pub retention_years: Option<i32>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 同仁看到的文件：只有目前發行版次的內容，不含編輯中的版次。
#[derive(Debug, Serialize, FromRow)]
pub struct ReleasedDocument {
    pub id: Uuid,
    pub doc_number: String,
    pub title: String,
    pub doc_type: String,
    pub category: Option<String>,
    pub version: i32,
    pub version_label: Option<String>,
    pub change_summary: String,
    pub approved_at: Option<DateTime<Utc>>,
    pub has_file: bool,
    pub my_acknowledged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct CreateControlledDocumentRequest {
    /// 文件管理人編定的編號（例如 AD-02-01-00）；留空則自動編號。
    #[validate(length(max = 50))]
    pub doc_number: Option<String>,
    #[validate(length(min = 1, max = 300))]
    pub title: String,
    #[validate(length(min = 1, max = 50))]
    pub doc_type: String,
    #[validate(length(max = 20))]
    pub version_label: Option<String>,
    #[validate(length(max = 100))]
    pub category: Option<String>,
    pub description: Option<String>,
    pub effective_date: Option<NaiveDate>,
    pub review_due_date: Option<NaiveDate>,
    pub retention_years: Option<i32>,
}

#[derive(Debug, Default, Deserialize, Validate)]
pub struct UpdateControlledDocumentRequest {
    #[validate(length(min = 1, max = 300))]
    pub title: Option<String>,
    #[validate(length(max = 100))]
    pub category: Option<String>,
    pub description: Option<String>,
    pub status: Option<String>,
    pub effective_date: Option<NaiveDate>,
    pub review_due_date: Option<NaiveDate>,
    pub retention_years: Option<i32>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DocumentRevision {
    pub id: Uuid,
    pub document_id: Uuid,
    pub version: i32,
    pub version_label: Option<String>,
    pub change_summary: String,
    pub revised_by: Option<Uuid>,
    pub reviewed_by: Option<Uuid>,
    pub approved_by: Option<Uuid>,
    pub approved_at: Option<DateTime<Utc>>,
    pub file_path: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Validate)]
pub struct CreateRevisionRequest {
    #[validate(length(min = 1))]
    pub change_summary: String,
    /// 留空時，英文字母版次自動取下一個（A 之後是 B，Z 之後是 AA）。
    #[validate(length(max = 20))]
    pub version_label: Option<String>,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DocumentAcknowledgment {
    pub id: Uuid,
    pub document_id: Uuid,
    pub user_id: Uuid,
    pub acknowledged_at: DateTime<Utc>,
    pub version_acknowledged: i32,
}

#[derive(Debug, Serialize, FromRow)]
pub struct DocumentAcknowledgmentWithUser {
    pub user_id: Uuid,
    pub user_name: String,
    pub version_acknowledged: i32,
    pub acknowledged_at: DateTime<Utc>,
}

#[derive(Debug, Deserialize, Default)]
pub struct ControlledDocumentQuery {
    pub page: Option<i64>,
    pub page_size: Option<i64>,
    pub doc_type: Option<String>,
    pub status: Option<String>,
    pub category: Option<String>,
}
