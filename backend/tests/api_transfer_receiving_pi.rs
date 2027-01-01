//! 動物轉讓的兩方同意（2027-01-01 使用者裁定）：仍在機構內的轉讓，轉出與轉入計畫的 PI 都要
//! 同意；轉給其他機構只要轉出方。PI 帳號未啟用時，生效中的代理人可代為同意。
//!
//! 等待同意期間，轉入方讀得到這隻動物，但不能改任何東西；轉讓被拒絕就收回。
//!
//! 獨立成檔：登入端點限流以測試執行檔為單位計次，`api_animal_transfer_sod.rs` 已接近上限。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::ROLE_PI;

struct Person {
    id: Uuid,
    token: String,
}

async fn login_pi(app: &TestApp, label: &str) -> Person {
    let token = app.login_new_user_with_role(label, ROLE_PI).await;
    let me: Value = TestApp::json(app.auth_get("/api/v1/me", &token).await).await;
    let id = me["id"].as_str().expect("me.id").parse().expect("uuid");
    Person { id, token }
}

async fn seed_protocol(app: &TestApp, pi_id: Uuid) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let no = format!("RP-{}", &id.to_string()[..8]);
    sqlx::query(
        r#"INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by)
           VALUES ($1, $2, $2, '兩方同意測試計畫', 'APPROVED'::protocol_status, $3, $3)"#,
    )
    .bind(id)
    .bind(&no)
    .bind(pi_id)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    (id, no)
}

/// 停在「已指定新計劃」、等 PI 同意的轉讓。
struct Case {
    animal_id: Uuid,
    transfer_id: Uuid,
    to_protocol: Uuid,
}

/// 發起人是既有的管理員，與兩方 PI 都不同人。
async fn seed_case(app: &TestApp, from_pi: Uuid, to_pi: Uuid, transfer_type: &str) -> Case {
    let owner: Uuid = sqlx::query_scalar("SELECT id FROM users ORDER BY created_at LIMIT 1")
        .fetch_one(&app.db_pool)
        .await
        .expect("existing user");
    let (_, from_no) = seed_protocol(app, from_pi).await;
    let (to_protocol, to_no) = seed_protocol(app, to_pi).await;
    let animal_id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO animals (id, ear_tag, status, breed, gender, birth_date, entry_date, iacuc_no, created_by)
           VALUES ($1, $2, 'completed'::animal_status, 'miniature', 'male', '2024-01-01', '2024-06-01', $3, $4)"#,
    )
    .bind(animal_id)
    .bind(format!("RP{}", &animal_id.to_string()[..6]))
    .bind(&from_no)
    .bind(owner)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    let transfer_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO animal_transfers
               (animal_id, from_iacuc_no, to_iacuc_no, to_institution, transfer_type, status, initiated_by, reason)
           VALUES ($1, $2, $3, CASE WHEN $4 = 'external' THEN '其他機構' END, $4, 'plan_assigned', $5, '測試')
           RETURNING id"#,
    )
    .bind(animal_id)
    .bind(&from_no)
    .bind(&to_no)
    .bind(transfer_type)
    .bind(owner)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert transfer");
    Case {
        animal_id,
        transfer_id,
        to_protocol,
    }
}

async fn approve(app: &TestApp, case: &Case, who: &Person) -> (u16, Value) {
    let url = format!("/api/v1/transfers/{}/approve", case.transfer_id);
    let res = app.auth_post(&url, &json!({}), &who.token).await;
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or_default())
}

async fn read_animal(app: &TestApp, case: &Case, who: &Person) -> u16 {
    let url = format!("/api/v1/animals/{}", case.animal_id);
    app.auth_get(&url, &who.token).await.status().as_u16()
}

/// 動物頁的轉讓分頁會不會顯示「同意」按鈕。
async fn can_approve(app: &TestApp, case: &Case, who: &Person) -> bool {
    let url = format!("/api/v1/animals/{}/transfers", case.animal_id);
    let list: Value = TestApp::json(app.auth_get(&url, &who.token).await).await;
    list[0]["can_approve"].as_bool().expect("can_approve")
}

