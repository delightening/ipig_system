//! 更正誤登離場：誤登犧牲的動物經一人申請、另一人核准後回到在場狀態。

mod common;

use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const REASON: &str = "補登有誤，現場確認動物仍在欄內";

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iPig$ecure1".to_string())
}

struct Seed {
    animal: Uuid,
    sacrifice: Uuid,
    observation: Uuid,
    old_pen: Uuid,
    new_pen: Uuid,
    new_pen_code: String,
}

/// 一隻被誤登犧牲的動物：狀態 euthanized、pen_id 留在舊欄、有未簽章的犧牲紀錄與觀察紀錄。
async fn seed(app: &TestApp, new_pen_capacity: i32) -> Seed {
    let (zone_id, _) = common::ensure_fixture_pen(&app.db_pool).await;
    let user: Uuid = sqlx::query_scalar("SELECT id FROM users LIMIT 1")
        .fetch_one(&app.db_pool)
        .await
        .expect("any user");
    let mut pens = Vec::new();
    for capacity in [8, new_pen_capacity] {
        let id = Uuid::new_v4();
        let code = format!("X{}", id.simple().to_string()[..8].to_uppercase());
        sqlx::query(
            "INSERT INTO pens (id, zone_id, code, capacity, current_count) VALUES ($1,$2,$3,$4,0)",
        )
        .bind(id)
        .bind(zone_id)
        .bind(&code)
        .bind(capacity)
        .execute(&app.db_pool)
        .await
        .expect("insert pen");
        pens.push((id, code));
    }
    let animal = insert_animal(app, user, pens[0].0, "euthanized", "PIG-TEST-EXIT").await;
    let sacrifice: Uuid = sqlx::query_scalar(
        "INSERT INTO animal_sacrifices (animal_id, sacrifice_date, method_other, confirmed_sacrifice, created_by) \
         VALUES ($1, '2026-07-17', '原始方式', true, $2) RETURNING id",
    )
    .bind(animal)
    .bind(user)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert sacrifice");
    let observation = insert_observation(app, animal, user).await;
    let (new_pen, new_pen_code) = pens.remove(1);
    Seed {
        animal,
        sacrifice,
        observation,
        old_pen: pens[0].0,
        new_pen,
        new_pen_code,
    }
}

async fn insert_animal(app: &TestApp, user: Uuid, pen: Uuid, status: &str, iacuc: &str) -> Uuid {
    // 生日隨機化：同耳號同生日的在場動物會擋下更正，測試之間不可互相干擾。
    let id = Uuid::new_v4();
    let days = (id.as_u128() % 9000) as i32;
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, breed, gender, birth_date, entry_date, entry_weight, \
                              status, pen_id, iacuc_no, created_by) \
         VALUES ($1, '215', 'miniature', 'male', DATE '2000-01-01' + $2, '2025-07-08', 20, \
                 $3::animal_status, $4, $5, $6)",
    )
    .bind(id)
    .bind(days)
    .bind(status)
    .bind(pen)
    .bind(iacuc)
    .bind(user)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

async fn insert_observation(app: &TestApp, animal: Uuid, user: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO animal_observations (animal_id, event_date, record_type, content, remark, created_by) \
         VALUES ($1, '2026-07-17', 'observation', '長期未達實驗需求', '原備註', $2) RETURNING id",
    )
    .bind(animal)
    .bind(user)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert observation")
}

async fn request(app: &TestApp, s: &Seed, status: &str, token: &str) -> (u16, Value) {
    let res = app
        .auth_post(
            &format!("/api/v1/animals/{}/field-corrections", s.animal),
            &json!({
                "field_name": "exit_status",
                "new_value": status,
                "reason": REASON,
                "exit_status": {
                    "pen_location": s.new_pen_code,
                    "observation_ids": [s.observation],
                },
            }),
            token,
        )
        .await;
    (
        res.status().as_u16(),
        res.json().await.unwrap_or(Value::Null),
    )
}

async fn approve(app: &TestApp, id: &str, token: &str) -> u16 {
    app.auth_post(
        &format!("/api/v1/animals/animal-field-corrections/{id}/review"),
        &json!({ "approved": true }),
        token,
    )
    .await
    .status()
    .as_u16()
}

