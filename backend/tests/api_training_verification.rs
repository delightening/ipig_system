//! 訓練紀錄：主管核對後鎖定，且不能刪除（使用者 2026-12-24 決定）。

mod common;

use common::TestApp;
use reqwest::StatusCode;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn user_id_by_token(app: &TestApp, token: &str) -> Uuid {
    let me: Value = TestApp::json(app.auth_get("/api/v1/me", token).await).await;
    me["id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .expect("me.id")
}

async fn create_record(app: &TestApp, user_id: Uuid, token: &str) -> String {
    let res = app
        .auth_post(
            "/api/v1/training-records",
            &json!({"user_id": user_id, "course_name": "動物福祉", "completed_at": "2026-12-01"}),
            token,
        )
        .await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let record: Value = TestApp::json(res).await;
    record["id"].as_str().expect("id").to_string()
}

async fn listed(app: &TestApp, id: &str, token: &str) -> Option<Value> {
    let page: Value = TestApp::json(
        app.auth_get("/api/v1/training-records?per_page=100", token)
            .await,
    )
    .await;
    page["data"]
        .as_array()
        .expect("data")
        .iter()
        .find(|r| r["id"] == id)
        .cloned()
}

#[tokio::test]
#[serial]
async fn department_manager_verifies_and_record_is_locked() {
    let app = TestApp::spawn().await;
    let staff = app
        .login_new_user_with_role("tr-staff", "EXPERIMENT_STAFF")
        .await;
    let manager = app
        .login_new_user_with_role("tr-mgr", "EXPERIMENT_STAFF")
        .await;
    let outsider = app
        .login_new_user_with_role("tr-out", "EXPERIMENT_STAFF")
        .await;
    let staff_id = user_id_by_token(&app, &staff).await;
    let manager_id = user_id_by_token(&app, &manager).await;

    let dept: Uuid = sqlx::query_scalar(
        "INSERT INTO departments (id, code, name, manager_id) VALUES (gen_random_uuid(), $1, $1, $2) RETURNING id",
    )
    .bind(format!("TR{}", &Uuid::new_v4().simple().to_string()[..8]))
    .bind(manager_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert department");
    sqlx::query("UPDATE users SET department_id = $1 WHERE id = $2")
        .bind(dept)
        .bind(staff_id)
        .execute(&app.db_pool)
        .await
        .expect("assign department");

    let id = create_record(&app, staff_id, &staff).await;
    let verify = format!("/api/v1/training-records/{id}/verify");
    let path = format!("/api/v1/training-records/{id}");

    for token in [&staff, &outsider] {
        assert_eq!(
            app.auth_post(&verify, &json!({}), token).await.status(),
            StatusCode::FORBIDDEN,
            "本人與非主管都不能核對"
        );
    }
    assert!(listed(&app, &id, &outsider).await.is_none());
    assert_eq!(
        listed(&app, &id, &staff).await.expect("own")["can_verify"],
        false
    );
    assert_eq!(
        listed(&app, &id, &manager).await.expect("主管看得到")["can_verify"],
        true
    );

    let edit = json!({"course_name": "動物福祉（年度）"});
    assert_eq!(
        app.auth_put(&path, &edit, &staff).await.status(),
        StatusCode::OK,
        "核對前可以修改"
    );
    assert_eq!(
        app.auth_post(&verify, &json!({}), &manager).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        app.auth_post(&verify, &json!({}), &manager).await.status(),
        StatusCode::CONFLICT
    );

    let admin = app.login_as_admin().await;
    for token in [&staff, &admin] {
        assert_eq!(
            app.auth_put(&path, &edit, token).await.status(),
            StatusCode::CONFLICT,
            "核對後任何人都不能改"
        );
    }
    assert_eq!(
        app.auth_delete(&path, &admin).await.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "刪除功能已取消"
    );

    let row = listed(&app, &id, &staff).await.expect("own");
    assert!(row["verified_at"].is_string() && row["verified_by_name"].is_string());

    let events: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM user_activity_logs WHERE entity_type = 'training_record' \
         AND entity_id = $1 ORDER BY created_at",
    )
    .bind(id.parse::<Uuid>().expect("uuid"))
    .fetch_all(&app.db_pool)
    .await
    .expect("audit");
    assert_eq!(
        events,
        ["TRAINING_CREATE", "TRAINING_UPDATE", "TRAINING_VERIFY"]
    );
}

#[tokio::test]
#[serial]
async fn director_can_see_and_verify_everyone() {
    let app = TestApp::spawn().await;
    let staff = app
        .login_new_user_with_role("tr2-staff", "EXPERIMENT_STAFF")
        .await;
    let director = app.login_new_user_with_role("tr2-dir", "DIRECTOR").await;
    let staff_id = user_id_by_token(&app, &staff).await;
    let id = create_record(&app, staff_id, &staff).await;

    assert!(listed(&app, &id, &director).await.is_some());
    let res = app
        .auth_post(
            &format!("/api/v1/training-records/{id}/verify"),
            &json!({}),
            &director,
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
}
