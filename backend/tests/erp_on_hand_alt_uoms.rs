//! 修復回歸：從庫存清單挑品項建單據明細時，單位下拉缺少「盒」。
//!
//! 症狀：盤點單（STK）、領用單（SO）等從庫存清單挑品項時，明細行的單位欄只剩基本單位
//! （顯示成純文字），選不到換算表裡定義的包裝單位（如「盒」）。
//!
//! 原因：單位下拉 = `[base_uom, ...alt_uoms]`。品項清單有帶 `alt_uoms`，
//! 但庫存清單（`GET /inventory/on-hand`）沒有，所以挑完品項後 `alt_uoms` 一律是空陣列。
//!
//! 契約：單據明細挑品項會走到的三條查詢——依儲位、依倉庫、全倉概覽——
//! 都必須帶 `alt_uoms`，且與品項清單同一組值；沒有換算列的品項為空陣列。

mod common;

use common::TestApp;
use erp_backend::models::InventoryQuery;
use erp_backend::services::StockService;
use erp_backend::SYSTEM_USER_ID;
use rust_decimal::Decimal;
use serial_test::serial;
use uuid::Uuid;

async fn seed_warehouse(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '換算單位測試倉')")
        .bind(id)
        .bind(format!("WH-{}", &id.to_string()[..8]))
        .execute(&app.db_pool)
        .await
        .expect("insert warehouse");
    id
}

async fn seed_shelf(app: &TestApp, warehouse_id: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO storage_locations (id, warehouse_id, code) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(warehouse_id)
        .bind(format!("SL-{}", &id.to_string()[..8]))
        .execute(&app.db_pool)
        .await
        .expect("insert storage location");
    id
}

/// 基本單位「雙」的品項（模擬手套：最小單位是雙、包裝是盒）。
async fn seed_product(app: &TestApp, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO products (id, sku, name, base_uom) VALUES ($1, $2, $3, '雙')")
        .bind(id)
        .bind(format!("SKU-{}", &id.to_string()[..8]))
        .bind(name)
        .execute(&app.db_pool)
        .await
        .expect("insert product");
    id
}

/// 換算表：1 盒 = 50 雙。
async fn seed_box_conversion(app: &TestApp, product: Uuid) {
    sqlx::query(
        "INSERT INTO product_uom_conversions (id, product_id, uom, factor_to_base, base_uom) \
         VALUES ($1, $2, '盒', 50, '雙')",
    )
    .bind(Uuid::new_v4())
    .bind(product)
    .execute(&app.db_pool)
    .await
    .expect("insert product_uom_conversions");
}

/// 貨架上架量（storage_location_inventory）
async fn seed_sli(app: &TestApp, shelf: Uuid, product: Uuid, qty: i64) {
    sqlx::query(
        "INSERT INTO storage_location_inventory (id, storage_location_id, product_id, on_hand_qty, updated_at) \
         VALUES ($1, $2, $3, $4, NOW())",
    )
    .bind(Uuid::new_v4())
    .bind(shelf)
    .bind(product)
    .bind(Decimal::from(qty))
    .execute(&app.db_pool)
    .await
    .expect("insert storage_location_inventory");
}

/// 帳面入庫（stock_ledger）；先建 GRN document 滿足 doc_id FK。全倉概覽查詢以帳面為準。
async fn seed_ledger_in(app: &TestApp, warehouse: Uuid, product: Uuid, qty: i64) {
    let doc_id = Uuid::new_v4();
    let doc_no = format!("GRN-T-{}", &doc_id.to_string()[..8]);
    sqlx::query(
        "INSERT INTO documents (id, doc_type, doc_no, status, warehouse_id, doc_date, created_by) \
         VALUES ($1, 'GRN', $2, 'approved', $3, CURRENT_DATE, $4)",
    )
    .bind(doc_id)
    .bind(&doc_no)
    .bind(warehouse)
    .bind(SYSTEM_USER_ID)
    .execute(&app.db_pool)
    .await
    .expect("seed GRN document");
    sqlx::query(
        "INSERT INTO stock_ledger (id, warehouse_id, product_id, trx_date, doc_type, doc_id, doc_no, direction, qty_base) \
         VALUES ($1, $2, $3, NOW(), 'GRN', $4, $5, 'in', $6)",
    )
    .bind(Uuid::new_v4())
    .bind(warehouse)
    .bind(product)
    .bind(doc_id)
    .bind(&doc_no)
    .bind(Decimal::from(qty))
    .execute(&app.db_pool)
    .await
    .expect("insert stock_ledger");
}

