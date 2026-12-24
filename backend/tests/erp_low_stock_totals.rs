//! 整合測試：低庫存彙總改「全公司總量 vs 公司預設安全庫存」（一品項一筆 + 各倉分布）。
//!
//! 對應變更：`StockService::get_low_stock_totals`（services/stock/inventory.rs）。
//! 核心 regression：舊版逐倉庫比較會把「A倉60 + B倉60、safety=100」誤判成兩列低庫存
//! （單倉 60 < 100），但全公司總量 120 ≥ 100 其實健康。新版以總量判斷，不應出現。

use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::models::{InventoryQuery, LowStockAlert};
use erp_backend::services::StockService;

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

async fn seed_warehouse(pool: &PgPool, suffix: &str, tag: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, $3)")
        .bind(id)
        .bind(format!("WH-{tag}-{}", &suffix[..6]))
        .bind(format!("低庫存測試倉-{tag}"))
        .execute(pool)
        .await
        .expect("seed warehouse");
    id
}

/// 建一個有安全庫存的品項，回傳 product_id。
async fn seed_product(pool: &PgPool, suffix: &str, tag: &str, safety: i64) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("INSERT INTO products (id, sku, name, base_uom, safety_stock) VALUES ($1, $2, $3, '個', $4)")
        .bind(id)
        .bind(format!("SKU-{tag}-{}", &suffix[..6]))
        .bind(format!("低庫存測試品-{tag}"))
        .bind(Decimal::new(safety, 0))
        .execute(pool)
        .await
        .expect("seed product");
    id
}

/// 品項的安全庫存以指定單位設定，並定義該單位的換算率（`factor` 為 None 表示沒定義）。
async fn set_safety_uom(
    pool: &PgPool,
    prod: Uuid,
    uom: &str,
    canonical: &str,
    factor: Option<i64>,
) {
    sqlx::query("UPDATE products SET safety_stock_uom = $2 WHERE id = $1")
        .bind(prod)
        .bind(uom)
        .execute(pool)
        .await
        .expect("set safety_stock_uom");
    if let Some(factor) = factor {
        sqlx::query(
            "INSERT INTO product_uom_conversions (id, product_id, uom, factor_to_base, base_uom) \
             VALUES ($1, $2, $3, $4, '個')",
        )
        .bind(Uuid::new_v4())
        .bind(prod)
        .bind(canonical)
        .bind(Decimal::from(factor))
        .execute(pool)
        .await
        .expect("seed conversion");
    }
}

/// 總表（API）與通知（NotificationService）對同一品項的判斷：(狀態, 合計, 安全庫存)。
/// 兩者必須一致，不一致直接 panic；都沒列出時回 None。
async fn judge(pool: &PgPool, prod: Uuid) -> Option<(String, Decimal, Option<Decimal>)> {
    let total = StockService::get_low_stock_totals(pool)
        .await
        .expect("get_low_stock_totals")
        .into_iter()
        .find(|a| a.product_id == prod)
        .map(|a| {
            let sum: Decimal = a.warehouse_breakdown.iter().map(|w| w.qty_on_hand).sum();
            assert_eq!(sum, a.total_on_hand, "各倉分布加總應等於合計");
            (a.stock_status, a.total_on_hand, a.safety_stock)
        });
    let alerts: Vec<LowStockAlert> =
        sqlx::query_as("SELECT * FROM v_low_stock_alerts WHERE product_id = $1")
            .bind(prod)
            .fetch_all(pool)
            .await
            .expect("v_low_stock_alerts");
    assert!(alerts.len() <= 1, "通知應一品項一列");
    let alert = alerts
        .into_iter()
        .next()
        .map(|a| (a.stock_status, a.qty_on_hand, a.safety_stock));
    assert_eq!(total, alert, "總表與通知的判斷必須相同");
    total
}

#[tokio::test]
async fn low_stock_totals_use_company_wide_sum_not_per_warehouse() {
    let pool = setup_pool().await;
    let suffix = Uuid::new_v4().simple().to_string();

    let wh_a = seed_warehouse(&pool, &suffix, "A").await;
    let wh_b = seed_warehouse(&pool, &suffix, "B").await;

    // 健康品項：A 60 + B 60 = 120 ≥ safety 100 → 不應出現（舊版逐倉會誤報兩列）
    let healthy = seed_product(&pool, &suffix, "HEALTHY", 100).await;
    test_db::seed_ledger_in(&pool, wh_a, healthy, 60).await;
    test_db::seed_ledger_in(&pool, wh_b, healthy, 60).await;

    // 低庫存品項：A 30 + B 20 = 50 < safety 100 → 一筆，total=50，breakdown 兩倉
    let low = seed_product(&pool, &suffix, "LOW", 100).await;
    test_db::seed_ledger_in(&pool, wh_a, low, 30).await;
    test_db::seed_ledger_in(&pool, wh_b, low, 20).await;

    // 缺貨品項：無任何流水 → total=0 < safety 5 → out_of_stock，breakdown 空
    let oos = seed_product(&pool, &suffix, "OOS", 5).await;

    let alerts = StockService::get_low_stock_totals(&pool)
        .await
        .expect("get_low_stock_totals 應成功");

    // 健康品項不應出現（核心 regression：全公司總量判斷，非逐倉）
    assert!(
        !alerts.iter().any(|a| a.product_id == healthy),
        "A倉60+B倉60=120 ≥ safety 100 的健康品項不應出現在低庫存清單"
    );

    // 低庫存品項：恰一筆，total=50，狀態 below_safety，breakdown 兩倉合計 50
    let low_alerts: Vec<_> = alerts.iter().filter(|a| a.product_id == low).collect();
    assert_eq!(low_alerts.len(), 1, "低庫存品項應恰好一筆（非逐倉多列）");
    let la = low_alerts[0];
    assert_eq!(
        la.total_on_hand.normalize(),
        Decimal::from(50),
        "全公司總量應為 50"
    );
    assert_eq!(la.stock_status, "below_safety");
    assert_eq!(la.warehouse_breakdown.len(), 2, "breakdown 應含 A、B 兩倉");
    let breakdown_sum: Decimal = la.warehouse_breakdown.iter().map(|w| w.qty_on_hand).sum();
    assert_eq!(
        breakdown_sum.normalize(),
        Decimal::from(50),
        "各倉分布合計應等於總量"
    );

    // 缺貨品項：total=0、out_of_stock、breakdown 空（qty=0 倉庫不列入）
    let oos_alerts: Vec<_> = alerts.iter().filter(|a| a.product_id == oos).collect();
    assert_eq!(oos_alerts.len(), 1, "缺貨品項應出現一筆");
    let oa = oos_alerts[0];
    assert_eq!(
        oa.total_on_hand.normalize(),
        Decimal::from(0),
        "缺貨總量為 0"
    );
    assert_eq!(oa.stock_status, "out_of_stock");
    assert!(
        oa.warehouse_breakdown.is_empty(),
        "缺貨品項各倉皆 0，breakdown 應為空"
    );
}

