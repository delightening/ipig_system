//! 校正不合格：設備暫停使用，並自動開立不符合事項（使用者 2026-12-24 決定）。

mod common;

use common::TestApp;
use reqwest::StatusCode;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn seed_equipment(app: &TestApp, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO equipment (name, status, is_active) \
         VALUES ($1, $2::equipment_status, $2 = 'active') RETURNING id",
    )
    .bind(format!("電子秤-{}", &Uuid::new_v4().to_string()[..6]))
    .bind(status)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert equipment")
}

async fn calibrate(app: &TestApp, token: &str, equipment: Uuid, result: &str) -> Uuid {
    let res = app
        .auth_post(
            "/api/v1/equipment-calibrations",
            &json!({
                "equipment_id": equipment, "calibration_type": "calibration",
                "calibrated_at": "2026-12-20", "result": result
            }),
            token,
        )
        .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let body: Value = TestApp::json(res).await;
    body["id"].as_str().expect("id").parse().expect("uuid")
}

async fn status_of(app: &TestApp, equipment: Uuid) -> (String, bool) {
    sqlx::query_as("SELECT status::text, is_active FROM equipment WHERE id = $1")
        .bind(equipment)
        .fetch_one(&app.db_pool)
        .await
        .expect("status")
}

async fn nc_count(app: &TestApp, calibration: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM qa_non_conformances WHERE related_calibration_id = $1")
        .bind(calibration)
        .fetch_one(&app.db_pool)
        .await
        .expect("nc count")
}

#[tokio::test]
#[serial]
async fn failed_calibration_suspends_equipment_and_opens_one_nc() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let equipment = seed_equipment(&app, "active").await;

    let passed = calibrate(&app, &token, equipment, "合格").await;
    assert_eq!(status_of(&app, equipment).await, ("active".into(), true));
    assert_eq!(nc_count(&app, passed).await, 0);

    // 事後把合格改成不合格，也要觸發。
    let path = format!("/api/v1/equipment-calibrations/{passed}");
    let res = app
        .auth_put(&path, &json!({"result": "不合格"}), &token)
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(status_of(&app, equipment).await, ("inactive".into(), false));
    assert_eq!(nc_count(&app, passed).await, 1);

    let logged: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM equipment_status_logs WHERE equipment_id = $1 \
         AND new_status = 'inactive'",
    )
    .bind(equipment)
    .fetch_one(&app.db_pool)
    .await
    .expect("status log");
    assert_eq!(logged, 1);

    // 設備恢復後，補填同一筆不合格紀錄的備註不得再次停用或重複開立。
    sqlx::query("UPDATE equipment SET status = 'active', is_active = true WHERE id = $1")
        .bind(equipment)
        .execute(&app.db_pool)
        .await
        .expect("restore");
    let res = app
        .auth_put(&path, &json!({"notes": "已送修"}), &token)
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(status_of(&app, equipment).await, ("active".into(), true));
    assert_eq!(nc_count(&app, passed).await, 1);

    assert_eq!(
        app.auth_delete(&path, &token).await.status(),
        StatusCode::CONFLICT,
        "已開立不符合事項的校正紀錄不能刪除"
    );
}

#[tokio::test]
#[serial]
async fn equipment_under_repair_keeps_its_status() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let equipment = seed_equipment(&app, "under_repair").await;
    let id = calibrate(&app, &token, equipment, "不合格").await;
    assert_eq!(status_of(&app, equipment).await.0, "under_repair");
    assert_eq!(nc_count(&app, id).await, 1);
}
