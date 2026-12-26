//! 「後端規則已完成、使用者卻走不完」的流程回歸測試（2026-12-24 盤點）。
//!
//! - 延後審議：可恢復審查，也可填理由結案（不需雙簽）。
//! - 結案雙簽：進度查詢端點正確告訴前端誰能簽，兩簽後計畫轉為已結案。
//! - 犧牲紀錄：動物已因安樂死單執行而為 `euthanized` 時，仍可確認犧牲紀錄。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::{
    ROLE_EXPERIMENT_STAFF, ROLE_IACUC_STAFF, ROLE_PI, ROLE_REVIEWER, ROLE_VET,
};
use erp_backend::services::AuthService;

const PASSWORD: &str = "StuckFlow$Pw1";

struct LoginUser {
    id: Uuid,
    token: String,
}

async fn seed_user(app: &TestApp, role: &str) -> LoginUser {
    let id = Uuid::new_v4();
    let email = format!("stuck-{}@test.local", &id.simple().to_string()[..12]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, $4, true, true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(format!("stuck {role}"))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
    )
    .bind(id)
    .bind(role)
    .execute(&app.db_pool)
    .await
    .expect("assign role");
    let token = app.login(&email, PASSWORD).await.expect("login");
    LoginUser { id, token }
}

async fn seed_protocol(app: &TestApp, status: &str, pi: Uuid, sd: Uuid) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let unique = &id.simple().to_string()[..12];
    let iacuc_no = format!("ST-{unique}");
    sqlx::query(
        r#"INSERT INTO protocols
             (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by,
              study_director_user_id, import_pending)
           VALUES ($1, $2, $3, '流程回歸測試計畫', $4::protocol_status, $5, $5, $6, false)"#,
    )
    .bind(id)
    .bind(format!("STUCK-{unique}"))
    .bind(&iacuc_no)
    .bind(status)
    .bind(pi)
    .bind(sd)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    (id, iacuc_no)
}

async fn protocol_status(app: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM protocols WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query protocol status")
}

#[tokio::test]
#[serial]
async fn deferred_protocol_closes_with_reason_and_without_dual_signature() {
    let app = TestApp::spawn().await;
    let pi = seed_user(&app, ROLE_PI).await;
    let sd = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let staff = seed_user(&app, ROLE_IACUC_STAFF).await;
    let (id, _) = seed_protocol(&app, "DEFERRED", pi.id, sd.id).await;
    let url = format!("/api/v1/protocols/{id}/status");

    let res = app
        .auth_post(
            &url,
            &json!({"to_status": "CLOSED", "remark": "  "}),
            &staff.token,
        )
        .await;
    assert!(res.status().is_client_error(), "未填理由不得結案");
    assert_eq!(protocol_status(&app, id).await, "DEFERRED");

    let body = json!({"to_status": "CLOSED", "remark": "申請人不再進行"});
    let res = app.auth_post(&url, &body, &pi.token).await;
    assert_eq!(res.status(), 403, "申請人不得自行結案延後審議的計畫");

    let res = app.auth_post(&url, &body, &staff.token).await;
    assert!(
        res.status().is_success(),
        "執秘填理由後應可結案，實得 {}",
        res.status()
    );
    assert_eq!(protocol_status(&app, id).await, "CLOSED");
}

#[tokio::test]
#[serial]
async fn deferred_protocol_returns_to_review() {
    let app = TestApp::spawn().await;
    let pi = seed_user(&app, ROLE_PI).await;
    let sd = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let staff = seed_user(&app, ROLE_IACUC_STAFF).await;
    let r1 = seed_user(&app, ROLE_REVIEWER).await;
    let r2 = seed_user(&app, ROLE_REVIEWER).await;
    let r3 = seed_user(&app, ROLE_REVIEWER).await;
    let (id, _) = seed_protocol(&app, "DEFERRED", pi.id, sd.id).await;
    let url = format!("/api/v1/protocols/{id}/status");

    for (reviewers, why) in [
        (vec![r1.id, r2.id], "兩位委員不得送審"),
        (vec![r1.id, r2.id, r2.id], "同一位委員不得重複計算"),
    ] {
        let body = json!({"to_status": "UNDER_REVIEW", "reviewer_ids": reviewers});
        let res = app.auth_post(&url, &body, &staff.token).await;
        assert!(res.status().is_client_error(), "{why}");
        assert_eq!(protocol_status(&app, id).await, "DEFERRED");
    }

    let res = app
        .auth_post(
            &url,
            &json!({"to_status": "UNDER_REVIEW", "reviewer_ids": [r1.id, r2.id, r3.id]}),
            &staff.token,
        )
        .await;
    assert!(
        res.status().is_success(),
        "延後審議應可恢復審查，實得 {}",
        res.status()
    );
    assert_eq!(protocol_status(&app, id).await, "UNDER_REVIEW");
}