#[tokio::test]
#[serial]
async fn internal_transfer_needs_both_principal_investigators() {
    let app = TestApp::spawn().await;
    let from_pi = login_pi(&app, "from").await;
    let to_pi = login_pi(&app, "to").await;
    let stranger = login_pi(&app, "stranger").await;
    let case = seed_case(&app, from_pi.id, to_pi.id, "internal").await;

    assert_eq!(read_animal(&app, &case, &stranger).await, 403);
    assert_eq!(approve(&app, &case, &stranger).await.0, 403);
    assert_eq!(
        read_animal(&app, &case, &to_pi).await,
        200,
        "接收方要看得到"
    );
    assert!(can_approve(&app, &case, &from_pi).await);
    assert!(can_approve(&app, &case, &to_pi).await);

    let (status, body) = approve(&app, &case, &from_pi).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "plan_assigned", "只有一方同意不能往下走");
    assert_eq!(body["from_pi_approved_by"], json!(from_pi.id));
    assert_eq!(body["to_pi_approved_at"], Value::Null);
    assert!(!can_approve(&app, &case, &from_pi).await);
    assert_eq!(approve(&app, &case, &from_pi).await.0, 409, "不能替對方簽");

    let (status, body) = approve(&app, &case, &to_pi).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "pi_approved");
    assert_eq!(body["to_pi_approved_by"], json!(to_pi.id));
}

#[tokio::test]
#[serial]
async fn receiving_side_can_read_but_not_edit_and_loses_access_after_rejection() {
    let app = TestApp::spawn().await;
    let from_pi = login_pi(&app, "from").await;
    let to_pi = login_pi(&app, "to").await;
    let case = seed_case(&app, from_pi.id, to_pi.id, "internal").await;

    let url = format!("/api/v1/animals/{}", case.animal_id);
    let res = app
        .auth_put(&url, &json!({"remark": "改一下"}), &to_pi.token)
        .await;
    assert_eq!(res.status(), 403, "接收方在轉讓完成前不能改動物資料");

    sqlx::query("UPDATE animal_transfers SET status = 'rejected' WHERE id = $1")
        .bind(case.transfer_id)
        .execute(&app.db_pool)
        .await
        .expect("reject");
    assert_eq!(read_animal(&app, &case, &to_pi).await, 403);
}

/// 對方計畫編號就算與系統內某計畫同號，那位 PI 也不是這筆轉讓的一方。
#[tokio::test]
#[serial]
async fn external_transfer_needs_only_the_sending_side() {
    let app = TestApp::spawn().await;
    let from_pi = login_pi(&app, "from").await;
    let same_no_pi = login_pi(&app, "same-no").await;
    let case = seed_case(&app, from_pi.id, same_no_pi.id, "external").await;

    assert_eq!(read_animal(&app, &case, &same_no_pi).await, 403);
    assert_eq!(approve(&app, &case, &same_no_pi).await.0, 403);
    let (status, body) = approve(&app, &case, &from_pi).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "pi_approved");
}

#[tokio::test]
#[serial]
async fn approved_delegate_consents_for_an_absent_principal_investigator() {
    let app = TestApp::spawn().await;
    let from_pi = login_pi(&app, "from").await;
    let absent = login_pi(&app, "absent").await;
    let delegate = login_pi(&app, "delegate").await;
    let case = seed_case(&app, from_pi.id, absent.id, "internal").await;
    assert_eq!(approve(&app, &case, &from_pi).await.0, 200);
    assert_eq!(approve(&app, &case, &delegate).await.0, 403, "還沒授權");

    let delegation: Uuid = sqlx::query_scalar(
        "INSERT INTO protocol_pi_delegates (protocol_id, delegate_user_id, authorized_by, expires_at) \
         VALUES ($1, $2, $3, now() - interval '1 hour') RETURNING id",
    )
    .bind(case.to_protocol)
    .bind(delegate.id)
    .bind(from_pi.id)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert delegation");
    assert_eq!(approve(&app, &case, &delegate).await.0, 403, "授權已過期");

    sqlx::query("UPDATE protocol_pi_delegates SET expires_at = NULL WHERE id = $1")
        .bind(delegation)
        .execute(&app.db_pool)
        .await
        .expect("renew");
    assert_eq!(read_animal(&app, &case, &delegate).await, 200);
    assert!(can_approve(&app, &case, &delegate).await);

    let url = format!("/api/v1/signatures/transfer/{}", case.transfer_id);
    let body = json!({"password": common::NEW_USER_PASSWORD, "signature_type": "APPROVE"});
    let res = app.auth_post(&url, &body, &delegate.token).await;
    assert_eq!(
        res.status(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    let signed_under: Option<Uuid> = sqlx::query_scalar(
        "SELECT delegation_id FROM electronic_signatures \
         WHERE entity_type = 'transfer' AND entity_id = $1 AND signer_id = $2",
    )
    .bind(case.transfer_id.to_string())
    .bind(delegate.id)
    .fetch_one(&app.db_pool)
    .await
    .expect("signature");
    assert_eq!(signed_under, Some(delegation), "簽章要註明依哪筆授權代簽");

    let (status, body) = approve(&app, &case, &delegate).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "pi_approved");
    assert_eq!(body["to_pi_approved_by"], json!(delegate.id));
    assert_eq!(body["to_pi_delegation_id"], json!(delegation));
}
