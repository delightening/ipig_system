//! 品保流程可以走完的回歸測試，請求內容與畫面送出的一致。
//!
//! - 稽查排程項目更新：原本查詢不存在的 `users.name`，每次更新都失敗。
//! - 不符合事項與 CAPA：可更新狀態、填根本原因與結案說明並結案。
//! - 受控文件、變更申請：草稿 → 送審 → 他人以密碼簽章核准。

mod common;

use common::TestApp;
use reqwest::Response;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iPig$ecure1".to_string())
}

async fn ok_json(res: Response, step: &str) -> Value {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    assert!(status.is_success(), "{step}：{status} {text}");
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{step} 回應不是 JSON：{e} {text}"))
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("id").to_string()
}

/// 把紀錄的擁有者換成另一個人，讓管理員可以核准（職權分離）。
async fn seed_other_user(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active)
           VALUES ($1, $2, 'x', '品保負責人', true, true)"#,
    )
    .bind(id)
    .bind(format!("qa-{}@test.local", id.simple()))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    id
}

#[tokio::test]
#[serial]
async fn schedule_item_can_be_updated() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let owner = seed_other_user(&app).await;

    let schedule = ok_json(
        app.auth_post(
            "/api/v1/qau/schedules",
            &json!({
                "year": 2026, "title": "年度稽查", "schedule_type": "annual",
                "items": [{
                    "inspection_type": "general", "title": "第一季稽查",
                    "planned_date": "2026-03-01", "responsible_person_id": owner,
                }],
            }),
            &token,
        )
        .await,
        "建立排程",
    )
    .await;
    let schedule_id = id_of(&schedule);
    let item_id: Uuid =
        sqlx::query_scalar("SELECT id FROM qa_schedule_items WHERE schedule_id = $1::uuid")
            .bind(&schedule_id)
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch schedule item");

    // 回應是整份排程，內含更新後的項目。
    let updated = ok_json(
        app.auth_put(
            &format!("/api/v1/qau/schedules/{schedule_id}/items/{item_id}"),
            &json!({ "status": "completed", "actual_date": "2026-03-02" }),
            &token,
        )
        .await,
        "更新排程項目",
    )
    .await;
    let item = &updated["items"][0];
    assert_eq!(item["status"], "completed");
    assert_eq!(item["actual_date"], "2026-03-02");
    assert_eq!(item["responsible_name"], "品保負責人");
}

#[tokio::test]
#[serial]
async fn non_conformance_and_capa_can_be_closed() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    let nc = ok_json(
        app.auth_post(
            "/api/v1/qau/non-conformances",
            &json!({
                "title": "溫度紀錄缺漏", "description": "三月缺兩天",
                "severity": "minor", "source": "observation",
            }),
            &token,
        )
        .await,
        "建立不符合事項",
    )
    .await;
    let nc_path = format!("/api/v1/qau/non-conformances/{}", id_of(&nc));

    let capa = ok_json(
        app.auth_post(
            &format!("{nc_path}/capa"),
            &json!({ "action_type": "corrective", "description": "補登並複核" }),
            &token,
        )
        .await,
        "建立 CAPA",
    )
    .await;
    let capa = ok_json(
        app.auth_put(
            &format!("{nc_path}/capa/{}", id_of(&capa)),
            &json!({ "description": "補登並複核", "status": "verified" }),
            &token,
        )
        .await,
        "驗證 CAPA",
    )
    .await;
    assert_eq!(capa["status"], "verified");

    ok_json(
        app.auth_put(
            &nc_path,
            &json!({
                "status": "closed", "root_cause": "交班未確認", "closure_notes": "已改交班表",
            }),
            &token,
        )
        .await,
        "結案",
    )
    .await;
    let nc = ok_json(app.auth_get(&nc_path, &token).await, "讀取不符合事項").await;
    assert_eq!(nc["status"], "closed");
    assert_eq!(nc["root_cause"], "交班未確認");
    assert_eq!(nc["closure_notes"], "已改交班表");
    assert!(nc["closed_at"].is_string(), "結案應記錄時間：{nc}");
}

#[tokio::test]
#[serial]
async fn controlled_document_can_be_submitted_and_approved() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let owner = seed_other_user(&app).await;

    let doc = ok_json(
        app.auth_post(
            "/api/v1/admin/documents",
            &json!({ "title": "滅菌作業", "doc_type": "sop" }),
            &token,
        )
        .await,
        "建立文件",
    )
    .await;
    let path = format!("/api/v1/admin/documents/{}", id_of(&doc));
    sqlx::query("UPDATE controlled_documents SET owner_id = $2 WHERE id = $1::uuid")
        .bind(id_of(&doc))
        .bind(owner)
        .execute(&app.db_pool)
        .await
        .expect("set owner");

    let doc = ok_json(
        app.auth_put(&path, &json!({ "status": "under_review" }), &token)
            .await,
        "送審",
    )
    .await;
    assert_eq!(doc["status"], "under_review");
    let doc = ok_json(
        app.auth_post(
            &format!("{path}/approve"),
            &json!({ "password": admin_password() }),
            &token,
        )
        .await,
        "核准",
    )
    .await;
    assert_eq!(doc["status"], "approved");
}

#[tokio::test]
#[serial]
async fn change_request_can_be_submitted_and_approved() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let owner = seed_other_user(&app).await;

    let cr = ok_json(
        app.auth_post(
            "/api/v1/admin/change-requests",
            &json!({ "title": "更換離心機", "change_type": "equipment", "description": "舊機停產" }),
            &token,
        )
        .await,
        "建立變更申請",
    )
    .await;
    let path = format!("/api/v1/admin/change-requests/{}", id_of(&cr));
    sqlx::query("UPDATE change_requests SET requested_by = $2 WHERE id = $1::uuid")
        .bind(id_of(&cr))
        .bind(owner)
        .execute(&app.db_pool)
        .await
        .expect("set requester");

    let cr = ok_json(
        app.auth_put(&path, &json!({ "status": "submitted" }), &token)
            .await,
        "送審",
    )
    .await;
    assert_eq!(cr["status"], "submitted");
    let cr = ok_json(
        app.auth_post(
            &format!("{path}/approve"),
            &json!({ "password": admin_password() }),
            &token,
        )
        .await,
        "核准",
    )
    .await;
    assert_eq!(cr["status"], "approved");
}