/// 安全庫存「2 盒」（1 盒 100 個）應以 200 個比較；代碼 BX 與中文「盒」視為同一單位。
#[tokio::test]
async fn safety_stock_is_converted_to_base_uom() {
    let pool = setup_pool().await;
    let suffix = Uuid::new_v4().simple().to_string();
    let wh = seed_warehouse(&pool, &suffix, "U").await;

    let low = seed_product(&pool, &suffix, "ULOW", 2).await;
    set_safety_uom(&pool, low, "BX", "盒", Some(100)).await;
    test_db::seed_ledger_in(&pool, wh, low, 150).await;
    assert_eq!(
        judge(&pool, low).await,
        Some((
            "below_safety".to_string(),
            Decimal::from(150),
            Some(Decimal::from(200))
        )),
        "150 個低於 2 盒（200 個），修正前會拿 150 跟 2 比而漏掉"
    );

    let ok = seed_product(&pool, &suffix, "UOK", 2).await;
    set_safety_uom(&pool, ok, "盒", "盒", Some(100)).await;
    test_db::seed_ledger_in(&pool, wh, ok, 200).await;
    assert_eq!(judge(&pool, ok).await, None, "剛好等於安全庫存不算低庫存");

    // 沒有換算率：維持原數字比較，不能讓品項從此不提醒
    let undefined = seed_product(&pool, &suffix, "UUNDEF", 2).await;
    set_safety_uom(&pool, undefined, "箱", "箱", None).await;
    test_db::seed_ledger_in(&pool, wh, undefined, 1).await;
    assert!(judge(&pool, undefined).await.is_some());

    // 庫存列表顯示的安全庫存同樣是換算後的數字
    let query = InventoryQuery {
        product_id: Some(low),
        ..Default::default()
    };
    let rows = StockService::get_on_hand(&pool, &query)
        .await
        .expect("get_on_hand");
    assert_eq!(rows[0].safety_stock, Some(Decimal::from(200)));
}

/// 關閉低庫存警報的倉庫（儲藏室、廢棄物處理區）不計入合計，也不出現在各倉分布。
#[tokio::test]
async fn warehouses_excluded_from_alerts_do_not_count() {
    let pool = setup_pool().await;
    let suffix = Uuid::new_v4().simple().to_string();
    let main = seed_warehouse(&pool, &suffix, "M").await;
    let waste = seed_warehouse(&pool, &suffix, "W").await;
    sqlx::query("UPDATE warehouses SET exclude_from_alerts = true WHERE id = $1")
        .bind(waste)
        .execute(&pool)
        .await
        .expect("exclude warehouse");

    let prod = seed_product(&pool, &suffix, "EXCL", 100).await;
    test_db::seed_ledger_in(&pool, main, prod, 30).await;
    test_db::seed_ledger_in(&pool, waste, prod, 500).await;
    let (status, total, _) = judge(&pool, prod).await.expect("應列為低庫存");
    assert_eq!(
        (status.as_str(), total),
        ("below_safety", Decimal::from(30))
    );
}

/// 只低於補貨點（未低於安全庫存）時，總表與通知都要列出。
#[tokio::test]
async fn reorder_point_is_judged_the_same_everywhere() {
    let pool = setup_pool().await;
    let suffix = Uuid::new_v4().simple().to_string();
    let wh = seed_warehouse(&pool, &suffix, "R").await;
    let prod = seed_product(&pool, &suffix, "REORD", 10).await;
    sqlx::query("UPDATE products SET reorder_point = 50 WHERE id = $1")
        .bind(prod)
        .execute(&pool)
        .await
        .expect("set reorder_point");

    test_db::seed_ledger_in(&pool, wh, prod, 30).await;
    let (status, ..) = judge(&pool, prod).await.expect("應列為低於補貨點");
    assert_eq!(status, "below_reorder");

    test_db::seed_ledger_in(&pool, wh, prod, 20).await;
    assert_eq!(judge(&pool, prod).await, None, "補到 50 後不再提醒");
}
