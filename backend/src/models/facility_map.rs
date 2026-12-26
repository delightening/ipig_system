//! 場區 3D 圖的內部標記

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;
use utoipa::ToSchema;
use uuid::Uuid;

/// 標記內容。各陣列的元素格式由 3D 網站定義，後端只保管，不解讀。
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FacilityMapData {
    /// 電箱與管轄範圍
    pub electrical: Vec<serde_json::Value>,
    /// 器材
    pub equipment: Vec<serde_json::Value>,
    /// 監視器
    pub cameras: Vec<serde_json::Value>,
    /// 倉儲區與系統倉庫的對應
    pub storage: Vec<serde_json::Value>,
}

#[derive(Debug, FromRow)]
pub struct FacilityMapVersion {
    pub id: Uuid,
    pub data: sqlx::types::Json<FacilityMapData>,
    pub created_at: DateTime<Utc>,
}

/// 現用的場區圖標記；尚未上傳過時 `updated_at` 為 null、各陣列為空。
#[derive(Debug, Serialize, ToSchema)]
pub struct FacilityMapResponse {
    pub data: FacilityMapData,
    pub updated_at: Option<DateTime<Utc>>,
    /// 目前使用者能否讀取倉儲庫存（`/facility-map/storage`）
    pub can_view_storage: bool,
}

/// 儲位上的一筆庫存
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct FacilityMapStorageItem {
    pub warehouse_code: String,
    pub warehouse_name: String,
    pub location_code: String,
    pub location_name: Option<String>,
    pub product_name: String,
    pub product_spec: Option<String>,
    pub on_hand_qty: Decimal,
    pub base_uom: String,
    pub batch_no: Option<String>,
    pub expiry_date: Option<NaiveDate>,
}
