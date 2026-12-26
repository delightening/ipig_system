//! 場區 3D 圖的內部標記：保管上傳的版本，並提供倉儲區的即時庫存。

use serde::Serialize;
use sqlx::{types::Json, PgPool};

use crate::{
    middleware::ActorContext,
    models::{
        audit_diff::{AuditRedact, DataDiff},
        FacilityMapData, FacilityMapStorageItem, FacilityMapVersion,
    },
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

/// 單一圖層的標記數上限；目前全場約六十個，留足餘裕並避免誤傳大檔。
const MAX_MARKERS_PER_LAYER: usize = 2000;

/// 稽核只記各圖層數量。座標屬場內安全資訊，完整內容保留在版本表。
#[derive(Serialize)]
struct FacilityMapCounts {
    electrical: usize,
    equipment: usize,
    cameras: usize,
    storage: usize,
}

impl AuditRedact for FacilityMapCounts {}

impl From<&FacilityMapData> for FacilityMapCounts {
    fn from(data: &FacilityMapData) -> Self {
        Self {
            electrical: data.electrical.len(),
            equipment: data.equipment.len(),
            cameras: data.cameras.len(),
            storage: data.storage.len(),
        }
    }
}

pub struct FacilityMapService;

impl FacilityMapService {
    /// 現用版本；尚未上傳過時回 `None`。
    pub async fn current(pool: &PgPool) -> Result<Option<FacilityMapVersion>> {
        let version = sqlx::query_as::<_, FacilityMapVersion>(
            "SELECT id, data, created_at FROM facility_map_versions ORDER BY created_at DESC LIMIT 1",
        )
        .fetch_optional(pool)
        .await?;
        Ok(version)
    }

    /// 上傳新版本，立即成為現用版本。
    pub async fn publish(
        pool: &PgPool,
        actor: &ActorContext,
        data: FacilityMapData,
    ) -> Result<FacilityMapVersion> {
        let user = actor.require_user()?;
        let layers = [
            &data.electrical,
            &data.equipment,
            &data.cameras,
            &data.storage,
        ];
        if layers.iter().any(|l| l.len() > MAX_MARKERS_PER_LAYER) {
            return Err(AppError::Validation(format!(
                "每一類標記最多 {MAX_MARKERS_PER_LAYER} 個"
            )));
        }
        if layers.iter().all(|l| l.is_empty()) {
            return Err(AppError::Validation("檔案裡沒有任何標記".to_string()));
        }

        let previous = Self::current(pool).await?;
        let mut tx = pool.begin().await?;
        let version = sqlx::query_as::<_, FacilityMapVersion>(
            "INSERT INTO facility_map_versions (data, created_by) VALUES ($1, $2) \
             RETURNING id, data, created_at",
        )
        .bind(Json(&data))
        .bind(user.id)
        .fetch_one(&mut *tx)
        .await?;

        let before = previous
            .as_ref()
            .map(|v| FacilityMapCounts::from(&v.data.0));
        let after = FacilityMapCounts::from(&data);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "FACILITY",
                event_type: "FACILITY_MAP_PUBLISH",
                entity: Some(AuditEntity::new("facility_map", version.id, "場區圖標記")),
                data_diff: Some(DataDiff::compute(before.as_ref(), Some(&after))),
                request_context: None,
            },
        )
        .await?;
        tx.commit().await?;
        Ok(version)
    }

    /// 啟用中倉庫各儲位的庫存。尚未上架到儲位的庫存不在其中。
    pub async fn storage_items(pool: &PgPool) -> Result<Vec<FacilityMapStorageItem>> {
        let items = sqlx::query_as::<_, FacilityMapStorageItem>(
            r#"
            SELECT w.code AS warehouse_code,
                   w.name AS warehouse_name,
                   sl.code AS location_code,
                   sl.name AS location_name,
                   p.name AS product_name,
                   p.spec AS product_spec,
                   sli.on_hand_qty,
                   p.base_uom,
                   sli.batch_no,
                   sli.expiry_date
              FROM storage_location_inventory sli
              JOIN storage_locations sl ON sl.id = sli.storage_location_id
              JOIN warehouses w ON w.id = sl.warehouse_id
              JOIN products p ON p.id = sli.product_id
             WHERE w.is_active AND sl.is_active AND sli.on_hand_qty > 0
             ORDER BY w.code, sl.row_index, sl.col_index, sl.code, p.name, sli.expiry_date
            "#,
        )
        .fetch_all(pool)
        .await?;
        Ok(items)
    }
}
