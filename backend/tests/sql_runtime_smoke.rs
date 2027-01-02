//! 執行時才組出來的 SQL 沒辦法先取出來檢查（見 `sql_prepare_guard.rs`），所以在空白資料庫上實跑：
//! 每支查詢跑兩次，一次不帶條件、一次帶齊所有條件，任何一段拼錯都會由 PostgreSQL 回錯。
//!
//! `ran` 的名稱是「檔案::函式」，`sql_prepare_guard` 依此把該函式的 SQL 算成已驗證。
//! 限制：資料庫沒有資料，所以只證明 SQL 正確，沒有檢查查詢結果與 Rust 型別的對應。

use std::fmt::Debug;

use erp_backend::middleware::CurrentUser;
use erp_backend::models::*;
use erp_backend::repositories::{accounting, ai::AiRepository, pen::PenRepository, product};
use erp_backend::services::report::{BloodTestAnalysisQuery, ReportQuery, ReportService};
use erp_backend::services::*;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use uuid::Uuid;

#[path = "common/test_db.rs"]
mod test_db;

/// 一份沒有條件、一份所有條件都有。
fn both<T: DeserializeOwned>(all: Value) -> [T; 2] {
    [json!({}), all].map(|v| serde_json::from_value(v).expect("query"))
}

#[derive(Default)]
struct Ran(Vec<String>);

impl Ran {
    /// 查無資料、無權限不算錯；只抓資料庫錯誤。
    fn ran<T, E: Debug>(&mut self, names: &[&str], result: Result<T, E>) {
        if let Err(e) = result {
            let text = format!("{e:?}");
            if text.contains("Database") || text.contains("Sqlx") {
                self.0.push(format!("{names:?}: {text}"));
            }
        }
    }
}

fn viewer(id: Uuid) -> CurrentUser {
    CurrentUser {
        id,
        email: "smoke@example.com".into(),
        roles: vec![],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    }
}