async fn animal_state(app: &TestApp, id: Uuid) -> (String, Option<Uuid>, Option<String>) {
    sqlx::query_as("SELECT status::text, pen_id, pen_location FROM animals WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("animal state")
}

#[tokio::test]
#[serial]
async fn approval_restores_animal_and_keeps_original_records() {
    let app = TestApp::spawn().await;
    let approver = app.login_as_admin().await;
    let requester = app.login_new_user_with_role("exit-req", "admin").await;
    let s = seed(&app, 8).await;

    let (code, body) = request(&app, &s, "completed", &requester).await;
    assert_eq!(code, 200, "{body}");
    let id = body["id"].as_str().expect("id").to_string();
    // 核准前不可有任何變動，且同一隻不可重複申請
    assert_eq!(animal_state(&app, s.animal).await.0, "euthanized");
    assert_eq!(request(&app, &s, "completed", &requester).await.0, 409);
    assert_eq!(approve(&app, &id, &requester).await, 403, "申請人不可自核");

    assert_eq!(approve(&app, &id, &approver).await, 200);
    assert_eq!(
        animal_state(&app, s.animal).await,
        (
            "completed".to_string(),
            Some(s.new_pen),
            Some(s.new_pen_code.clone())
        )
    );
    let counts: Vec<i32> =
        sqlx::query_scalar("SELECT current_count FROM pens WHERE id = ANY($1) ORDER BY id = $2")
            .bind([s.old_pen, s.new_pen])
            .bind(s.new_pen)
            .fetch_all(&app.db_pool)
            .await
            .expect("counts");
    assert_eq!(counts, [0, 1]);

    // 有效的犧牲紀錄已不存在，原內容在作廢清單
    let current: Value = app
        .auth_get(
            &format!("/api/v1/animals/{}/sacrifice", s.animal),
            &approver,
        )
        .await
        .json()
        .await
        .expect("sacrifice json");
    assert!(current.is_null(), "{current}");
    let voided: Value = app
        .auth_get(
            &format!("/api/v1/animals/{}/sacrifice/voided", s.animal),
            &approver,
        )
        .await
        .json()
        .await
        .expect("voided json");
    assert_eq!(voided[0]["id"], json!(s.sacrifice));
    assert_eq!(voided[0]["method_other"], "原始方式");
    assert_eq!(voided[0]["void_reason"], REASON);
    assert!(voided[0]["voided_by_name"].is_string());

    let (content, remark): (String, String) =
        sqlx::query_as("SELECT content, remark FROM animal_observations WHERE id = $1")
            .bind(s.observation)
            .fetch_one(&app.db_pool)
            .await
            .expect("observation");
    assert_eq!(content, "長期未達實驗需求");
    assert!(remark.starts_with("原備註\n【更正誤登離場"), "{remark}");

    for (event, entity) in [
        ("FIELD_CORRECTION_APPROVE", s.animal),
        ("SACRIFICE_VOID", s.sacrifice),
        ("OBSERVATION_UPDATE", s.observation),
    ] {
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_activity_logs WHERE event_type = $1 AND entity_id = $2",
        )
        .bind(event)
        .bind(entity)
        .fetch_one(&app.db_pool)
        .await
        .expect("audit count");
        assert_eq!(n, 1, "{event}");
    }

    // 日後真的犧牲時可以正常登記新的一筆
    let res = app
        .auth_post(
            &format!("/api/v1/animals/{}/sacrifice", s.animal),
            &json!({
                "sacrifice_date": "2026-12-26",
                "method_electrocution": false,
                "method_bloodletting": true,
                "confirmed_sacrifice": true,
                "signature": { "password": admin_password() },
            }),
            &approver,
        )
        .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    assert_eq!(animal_state(&app, s.animal).await.0, "euthanized");
}

#[tokio::test]
#[serial]
async fn request_is_rejected_when_death_is_confirmed_or_data_conflicts() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    // 有計畫的動物不可回到未分配；計畫無效時不可回到實驗中
    let s = seed(&app, 8).await;
    assert_eq!(request(&app, &s, "unassigned", &token).await.0, 400);
    assert_eq!(request(&app, &s, "in_experiment", &token).await.0, 400);

    // 已簽章鎖定的犧牲紀錄
    sqlx::query("UPDATE animal_sacrifices SET is_locked = true, locked_at = NOW() WHERE id = $1")
        .bind(s.sacrifice)
        .execute(&app.db_pool)
        .await
        .expect("lock");
    assert_eq!(request(&app, &s, "completed", &token).await.0, 409);

    // 同耳號同生日已有在場動物
    let s = seed(&app, 8).await;
    let user: Uuid = sqlx::query_scalar("SELECT created_by FROM animals WHERE id = $1")
        .bind(s.animal)
        .fetch_one(&app.db_pool)
        .await
        .expect("user");
    let twin = insert_animal(&app, user, s.old_pen, "completed", "PIG-TEST-EXIT").await;
    sqlx::query(
        "UPDATE animals SET birth_date = (SELECT birth_date FROM animals WHERE id = $2) WHERE id = $1",
    )
    .bind(twin)
    .bind(s.animal)
    .execute(&app.db_pool)
    .await
    .expect("twin");
    let (code, body) = request(&app, &s, "completed", &token).await;
    assert!((400..500).contains(&code), "{code} {body}");
    assert!(body.to_string().contains("相同耳號"), "{body}");

    // 別隻動物的觀察紀錄不可註記
    let mut s = seed(&app, 8).await;
    s.observation = insert_observation(&app, twin, user).await;
    assert_eq!(request(&app, &s, "completed", &token).await.0, 400);
}

#[tokio::test]
#[serial]
async fn approval_rechecks_pen_capacity_and_changes_nothing_on_failure() {
    let app = TestApp::spawn().await;
    let approver = app.login_as_admin().await;
    let requester = app.login_new_user_with_role("exit-req", "admin").await;
    let s = seed(&app, 1).await;
    let (code, body) = request(&app, &s, "completed", &requester).await;
    assert_eq!(code, 200, "{body}");

    // 申請後欄位被別隻占滿
    let user: Uuid = sqlx::query_scalar("SELECT created_by FROM animals WHERE id = $1")
        .bind(s.animal)
        .fetch_one(&app.db_pool)
        .await
        .expect("user");
    insert_animal(&app, user, s.new_pen, "completed", "PIG-TEST-EXIT").await;

    let status = approve(&app, body["id"].as_str().expect("id"), &approver).await;
    assert!((400..500).contains(&status), "{status}");
    assert_eq!(animal_state(&app, s.animal).await.0, "euthanized");
    let voided: bool =
        sqlx::query_scalar("SELECT voided_at IS NOT NULL FROM animal_sacrifices WHERE id = $1")
            .bind(s.sacrifice)
            .fetch_one(&app.db_pool)
            .await
            .expect("voided");
    assert!(!voided);
}
