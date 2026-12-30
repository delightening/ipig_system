//! 新進豬隻隔離期（SOP TU-03-07 §6.3）。
//!
//! - 進場未滿 14 天不得分配到任何計畫，單隻、批次、內部轉讓三條路徑一致。
//! - 飼養計畫（000）同樣受限：先隔離，再進入飼養或試驗計畫。
//! - 只有獸醫師（與管理員）可延後隔離結束日，須填原因並留下稽核；不得早於進場後 14 天。

mod common;

use chrono::{Duration, NaiveDate, Utc};
use common::TestApp;
use erp_backend::constants::{ROLE_EXPERIMENT_STAFF, ROLE_VET};
use erp_backend::services::AuthService;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const PASSWORD: &str = "Quarantine$Pw1";

/// 台灣今天往前 `n` 天
fn days_ago(n: i64) -> NaiveDate {
    (Utc::now() + Duration::hours(8)).date_naive() - Duration::days(n)
}

async fn seed_user(app: &TestApp, role: &str) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!("quar-{}@test.local", &id.simple().to_string()[..12]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, $3, $4, true, true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(format!("quarantine {role}"))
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
    (id, token)
}

async fn seed_animal(app: &TestApp, status: &str, entry_date: NaiveDate) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO animals (id, ear_tag, status, breed, gender, entry_date)
           VALUES ($1, $2, $3::animal_status, 'miniature', 'male', $4)"#,
    )
    .bind(id)
    .bind(format!("Q{}", &id.simple().to_string()[..7]))
    .bind(status)
    .bind(entry_date)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

async fn new_plan(app: &TestApp) -> String {
    let iacuc_no = format!("QR-{}", &Uuid::new_v4().simple().to_string()[..12]);
    common::ensure_approved_protocol(app, &iacuc_no).await;
    iacuc_no
}

async fn animal_status(app: &TestApp, id: Uuid) -> String {
    sqlx::query_scalar("SELECT status::text FROM animals WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query status")
}

async fn assign(app: &TestApp, token: &str, id: Uuid, body: Value) -> (u16, String) {
    let res = app
        .auth_put(&format!("/api/v1/animals/{id}"), &body, token)
        .await;
    (res.status().as_u16(), res.text().await.unwrap_or_default())
}

#[tokio::test]
#[serial]
async fn single_assignment_waits_for_day_fourteen() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let body = json!({"status": "in_experiment", "iacuc_no": plan});

    let early = seed_animal(&app, "unassigned", days_ago(13)).await;
    let (status, text) = assign(&app, &admin, early, body.clone()).await;
    assert_eq!(status, 400, "{text}");
    assert!(text.contains("隔離期"), "{text}");
    assert_eq!(animal_status(&app, early).await, "unassigned");

    let ready = seed_animal(&app, "unassigned", days_ago(14)).await;
    let (status, text) = assign(&app, &admin, ready, body).await;
    assert_eq!(status, 200, "滿 14 天當天應可分配：{text}");
}

/// 補登過去的分配時，以填寫的分配日判斷，不是以今天判斷。
#[tokio::test]
#[serial]
async fn backdated_assignment_is_judged_by_its_own_date() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", days_ago(60)).await;

    for (date, expected) in [(days_ago(50), 400), (days_ago(46), 200)] {
        let body = json!({"status": "in_experiment", "iacuc_no": plan, "experiment_date": date});
        let (status, text) = assign(&app, &admin, id, body).await;
        assert_eq!(status, expected, "分配日 {date}：{text}");
    }
}

#[tokio::test]
#[serial]
async fn batch_is_rejected_as_a_whole_and_lists_blocked_ear_tags() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let ready = seed_animal(&app, "unassigned", days_ago(30)).await;
    let early = seed_animal(&app, "unassigned", days_ago(3)).await;
    let ear_tag: String = sqlx::query_scalar("SELECT ear_tag FROM animals WHERE id = $1")
        .bind(early)
        .fetch_one(&app.db_pool)
        .await
        .expect("ear tag");

    let res = app
        .auth_post(
            "/api/v1/animals/batch/assign",
            &json!({"animal_ids": [ready, early], "iacuc_no": plan}),
            &admin,
        )
        .await;
    assert_eq!(res.status(), 400);
    let text = res.text().await.unwrap_or_default();
    assert!(text.contains(&ear_tag), "{text}");
    assert_eq!(animal_status(&app, ready).await, "unassigned");

    let res = app
        .auth_post(
            "/api/v1/animals/batch/assign",
            &json!({"animal_ids": [ready], "iacuc_no": plan}),
            &admin,
        )
        .await;
    assert_eq!(res.status(), 200);
    assert_eq!(animal_status(&app, ready).await, "in_experiment");
}

#[tokio::test]
#[serial]
async fn breeding_plan_also_waits_for_quarantine() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    // 測試庫可能已有 000 計畫（protocol_no 唯一），先讓出編號
    sqlx::query(
        "UPDATE protocols SET protocol_no = 'OLD-' || left(id::text, 8) WHERE protocol_no = '000'",
    )
    .execute(&app.db_pool)
    .await
    .expect("free 000");
    sqlx::query("UPDATE protocols SET protocol_no = '000' WHERE iacuc_no = $1")
        .bind(&plan)
        .execute(&app.db_pool)
        .await
        .expect("mark breeding plan");

    let id = seed_animal(&app, "unassigned", days_ago(0)).await;
    let body = json!({"status": "in_experiment", "iacuc_no": plan});
    let (status, text) = assign(&app, &admin, id, body).await;
    assert_eq!(status, 400, "未滿隔離期也不得進入飼養計畫：{text}");
    assert!(text.contains("隔離期"), "{text}");

    // 只填計畫編號、不改狀態，同樣算進入計畫
    let (status, text) = assign(&app, &admin, id, json!({"iacuc_no": plan})).await;
    assert_eq!(status, 400, "只填計畫編號不得繞過隔離期：{text}");
    assert!(text.contains("隔離期"), "{text}");

    let ready = seed_animal(&app, "unassigned", days_ago(14)).await;
    let body = json!({"status": "in_experiment", "iacuc_no": plan});
    let (status, text) = assign(&app, &admin, ready, body).await;
    assert_eq!(status, 200, "滿隔離期後可進入飼養計畫：{text}");
}

