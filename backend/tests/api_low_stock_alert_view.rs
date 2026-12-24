//! Regression：低庫存告警 view（v_low_stock_alerts）→ LowStockAlert FromRow。
//!
//! `services/notification/alert.rs` 以 `SELECT * FROM v_low_stock_alerts → Vec<LowStockAlert>`
//! 反序列化，view 少一欄就會在有低庫存資料時讓告警 API 與排程回 500（曾因缺
//! warehouse_name 發生過）。本測試 seed 一筆低庫存，直接反序列化 view 並核對各欄。
//! migration 032 起 view 為一品項一列（全公司合計），現有量取自 stock_ledger。

use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::models::LowStockAlert;

#[path = "common/test_db.rs"]
mod test_db;

async fn setup_pool() -> PgPool {
    // 10 = sqlx `PgPool::connect` 的預設池大小，明寫以保留原行為。
    let pool = test_db::connect_disposable(10).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    pool
}

#[tokio::test]
async fn low_stock_alerts_view_deserializes_into_model() {
    let pool = setup_pool().await;
    let suffix = Uuid::new_v4().simple().to_string();
    let wh = Uuid::new_v4();
    let prod = Uuid::new_v4();

    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, $3)")
        .bind(wh)
        .bind(format!("WH-{}", &suffix[..8]))
        .bind("低庫存測試倉")
        .execute(&pool)
        .await
        .expect("seed warehouse");

    // safety_stock = 10、on_hand = 5 → 落入 v_low_stock_alerts（below_safety）
    sqlx::query("INSERT INTO products (id, sku, name, base_uom, safety_stock) VALUES ($1, $2, $3, '個', 10)")
        .bind(prod)
        .bind(format!("SKU-{}", &suffix[..8]))
        .bind("低庫存測試品")
        .execute(&pool)
        .await
        .expect("seed product");

    test_db::seed_ledger_in(&pool, wh, prod, 5).await;

    let alerts: Vec<LowStockAlert> =
        sqlx::query_as("SELECT * FROM v_low_stock_alerts WHERE product_id = $1")
            .bind(prod)
            .fetch_all(&pool)
            .await
            .expect("v_low_stock_alerts 應可反序列化為 LowStockAlert");

    assert_eq!(alerts.len(), 1, "應有 1 筆低庫存告警");
    let a = &alerts[0];
    assert_eq!(
        a.product_sku,
        format!("SKU-{}", &suffix[..8]),
        "product_sku 應取自 p.sku"
    );
    assert_eq!(
        a.qty_on_hand,
        rust_decimal::Decimal::new(5, 0),
        "qty_on_hand 應為流水合計"
    );
    assert_eq!(a.safety_stock, Some(rust_decimal::Decimal::new(10, 0)));
    assert_eq!(a.stock_status, "below_safety");
}
