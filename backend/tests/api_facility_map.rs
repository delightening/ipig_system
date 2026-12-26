//! 場區 3D 圖標記：誰看得到、誰能上傳。
//! 座標皆為虛構；真實位置屬場內安全資訊，不得出現在儲存庫。

mod common;

use common::TestApp;
use reqwest::StatusCode;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const MAP: &str = "/api/v1/facility-map";
const STORAGE: &str = "/api/v1/facility-map/storage";

fn sample(label: &str) -> Value {
    json!({
        "electrical": [[label, 1.0, 2.0]],
        "equipment": [],
        "cameras": [["測試區", [["測試監視器", 3.0, 4.0]]]],
        "storage": []
    })
}

#[tokio::test]
#[serial]
async fn latest_upload_is_visible_to_staff_but_not_to_clients_or_anonymous() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    for label in ["舊版", "新版"] {
        let res = app.auth_put(MAP, &sample(label), &admin).await;
        assert_eq!(res.status(), StatusCode::OK);
    }

    let staff = app
        .login_new_user_with_role("map-staff", "EXPERIMENT_STAFF")
        .await;
    let res = app.auth_get(MAP, &staff).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = TestApp::json(res).await;
    assert_eq!(body["data"], sample("新版"));
    assert_eq!(body["can_view_storage"], json!(false));
    assert!(body["updated_at"].is_string());

    for role in ["PI", "REVIEWER"] {
        let token = app.login_new_user_with_role("map-external", role).await;
        let res = app.auth_get(MAP, &token).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{role} 不可看到標記");
        let res = app.auth_get(STORAGE, &token).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{role} 不可看到庫存");
    }

    // app.client 會保留登入 cookie，未登入要用新的連線
    let res = reqwest::get(app.url(MAP)).await.expect("request");
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
#[serial]
async fn upload_requires_manage_permission_and_known_layers() {
    let app = TestApp::spawn().await;
    let staff = app
        .login_new_user_with_role("map-staff", "EXPERIMENT_STAFF")
        .await;
    let res = app.auth_put(MAP, &sample("同仁"), &staff).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let admin = app.login_as_admin().await;
    let empty = json!({ "electrical": [], "equipment": [], "cameras": [], "storage": [] });
    let mut unknown = sample("未知圖層");
    unknown["passwords"] = json!([]);
    for bad in [empty, unknown, json!({ "electrical": [[1]] })] {
        let res = app.auth_put(MAP, &bad, &admin).await;
        assert!(res.status().is_client_error(), "應拒絕：{bad}");
    }
}

#[tokio::test]
#[serial]
async fn storage_lists_shelved_stock_for_storage_viewers_only() {
    let app = TestApp::spawn().await;
    let suffix = &Uuid::new_v4().simple().to_string()[..8];
    let (warehouse, location, product) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let warehouse_code = format!("MAP-{suffix}");
    sqlx::query("INSERT INTO warehouses (id, code, name) VALUES ($1, $2, '測試倉')")
        .bind(warehouse)
        .bind(&warehouse_code)
        .execute(&app.db_pool)
        .await
        .expect("seed warehouse");
    sqlx::query(
        "INSERT INTO storage_locations \
         (id, warehouse_id, code, location_type, row_index, col_index, width, height, is_active) \
         VALUES ($1, $2, 'A01', 'shelf', 0, 0, 1, 1, true)",
    )
    .bind(location)
    .bind(warehouse)
    .execute(&app.db_pool)
    .await
    .expect("seed location");
    sqlx::query("INSERT INTO products (id, sku, name) VALUES ($1, $2, '測試品項')")
        .bind(product)
        .bind(format!("SKU-{suffix}"))
        .execute(&app.db_pool)
        .await
        .expect("seed product");
    for (batch, qty) in [("有庫存", 5), ("已用完", 0)] {
        sqlx::query(
            "INSERT INTO storage_location_inventory \
             (id, storage_location_id, product_id, on_hand_qty, batch_no) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::new_v4())
        .bind(location)
        .bind(product)
        .bind(rust_decimal::Decimal::from(qty))
        .bind(batch)
        .execute(&app.db_pool)
        .await
        .expect("seed inventory");
    }

    let keeper = app
        .login_new_user_with_role("map-keeper", "WAREHOUSE_MANAGER")
        .await;
    let res = app.auth_get(STORAGE, &keeper).await;
    assert_eq!(res.status(), StatusCode::OK);
    let items: Vec<Value> = TestApp::json(res).await;
    let mine: Vec<&Value> = items
        .iter()
        .filter(|i| i["warehouse_code"] == json!(warehouse_code))
        .collect();
    assert_eq!(mine.len(), 1, "數量為 0 的批號不列出");
    assert_eq!(mine[0]["location_code"], "A01");
    assert_eq!(mine[0]["batch_no"], "有庫存");

    let staff = app
        .login_new_user_with_role("map-staff", "EXPERIMENT_STAFF")
        .await;
    let res = app.auth_get(STORAGE, &staff).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}
