//! 設備報廢的核准簽章回歸測試。
//!
//! 修復前：`approve_disposal` 不檢查簽章，畫面也從未呼叫簽章端點，報廢核准因此沒有任何
//! 電子簽章。本測試斷言核准前必須有核准人本人的有效簽章，且「簽了章但核准沒完成」可重簽。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

use erp_backend::services::{AuthService, DISPOSAL_RESIGN_SUPERSEDE_REASON};

const ADMIN_PASSWORD: &str = "iPig$ecure1";

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ADMIN_PASSWORD.to_string())
}

async fn seed_user(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    let hash = AuthService::hash_password(ADMIN_PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, '報廢申請人', true, true, false)"#,
    )
    .bind(id)
    .bind(format!("disposal-{}@test.local", id.simple()))
    .bind(&hash)
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    id
}

/// 建立一台啟用中的設備與一筆待核准的報廢申請，回傳 (設備, 申請)。
async fn seed_pending_disposal(app: &TestApp) -> (Uuid, Uuid) {
    let applicant = seed_user(app).await;
    let equipment_id = Uuid::new_v4();
    sqlx::query("INSERT INTO equipment (id, name, status) VALUES ($1, $2, 'active')")
        .bind(equipment_id)
        .bind(format!("離心機-{}", &equipment_id.to_string()[..6]))
        .execute(&app.db_pool)
        .await
        .expect("insert equipment");
    let disposal_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO equipment_disposals (id, equipment_id, reason, applied_by) \
         VALUES ($1, $2, '老舊', $3)",
    )
    .bind(disposal_id)
    .bind(equipment_id)
    .bind(applicant)
    .execute(&app.db_pool)
    .await
    .expect("insert disposal");
    (equipment_id, disposal_id)
}

async fn equipment_status(app: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM equipment WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("fetch equipment status")
}

async fn approver_signature(app: &TestApp, disposal_id: Uuid) -> Option<Uuid> {
    sqlx::query_scalar("SELECT approver_signature_id FROM equipment_disposals WHERE id = $1")
        .bind(disposal_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("fetch approver signature")
}

#[tokio::test]
#[serial]
async fn approval_requires_approver_signature_and_can_be_resigned() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (equipment_id, disposal_id) = seed_pending_disposal(&app).await;
    let approve_path = format!("/api/v1/equipment-disposals/{disposal_id}/approve");
    let sign_path = format!("/api/v1/signatures/disposal/{disposal_id}/approver");
    let sign_body = json!({ "password": admin_password(), "handwriting_svg": "<svg/>" });

    // 未簽章 → 不可核准，設備狀態不變
    let res = app
        .auth_post(&approve_path, &json!({ "approved": true }), &token)
        .await;
    assert!(res.status().is_client_error(), "實得 {}", res.status());
    assert_eq!(equipment_status(&app, equipment_id).await, "active");

    // 簽章後核准沒完成 → 可重簽，舊簽章作廢
    let res = app.auth_post(&sign_path, &sign_body, &token).await;
    assert!(res.status().is_success(), "簽章實得 {}", res.status());
    let first = approver_signature(&app, disposal_id)
        .await
        .expect("first signature");
    let res = app.auth_post(&sign_path, &sign_body, &token).await;
    assert!(res.status().is_success(), "重簽實得 {}", res.status());
    let second = approver_signature(&app, disposal_id)
        .await
        .expect("second signature");
    assert_ne!(first, second);
    let (valid, reason): (bool, Option<String>) = sqlx::query_as(
        "SELECT is_valid, invalidated_reason FROM electronic_signatures WHERE id = $1",
    )
    .bind(first)
    .fetch_one(&app.db_pool)
    .await
    .expect("fetch first signature");
    assert!(!valid);
    assert_eq!(reason.as_deref(), Some(DISPOSAL_RESIGN_SUPERSEDE_REASON));

    // 已簽章 → 可核准
    let res = app
        .auth_post(&approve_path, &json!({ "approved": true }), &token)
        .await;
    assert!(res.status().is_success(), "核准實得 {}", res.status());
    assert_eq!(equipment_status(&app, equipment_id).await, "decommissioned");
}

/// 別人的簽章不能拿來核准：簽章者與核准者必須是同一人。
#[tokio::test]
#[serial]
async fn approval_rejects_signature_of_another_person() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (equipment_id, disposal_id) = seed_pending_disposal(&app).await;

    let res = app
        .auth_post(
            &format!("/api/v1/signatures/disposal/{disposal_id}/approver"),
            &json!({ "password": admin_password(), "handwriting_svg": "<svg/>" }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "簽章實得 {}", res.status());

    let other = app
        .login_new_user_with_role("disposal-approver", "EQUIPMENT_MAINTENANCE")
        .await;
    let res = app
        .auth_post(
            &format!("/api/v1/equipment-disposals/{disposal_id}/approve"),
            &json!({ "approved": true }),
            &other,
        )
        .await;
    assert!(res.status().is_client_error(), "實得 {}", res.status());
    let text = res.text().await.unwrap_or_default();
    assert!(text.contains("電子簽章"), "應因缺少本人簽章被擋：{text}");
    assert_eq!(equipment_status(&app, equipment_id).await, "active");
}

/// 駁回不需要簽章。
#[tokio::test]
#[serial]
async fn rejection_does_not_require_signature() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (equipment_id, disposal_id) = seed_pending_disposal(&app).await;

    let res = app
        .auth_post(
            &format!("/api/v1/equipment-disposals/{disposal_id}/approve"),
            &json!({ "approved": false, "rejection_reason": "仍可使用" }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "駁回實得 {}", res.status());
    assert_eq!(equipment_status(&app, equipment_id).await, "active");
}

/// 申請人從畫面走的路徑：送出申請 → 為自己的申請簽章 → 清單看得到已簽章。
#[tokio::test]
#[serial]
async fn applicant_can_create_and_sign_own_request() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let (equipment_id, _) = seed_pending_disposal(&app).await;

    let res = app
        .auth_post(
            "/api/v1/equipment-disposals",
            &json!({ "equipment_id": equipment_id, "reason": "老舊" }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "建立實得 {}", res.status());
    let created: Value = TestApp::json(res).await;
    assert!(created["applicant_signature_id"].is_null(), "{created}");
    let id = created["id"].as_str().expect("disposal id");

    let res = app
        .auth_post(
            &format!("/api/v1/signatures/disposal/{id}/applicant"),
            &json!({ "password": admin_password(), "handwriting_svg": "<svg/>" }),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "簽章實得 {}", res.status());

    let res = app
        .auth_get(
            &format!("/api/v1/equipment-disposals?equipment_id={equipment_id}"),
            &token,
        )
        .await;
    assert!(res.status().is_success(), "清單實得 {}", res.status());
    let list: Value = TestApp::json(res).await;
    let row = list["data"]
        .as_array()
        .and_then(|rows| rows.iter().find(|r| r["id"] == id))
        .expect("created disposal in list");
    assert!(row["applicant_signature_id"].is_string(), "{row}");
}