/// 已核准的計畫不受「延後審議免雙簽」影響：沒有雙簽，執秘仍不能結案。
#[tokio::test]
#[serial]
async fn approved_protocol_still_requires_dual_signature() {
    let app = TestApp::spawn().await;
    let pi = seed_user(&app, ROLE_PI).await;
    let sd = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let staff = seed_user(&app, ROLE_IACUC_STAFF).await;
    let (id, _) = seed_protocol(&app, "APPROVED", pi.id, sd.id).await;

    let res = app
        .auth_post(
            &format!("/api/v1/protocols/{id}/status"),
            &json!({"to_status": "CLOSED", "remark": "申請人不再進行"}),
            &staff.token,
        )
        .await;
    assert!(res.status().is_client_error(), "缺雙簽不得結案");
    assert_eq!(protocol_status(&app, id).await, "APPROVED");
}

#[tokio::test]
#[serial]
async fn closure_status_drives_both_signatures_to_closed() {
    let app = TestApp::spawn().await;
    let pi = seed_user(&app, ROLE_PI).await;
    let sd = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let outsider = seed_user(&app, ROLE_PI).await;
    let (id, _) = seed_protocol(&app, "APPROVED", pi.id, sd.id).await;
    let url = format!("/api/v1/signatures/protocol-closure/{id}");
    let password = json!({ "password": PASSWORD });

    let res = app.auth_get(&url, &outsider.token).await;
    assert_eq!(res.status(), 403, "無關的 PI 不得查看");

    let st: Value = app
        .auth_get(&url, &pi.token)
        .await
        .json()
        .await
        .expect("status json");
    assert_eq!(st["can_sign_pi"], true, "{st}");
    assert_eq!(st["can_sign_sd"], false, "{st}");

    let res = app
        .auth_post(&format!("{url}/pi"), &password, &pi.token)
        .await;
    assert!(res.status().is_success(), "PI 簽署失敗：{}", res.status());

    let st: Value = app
        .auth_get(&url, &sd.token)
        .await
        .json()
        .await
        .expect("status json");
    assert_eq!(st["pi"]["signer_name"], "stuck PI", "{st}");
    assert_eq!(st["can_sign_pi"], false, "{st}");
    assert_eq!(st["can_sign_sd"], true, "{st}");

    let res = app
        .auth_post(&format!("{url}/sd"), &password, &sd.token)
        .await;
    assert!(res.status().is_success(), "SD 簽署失敗：{}", res.status());
    assert_eq!(protocol_status(&app, id).await, "CLOSED");
}

#[tokio::test]
#[serial]
async fn sacrifice_can_be_confirmed_after_euthanasia_order_executed() {
    let app = TestApp::spawn().await;
    let pi = seed_user(&app, ROLE_PI).await;
    let sd = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let vet = seed_user(&app, ROLE_VET).await;
    let (_, iacuc_no) = seed_protocol(&app, "APPROVED", pi.id, sd.id).await;

    // 安樂死單執行後的樣子：動物已 euthanized、犧牲紀錄空白且未確認。
    let animal_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO animals (id, ear_tag, status, breed, gender, entry_date, iacuc_no)
           VALUES ($1, $2, 'euthanized', 'miniature', 'male', NOW(), $3)"#,
    )
    .bind(animal_id)
    .bind(format!("S{}", &animal_id.simple().to_string()[..6]))
    .bind(&iacuc_no)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    let sacrifice_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO animal_sacrifices (animal_id, sacrifice_date, method_electrocution,
                                          method_bloodletting, confirmed_sacrifice, created_by)
           VALUES ($1, '2026-12-24', false, false, false, $2) RETURNING id"#,
    )
    .bind(animal_id)
    .bind(vet.id)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert blank sacrifice");

    let res = app
        .auth_post(
            &format!("/api/v1/animals/{animal_id}/sacrifice"),
            &json!({
                "sacrifice_date": "2026-12-24",
                "method_electrocution": true,
                "method_bloodletting": true,
                "confirmed_sacrifice": true,
                "signature": { "password": PASSWORD }
            }),
            &sd.token,
        )
        .await;
    let code = res.status();
    let text = res.text().await.unwrap_or_default();
    assert!(code.is_success(), "應可確認犧牲紀錄，實得 {code}：{text}");
    let (locked, signer): (bool, Uuid) = sqlx::query_as(
        r#"SELECT s.is_locked, e.signer_id FROM animal_sacrifices s
           JOIN electronic_signatures e ON e.entity_type = 'sacrifice' AND e.entity_id = s.id::text
           WHERE s.id = $1"#,
    )
    .bind(sacrifice_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("確認後應恰有一筆簽章");
    assert!(locked, "簽章後應鎖定");
    assert_eq!(signer, sd.id);

    let (confirmed, status): (bool, String) = sqlx::query_as(
        r#"SELECT s.confirmed_sacrifice, a.status::text
           FROM animal_sacrifices s JOIN animals a ON a.id = s.animal_id WHERE a.id = $1"#,
    )
    .bind(animal_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("query sacrifice");
    assert!(confirmed);
    assert_eq!(status, "euthanized");

    // PI 沒有 `aup.protocol.view_all`，查簽章狀態會走到「動物所屬計畫」的關聯查詢。
    let res = app
        .auth_get(
            &format!("/api/v1/signatures/sacrifice/{sacrifice_id}"),
            &pi.token,
        )
        .await;
    assert!(
        res.status().is_success(),
        "PI 應可查詢犧牲簽章狀態，實得 {}",
        res.status()
    );
}
