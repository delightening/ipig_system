//! 轉入計畫的 PI 沒有這隻動物的存取權（動物仍屬轉出計畫），但仍是可簽署轉讓的一方：
//! 簽章與「同意」必須用同一判準，不能簽得了名卻按不了同意。
//!
//! 獨立成檔：登入端點限流以測試執行檔為單位計次，`api_animal_transfer_sod.rs` 已接近上限。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::ROLE_PI;

async fn seed_protocol(app: &TestApp, pi_id: Uuid) -> String {
    let id = Uuid::new_v4();
    let no = format!("RP-{}", &id.to_string()[..8]);
    sqlx::query(
        r#"INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by)
           VALUES ($1, $2, $2, '轉入 PI 測試計畫', 'APPROVED'::protocol_status, $3, $3)"#,
    )
    .bind(id)
    .bind(&no)
    .bind(pi_id)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    no
}

#[tokio::test]
#[serial]
async fn receiving_pi_can_approve_but_gains_no_animal_access() {
    let app = TestApp::spawn().await;
    let owner: Uuid = sqlx::query_scalar("SELECT id FROM users ORDER BY created_at LIMIT 1")
        .fetch_one(&app.db_pool)
        .await
        .expect("existing user");
    let token = app.login_new_user_with_role("receiver", ROLE_PI).await;
    let me: serde_json::Value = TestApp::json(app.auth_get("/api/v1/me", &token).await).await;
    let receiver: Uuid = me["id"].as_str().expect("me.id").parse().expect("uuid");

    let from_no = seed_protocol(&app, owner).await;
    let to_no = seed_protocol(&app, receiver).await;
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
        r#"INSERT INTO animal_transfers (animal_id, from_iacuc_no, to_iacuc_no, status, initiated_by, reason)
           VALUES ($1, $2, $3, 'plan_assigned', $4, '測試') RETURNING id"#,
    )
    .bind(animal_id)
    .bind(&from_no)
    .bind(&to_no)
    .bind(owner)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert transfer");

    let res = app
        .auth_post(
            &format!("/api/v1/transfers/{transfer_id}/approve"),
            &serde_json::json!({}),
            &token,
        )
        .await;
    assert!(
        res.status().is_success(),
        "轉入 PI 應可同意，實得 {}",
        res.status()
    );

    let res = app
        .auth_get(&format!("/api/v1/animals/{animal_id}"), &token)
        .await;
    assert_eq!(res.status(), 403, "不得因此取得動物的讀取權");
}