/// 依倉庫查（單據明細挑品項的主要路徑，STK / SO / PR 都走這裡）。
#[tokio::test]
#[serial]
async fn on_hand_by_warehouse_carries_alt_uoms() {
    let app = TestApp::spawn().await;
    let wh = seed_warehouse(&app).await;
    let shelf = seed_shelf(&app, wh).await;

    let boxed = seed_product(&app, "有盒換算的手套").await;
    seed_box_conversion(&app, boxed).await;
    seed_sli(&app, shelf, boxed, 150).await;

    let plain = seed_product(&app, "沒有換算列的品項").await;
    seed_sli(&app, shelf, plain, 7).await;

    let rows = StockService::get_on_hand(
        &app.db_pool,
        &InventoryQuery {
            warehouse_id: Some(wh),
            ..Default::default()
        },
    )
    .await
    .expect("get_on_hand by warehouse");

    let boxed_row = rows
        .iter()
        .find(|r| r.product_id == boxed)
        .expect("應有有換算品項的列");
    assert_eq!(
        boxed_row.alt_uoms,
        vec!["盒".to_string()],
        "有換算列的品項必須帶出可選的包裝單位，否則單位下拉選不到盒"
    );
    assert_eq!(boxed_row.base_uom, "雙");

    let plain_row = rows
        .iter()
        .find(|r| r.product_id == plain)
        .expect("應有無換算品項的列");
    assert!(
        plain_row.alt_uoms.is_empty(),
        "沒有換算列的品項 alt_uoms 必須是空陣列，實得 {:?}",
        plain_row.alt_uoms
    );
}

/// 依儲位查（挑品項時另指定了儲位）。
#[tokio::test]
#[serial]
async fn on_hand_by_location_carries_alt_uoms() {
    let app = TestApp::spawn().await;
    let wh = seed_warehouse(&app).await;
    let shelf = seed_shelf(&app, wh).await;

    let boxed = seed_product(&app, "有盒換算的手套").await;
    seed_box_conversion(&app, boxed).await;
    seed_sli(&app, shelf, boxed, 100).await;

    let rows = StockService::get_on_hand(
        &app.db_pool,
        &InventoryQuery {
            storage_location_id: Some(shelf),
            ..Default::default()
        },
    )
    .await
    .expect("get_on_hand by location");

    let row = rows
        .iter()
        .find(|r| r.product_id == boxed)
        .expect("應有該品項的列");
    assert_eq!(row.alt_uoms, vec!["盒".to_string()]);
}

/// 全倉概覽（SO 跨倉：未選預設倉庫時列出全倉存貨），走帳面（stock_ledger）路徑。
#[tokio::test]
#[serial]
async fn on_hand_all_warehouses_carries_alt_uoms() {
    let app = TestApp::spawn().await;
    let wh = seed_warehouse(&app).await;

    let boxed = seed_product(&app, "有盒換算的手套").await;
    seed_box_conversion(&app, boxed).await;
    seed_ledger_in(&app, wh, boxed, 150).await;

    let plain = seed_product(&app, "沒有換算列的品項").await;
    seed_ledger_in(&app, wh, plain, 7).await;

    let rows = StockService::get_on_hand(&app.db_pool, &InventoryQuery::default())
        .await
        .expect("get_on_hand all warehouses");

    let boxed_row = rows
        .iter()
        .find(|r| r.product_id == boxed && r.warehouse_id == wh)
        .expect("全倉概覽應有該品項在本倉的列");
    assert_eq!(boxed_row.alt_uoms, vec!["盒".to_string()]);

    let plain_row = rows
        .iter()
        .find(|r| r.product_id == plain && r.warehouse_id == wh)
        .expect("全倉概覽應有無換算品項在本倉的列");
    assert!(plain_row.alt_uoms.is_empty());
}
