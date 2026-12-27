//! AI 接口的計畫查詢（`/ai/overview`、`/ai/query`）與單一計畫動物統計的整合測試。
//!
//! 測試庫沒有 teardown，總數用「前後差」比對，計畫用本次建立的 id 找。

mod common;

use common::TestApp;
use erp_backend::middleware::ai_auth::{generate_api_key, hash_api_key};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn seed_key(app: &TestApp) -> (Uuid, String) {
    let owner = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
         VALUES ($1, $2, 'fake', 'ai protocols', true, true, false)",
    )
    .bind(owner)
    .bind(format!("ai-protocols-{owner}@test.local"))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    let key = generate_api_key();
    sqlx::query(
        "INSERT INTO ai_api_keys (id, name, key_hash, key_prefix, scopes, is_active, created_by, rate_limit_per_minute)
         VALUES ($1, 'ai protocols', $2, $3, '[\"read\"]', true, $4, 60)",
    )
    .bind(Uuid::new_v4())
    .bind(hash_api_key(&key))
    .bind(&key[..12])
    .bind(owner)
    .execute(&app.db_pool)
    .await
    .expect("insert key");
    (owner, key)
}

async fn seed_protocol(app: &TestApp, owner: Uuid, status: &str, iacuc_no: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by, working_content)
         VALUES ($1, $2, $3, 'ai case', $4::protocol_status, $5, $5, $6)",
    )
    .bind(id)
    .bind(format!("A-{}", &id.to_string()[..8]))
    .bind(iacuc_no)
    .bind(status)
    .bind(owner)
    .bind(json!({"animals": {"animals": [{"number": 4}, {"number": "2"}]}}))
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    id
}

async fn query_protocols(app: &TestApp, key: &str, filters: Value) -> Value {
    let body = json!({"domain": "protocols", "filters": filters, "per_page": 100});
    let res = app.auth_post("/api/v1/ai/query", &body, key).await;
    assert_eq!(res.status(), 200);
    TestApp::json(res).await
}

#[tokio::test]
#[serial]
async fn overview_counts_approved_protocols() {
    let app = TestApp::spawn().await;
    let (owner, key) = seed_key(&app).await;
    let active = || async {
        let res = app.auth_get("/api/v1/ai/overview", &key).await;
        assert_eq!(res.status(), 200);
        TestApp::json::<Value>(res).await["active_protocols"]
            .as_i64()
            .expect("active_protocols")
    };
    let before = active().await;
    seed_protocol(&app, owner, "APPROVED", None).await;
    seed_protocol(&app, owner, "APPROVED_WITH_CONDITIONS", None).await;
    seed_protocol(&app, owner, "DRAFT", None).await;
    assert_eq!(active().await - before, 2);
}

#[tokio::test]
#[serial]
async fn query_lists_protocols_without_iacuc_no() {
    let app = TestApp::spawn().await;
    let (owner, key) = seed_key(&app).await;
    let id = seed_protocol(&app, owner, "DRAFT", None).await;
    let body = query_protocols(&app, &key, json!({})).await;
    let row = body["data"]
        .as_array()
        .expect("data")
        .iter()
        .find(|p| p["id"] == json!(id))
        .expect("draft listed");
    assert!(row["iacuc_no"].is_null());
}

#[tokio::test]
#[serial]
async fn query_filters_protocol_status_in_any_case() {
    let app = TestApp::spawn().await;
    let (owner, key) = seed_key(&app).await;
    let id = seed_protocol(&app, owner, "APPROVED", None).await;
    for status in ["APPROVED", "approved"] {
        let body = query_protocols(&app, &key, json!({"status": status})).await;
        let rows = body["data"].as_array().expect("data");
        assert!(rows.iter().any(|p| p["id"] == json!(id)), "{status}");
        assert!(rows.iter().all(|p| p["status"] == "APPROVED"), "{status}");
        let expected = format!("其中 {} 筆已核准", rows.len());
        let summary = body["summary"].as_str().expect("summary");
        assert!(summary.contains(&expected), "{summary}");
    }
}

#[tokio::test]
#[serial]
async fn animal_stats_use_quantity_in_protocol_form() {
    let app = TestApp::spawn().await;
    let (owner, _) = seed_key(&app).await;
    let no = format!("AS-{}", &Uuid::new_v4().to_string()[..8]);
    let id = seed_protocol(&app, owner, "APPROVED", Some(&no)).await;
    let tag = common::free_ear_tag(&app.db_pool).await;
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, status, breed, gender, entry_date, iacuc_no)
         VALUES ($1, $2, 'in_experiment', 'miniature', 'male', CURRENT_DATE, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(tag)
    .bind(&no)
    .execute(&app.db_pool)
    .await
    .expect("insert pig");

    let token = app.login_as_admin().await;
    let path = format!("/api/v1/protocols/{id}/animal-stats");
    let res = app.auth_get(&path, &token).await;
    assert_eq!(res.status(), 200);
    let stats: Value = TestApp::json(res).await;
    assert_eq!(stats["approved_count"], 6);
    assert_eq!(stats["in_use_count"], 1);
    assert_eq!(stats["remaining_count"], 5);
}