#[tokio::test]
async fn every_runtime_built_query_is_accepted_by_postgres() {
    let pool = test_db::connect_disposable(5).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("migrate");
    let id = Uuid::new_v4();
    let scope = [id];
    let user = viewer(id);
    let (day, kw) = ("2026-01-31", "x");
    let mut r = Ran::default();

    let report = json!({
        "warehouse_id": id, "product_id": id, "partner_id": id, "category_id": id,
        "protocol_id": id, "date_from": day, "date_to": day, "iacuc_no": kw,
        "lab_name": kw, "customer_category": "internal",
    });
    for q in &both::<ReportQuery>(report) {
        r.ran(
            &["services/report.rs::stock_on_hand"],
            ReportService::stock_on_hand(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::stock_ledger"],
            ReportService::stock_ledger(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::purchase_lines"],
            ReportService::purchase_lines(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::sales_lines"],
            ReportService::sales_lines(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::protocol_consumption"],
            ReportService::protocol_consumption(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::blood_test_cost"],
            ReportService::blood_test_cost(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::purchase_sales_monthly"],
            ReportService::purchase_sales_monthly(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::purchase_sales_by_partner"],
            ReportService::purchase_sales_by_partner(&pool, q).await,
        );
        r.ran(
            &["services/report.rs::purchase_sales_by_category"],
            ReportService::purchase_sales_by_category(&pool, q).await,
        );
    }
    let date = day.parse().expect("date");
    r.ran(
        &["services/report.rs::sales_summary"],
        ReportService::sales_summary(&pool, date, date).await,
    );
    for (q, scope) in both::<BloodTestAnalysisQuery>(json!({
        "iacuc_no": kw, "animal_id": id, "item_name": kw, "date_from": day, "date_to": day,
    }))
    .iter()
    .zip([None, Some(&scope[..])])
    {
        r.ran(
            &["services/report.rs::blood_test_analysis"],
            ReportService::blood_test_analysis(&pool, q, scope).await,
        );
    }

    for dates in [None, Some(date)] {
        r.ran(
            &["repositories/accounting.rs::list_journal_entries"],
            accounting::list_journal_entries(&pool, dates, dates, 10).await,
        );
        r.ran(
            &["repositories/accounting.rs::list_profit_loss_rows"],
            accounting::list_profit_loss_rows(&pool, dates, dates).await,
        );
    }
    let mut tx = pool.begin().await.expect("tx");
    r.ran(
        &["repositories/accounting.rs::find_avg_cost_by_product"],
        accounting::find_avg_cost_by_product(&mut tx, id).await,
    );
    r.ran(
        &["repositories/pen.rs::find_active_pens_by_canonical_code"],
        PenRepository::find_active_pens_by_canonical_code(&mut tx, "A01").await,
    );
    drop(tx);

    for filters in [json!({}), json!({"status": "in_experiment", "keyword": kw})] {
        for sort in [
            None,
            Some("ear_tag"),
            Some("created_at"),
            Some("entry_date"),
            Some("status"),
        ] {
            for order in ["asc", "desc"] {
                r.ran(
                    &["repositories/ai.rs::query_animals"],
                    AiRepository::query_animals(&pool, &filters, 1, 10, sort, order).await,
                );
            }
        }
        r.ran(
            &["repositories/ai.rs::query_protocols"],
            AiRepository::query_protocols(&pool, &filters, 1, 10).await,
        );
    }

    for q in &both::<ProductQuery>(json!({
        "keyword": kw, "category_id": id, "category_code": kw, "subcategory_code": kw,
        "status": "active", "is_active": true,
    })) {
        r.ran(
            &["repositories/product.rs::list_products"],
            product::list_products(&pool, q).await,
        );
    }

    for scope in [None, Some(&scope[..])] {
        r.ran(
            &[
                "services/animal/core/query.rs::stats",
                "services/animal/core/query.rs::pen_counts_by_building",
            ],
            AnimalService::stats(&pool, scope).await,
        );
        for sort in [None, Some("latest_weight"), Some("ear_tag")] {
            for q in &both::<AnimalQuery>(json!({
                "status": "in_experiment", "breed": "minipig", "gender": "male", "iacuc_no": kw,
                "pen_location": "A-01", "keyword": kw, "is_on_medication": true, "page": 1,
                "per_page": 10, "sort_by": sort, "sort_order": "asc",
            })) {
                r.ran(
                    &["services/animal/core/query.rs::list"],
                    AnimalService::list(&pool, q, scope).await,
                );
            }
        }
        for q in &both::<AvailablePigQuery>(json!({
            "sex": "male", "age_months_min": 1, "age_months_max": 9, "weight_min": "1",
            "weight_max": "9", "include_breeding": true, "page": 1, "per_page": 10,
        })) {
            r.ran(
                &["services/animal/core/query.rs::list_available_pigs"],
                AnimalService::list_available_pigs(&pool, q, scope).await,
            );
        }
    }

    let documents = json!({
        "doc_type": "PO", "status": "draft", "warehouse_id": id, "partner_id": id,
        "date_from": day, "date_to": day, "keyword": kw, "iacuc_no": kw, "product_id": id,
    });
    let many_types = json!({"doc_types": "PO,GRN"});
    for (q, owner) in both::<DocumentQuery>(documents)
        .iter()
        .chain(&both(many_types))
        .zip([None, Some(id), None, Some(id)])
    {
        r.ran(
            &["services/document/crud.rs::list"],
            DocumentService::list(&pool, q, owner).await,
        );
    }

    for q in &both::<MaintenanceQuery>(json!({
        "equipment_id": id, "maintenance_type": "repair", "status": "pending",
        "sort_by": "equipment_name", "sort_order": "asc", "page": 1, "per_page": 10,
    })) {
        r.ran(
            &["services/equipment/maintenance.rs::list_maintenance_records"],
            EquipmentService::list_maintenance_records(&pool, q, &user).await,
        );
    }

    let notifications = NotificationService::new(pool.clone());
    for entry in ["bell", "todo"] {
        for q in &both::<NotificationQuery>(json!({
            "is_read": false, "notification_type": "low_stock", "entry": entry,
        })) {
            r.ran(
                &["services/notification/crud.rs::list_notifications"],
                notifications.list_notifications(id, q, 1, 10).await,
            );
        }
    }

    for q in &both::<PartnerQuery>(json!({
        "partner_type": "supplier", "keyword": kw, "is_active": true, "page": 1, "per_page": 10,
    })) {
        r.ran(
            &["services/partner.rs::list"],
            PartnerService::list(&pool, q).await,
        );
    }
    for (kind, category) in [
        (PartnerType::Customer, None),
        (PartnerType::Supplier, Some(SupplierCategory::Drug)),
    ] {
        r.ran(
            &["services/partner.rs::generate_code_tx"],
            PartnerService::generate_code(&pool, kind, category).await,
        );
    }

    for status in ["APPROVED", "DELETED"] {
        for q in &both::<ProtocolQuery>(json!({
            "status": status, "pi_user_id": id, "keyword": kw, "start_date": day,
            "end_date": day, "assignable": true, "sd_only": true,
        })) {
            r.ran(
                &["services/protocol/core.rs::list"],
                ProtocolService::list(&pool, q, id, false, false, &user).await,
            );
            r.ran(
                &["services/protocol/my_protocols.rs::get_my_protocols"],
                ProtocolService::get_my_protocols(&pool, id, q, q.sd_only, &user).await,
            );
        }
    }
    r.ran(
        &["services/protocol/core.rs::get_by_id"],
        ProtocolService::get_by_id(&pool, id).await,
    );

    for table in [
        "animal_observations",
        "animal_surgeries",
        "animal_sacrifices",
    ] {
        r.ran(
            &["services/signature/access.rs::check_animal_record_access_uuid"],
            SignatureService::check_animal_record_access_uuid(&pool, table, id, &user).await,
        );
    }
    for kind in [
        "sacrifice",
        "observation",
        "surgery",
        "blood_test",
        "care_medication",
    ] {
        r.ran(
            &["services/signature/mod.rs::lock_record_uuid"],
            SignatureService::lock_record_uuid(&pool, kind, id, id).await,
        );
        r.ran(
            &["services/signature/mod.rs::is_locked_uuid"],
            SignatureService::is_locked_uuid(&pool, kind, id).await,
        );
        let mut tx = pool.begin().await.expect("tx");
        r.ran(
            &["services/signature/mod.rs::ensure_not_locked_uuid_tx"],
            SignatureService::ensure_not_locked_uuid_tx(&mut tx, kind, id).await,
        );
    }

    // 庫存：不同條件走不同查詢，逐一進到各分支
    let base = json!({"product_id": id, "keyword": kw, "batch_no": kw});
    for extra in [
        json!({"storage_location_id": id}),
        json!({"warehouse_id": id}),
        json!({}),
        json!({"expiry_within_days": 30, "warehouse_id": id, "storage_location_id": id}),
    ] {
        for base in [
            json!({}),
            base.clone(),
            json!({"keyword": kw, "batch_no": kw}),
        ] {
            let mut q = base;
            q.as_object_mut()
                .expect("object")
                .extend(extra.as_object().expect("object").clone());
            let q: InventoryQuery = serde_json::from_value(q).expect("query");
            r.ran(
                &[
                    "services/stock/inventory.rs::get_on_hand_by_location",
                    "services/stock/inventory.rs::get_on_hand_by_warehouse",
                    "services/stock/inventory.rs::get_on_hand_all_warehouses",
                    "services/stock/inventory.rs::get_on_hand_expiry",
                ],
                StockService::get_on_hand(&pool, &q).await,
            );
            r.ran(
                &["services/stock/inventory.rs::get_unassigned_inventory"],
                StockService::get_unassigned_inventory(&pool, &q).await,
            );
        }
    }
    for q in &both::<StockLedgerQuery>(json!({
        "warehouse_id": id, "product_id": id, "date_from": day, "date_to": day,
        "doc_type": "GRN", "batch_no": kw, "limit": 10, "offset": 0,
    })) {
        r.ran(
            &["services/stock/ledger.rs::get_ledger"],
            StockService::get_ledger(&pool, q).await,
        );
    }

    for q in &both::<StorageLocationQuery>(json!({
        "warehouse_id": id, "location_type": "shelf", "is_active": true, "keyword": kw,
    })) {
        r.ran(
            &["services/storage_location.rs::list"],
            StorageLocationService::list(&pool, q).await,
        );
    }
    let drugs = TreatmentDrugService::new(pool.clone());
    for q in both::<TreatmentDrugQuery>(json!({"keyword": kw, "category": kw, "is_active": true})) {
        r.ran(&["services/treatment_drug.rs::list"], drugs.list(q).await);
    }
    for (category, exclude) in [(None, None), (Some(kw.to_string()), Some(id))] {
        r.ran(
            &["services/treatment_drug.rs::find_active_by_business_key"],
            drugs
                .find_active_by_business_key(kw, category.as_ref(), exclude)
                .await,
        );
    }
    let page = PaginationParams {
        page: Some(1),
        per_page: Some(10),
    };
    for (keyword, inactive) in [(None, false), (Some(kw), true)] {
        r.ran(
            &["services/user.rs::list"],
            UserService::list(&pool, keyword, inactive, &page).await,
        );
    }
    for q in &both::<WarehouseQuery>(
        json!({"keyword": kw, "is_active": true, "page": 1, "per_page": 10}),
    ) {
        r.ran(
            &["services/warehouse.rs::list"],
            WarehouseService::list(&pool, q).await,
        );
    }

    assert!(
        r.0.is_empty(),
        "{} 條查詢被資料庫退回：\n{}",
        r.0.len(),
        r.0.join("\n")
    );
}