#[tokio::test]
#[serial]
async fn only_vet_can_extend_end_date_with_reason_and_audit() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let (_, vet) = seed_user(&app, ROLE_VET).await;
    let (_, staff) = seed_user(&app, ROLE_EXPERIMENT_STAFF).await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", days_ago(5)).await;
    let url = format!("/api/v1/animals/{id}/quarantine-end");
    let extend = json!({"end_date": days_ago(-12), "reason": "下痢，延長觀察"});

    let animal: Value = app
        .auth_get(&format!("/api/v1/animals/{id}"), &admin)
        .await
        .json()
        .await
        .expect("animal json");
    assert_eq!(animal["quarantine_until"], json!(days_ago(-9)), "{animal}");

    assert_eq!(app.auth_put(&url, &extend, &staff).await.status(), 403);
    let blank = json!({"end_date": days_ago(-12), "reason": "  "});
    assert!(app
        .auth_put(&url, &blank, &vet)
        .await
        .status()
        .is_client_error());
    // 進場後第 13 天：差一天也不行
    let early = json!({"end_date": days_ago(-8), "reason": "健康檢查正常，試驗排程提前"});
    assert!(app
        .auth_put(&url, &early, &vet)
        .await
        .status()
        .is_client_error());

    let res = app.auth_put(&url, &extend, &vet).await;
    assert_eq!(res.status(), 200);
    let logged: Value = sqlx::query_scalar(
        "SELECT after_data FROM user_activity_logs WHERE entity_id = $1 AND event_type = 'ANIMAL_QUARANTINE_END_SET'",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("調整必須留下一筆稽核");
    assert_eq!(logged["reason"], "下痢，延長觀察", "{logged}");

    let body = json!({"status": "in_experiment", "iacuc_no": plan});
    let (status, text) = assign(&app, &admin, id, body).await;
    assert_eq!(status, 400, "延後後仍在隔離期：{text}");
}

/// 規則改變前已提前的日期（或事後更正進場日）不再有效，仍要滿 14 天。
#[tokio::test]
#[serial]
async fn stored_early_end_date_does_not_shorten_quarantine() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", days_ago(5)).await;
    sqlx::query("UPDATE animals SET quarantine_end_date = $2 WHERE id = $1")
        .bind(id)
        .bind(days_ago(1))
        .execute(&app.db_pool)
        .await
        .expect("set early end date");

    let animal: Value = app
        .auth_get(&format!("/api/v1/animals/{id}"), &admin)
        .await
        .json()
        .await
        .expect("animal json");
    assert_eq!(animal["quarantine_until"], json!(days_ago(-9)), "{animal}");
    let body = json!({"status": "in_experiment", "iacuc_no": plan});
    let (status, text) = assign(&app, &admin, id, body).await;
    assert_eq!(status, 400, "{text}");
}

/// 延後同樣有效：已滿 14 天但獸醫師延後者不可分配。
#[tokio::test]
#[serial]
async fn vet_can_extend_quarantine() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let (_, vet) = seed_user(&app, ROLE_VET).await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", days_ago(20)).await;

    let extend = json!({"end_date": days_ago(-7), "reason": "下痢，延長觀察"});
    let res = app
        .auth_put(
            &format!("/api/v1/animals/{id}/quarantine-end"),
            &extend,
            &vet,
        )
        .await;
    assert_eq!(res.status(), 200);
    let body = json!({"status": "in_experiment", "iacuc_no": plan});
    let (status, text) = assign(&app, &admin, id, body).await;
    assert_eq!(status, 400, "{text}");
}

/// 內部轉讓也是進入試驗計畫，不得用來略過隔離期。
#[tokio::test]
#[serial]
async fn internal_transfer_cannot_bypass_quarantine() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let (user_id, _) = seed_user(&app, ROLE_VET).await;
    let from = new_plan(&app).await;
    let to = new_plan(&app).await;
    let id = seed_animal(&app, "completed", days_ago(2)).await;
    let transfer_id = Uuid::new_v4();
    sqlx::query("UPDATE animals SET iacuc_no = $2 WHERE id = $1")
        .bind(id)
        .bind(&from)
        .execute(&app.db_pool)
        .await
        .expect("set plan");
    sqlx::query(
        r#"INSERT INTO animal_transfers
             (id, animal_id, from_iacuc_no, to_iacuc_no, status, transfer_type, reason, initiated_by)
           VALUES ($1, $2, $3, $4, 'pi_approved', 'internal', '隔離期測試', $5)"#,
    )
    .bind(transfer_id)
    .bind(id)
    .bind(&from)
    .bind(&to)
    .bind(user_id)
    .execute(&app.db_pool)
    .await
    .expect("insert transfer");

    let res = app
        .auth_post(
            &format!("/api/v1/transfers/{transfer_id}/complete"),
            &json!({}),
            &admin,
        )
        .await;
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    assert_eq!(status, 400, "{text}");
    assert!(text.contains("隔離期"), "{text}");
    assert_eq!(animal_status(&app, id).await, "completed");
}
