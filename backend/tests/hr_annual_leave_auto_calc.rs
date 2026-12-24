//! 特休自動計算回歸測試。
//!
//! 修復前：寫入的 `calculation_basis` 不在 `chk_calculation_basis` 允許的代碼內，單人計算
//! 必定失敗；批次計算則把錯誤吞掉，回報建立 0 筆而沒有任何提示。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn seed_employee(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, entry_date)
           VALUES ($1, $2, 'x', '特休測試', true, true, '2023-01-01')"#,
    )
    .bind(id)
    .bind(format!("leave-{}@test.local", id.simple()))
    .execute(&app.db_pool)
    .await
    .expect("insert employee");
    id
}

async fn entitlement(app: &TestApp, user_id: Uuid) -> Option<(f64, Option<String>)> {
    sqlx::query_as(
        "SELECT entitled_days::float8, calculation_basis FROM annual_leave_entitlements \
         WHERE user_id = $1 AND entitlement_year = 2025",
    )
    .bind(user_id)
    .fetch_optional(&app.db_pool)
    .await
    .expect("fetch entitlement")
}

#[tokio::test]
#[serial]
async fn auto_calculation_creates_entitlement() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let user_id = seed_employee(&app).await;

    let res = app
        .auth_post(
            "/api/v1/hr/balances/annual-auto-calc",
            &json!({ "user_id": user_id, "entitlement_year": 2025 }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "實得 {}", res.status());

    // 2023-01-01 到職，2025 年底年資 35 個月 → 10 天
    assert_eq!(
        entitlement(&app, user_id).await,
        Some((10.0, Some("seniority".to_string())))
    );
}

#[tokio::test]
#[serial]
async fn batch_calculation_creates_entitlements_and_reports_failures() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let user_id = seed_employee(&app).await;

    let res = app
        .auth_post(
            "/api/v1/hr/balances/annual-batch-calc",
            &json!({ "entitlement_year": 2025 }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "實得 {}", res.status());
    let body: Value = TestApp::json(res).await;
    assert!(body["created_count"].as_i64().unwrap_or(0) >= 1, "{body}");
    assert_eq!(body["failed_count"], 0, "{body}");
    assert!(entitlement(&app, user_id).await.is_some());
}
