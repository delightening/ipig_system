//! R71-1 動物欄位修正核准：交易原子性 + 稽核軌跡回歸測試。
//!
//! 修復前：`review` 核准直改動物身分欄位（`apply_correction`）卻無 tx、無 audit、
//! 無 FOR UPDATE，權限用 `is_admin()` 硬編碼。本測試斷言：
//! - 核准後動物身分欄位確實更新
//! - 核准留下 `FIELD_CORRECTION_APPROVE` 稽核（修復前完全沒有）
//! - 拒絕不改動物欄位

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

/// 種一個 staff 帳號當 animals.created_by FK。
async fn seed_user(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password)
           VALUES ($1, $2, 'fake', 'fc requester', true, false)"#,
    )
    .bind(id)
    .bind(format!("fc-{}@test.local", &Uuid::new_v4().to_string()[..8]))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    id
}

/// 種一隻耳號 001 的動物。
async fn seed_animal(app: &TestApp, created_by: Uuid) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO animals (id, ear_tag, breed, gender, entry_date, created_by)
           VALUES ($1, '001', 'miniature', 'male', '2026-01-01', $2)"#,
    )
    .bind(id)
    .bind(created_by)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

async fn fc_approve_audit_count(app: &TestApp, animal_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_activity_logs \
         WHERE event_type = 'FIELD_CORRECTION_APPROVE' AND entity_type = 'animal' AND entity_id = $1",
    )
    .bind(animal_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count FIELD_CORRECTION_APPROVE audit")
}

async fn create_field_correction(
    app: &TestApp,
    animal_id: Uuid,
    field_name: &str,
    new_value: &str,
    token: &str,
) -> String {
    let res = app
        .auth_post(
            &format!("/api/v1/animals/{animal_id}/field-corrections"),
            &serde_json::json!({ "field_name": field_name, "new_value": new_value, "reason": "建檔誤植" }),
            token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 200, "建立修正申請應成功");
    let body: serde_json::Value = res.json().await.expect("parse create body");
    body["id"].as_str().expect("request id").to_string()
}

async fn create_correction(app: &TestApp, animal_id: Uuid, new_value: &str, token: &str) -> String {
    create_field_correction(app, animal_id, "ear_tag", new_value, token).await
}

// ── 核准：動物欄位更新 + 留稽核 ──
#[tokio::test]
#[serial]
async fn approve_field_correction_changes_animal_and_writes_audit() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    // 申請人與核准人必須是不同人（職責分離）
    let requester = app.login_new_user_with_role("fc-req", "admin").await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    let request_id = create_correction(&app, aid, "002", &requester).await;

    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": true }),
            &token,
        )
        .await;
    assert_eq!(review.status().as_u16(), 200, "核准應成功");

    let ear_tag: String = sqlx::query_scalar("SELECT ear_tag FROM animals WHERE id = $1")
        .bind(aid)
        .fetch_one(&app.db_pool)
        .await
        .expect("fetch ear_tag");
    assert_eq!(ear_tag, "002", "核准後動物耳號應更新為 002");

    assert_eq!(
        fc_approve_audit_count(&app, aid).await,
        1,
        "核准動物欄位修正必須留下一筆 FIELD_CORRECTION_APPROVE 稽核（修復前完全沒有）"
    );
}

// ── 進場日期可申請修正（migration 025 放寬 chk_field_name）──
//
// 動物走 API 建立（才會自動寫入初始體重紀錄）。要釘住：
// - 申請記下舊值、核准後動物的進場日期更新、留稽核
// - 進場日期往前改時，初始體重紀錄的量測日**不連動**（使用者 2026-11-12 裁定）
#[tokio::test]
#[serial]
async fn approve_entry_date_correction_changes_animal_but_not_initial_weight() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    let created = common::create_animal_with_free_ear_tag(&app, &token, |ear_tag| {
        serde_json::json!({
            "ear_tag": ear_tag,
            "gender": "male",
            "breed": "minipig",
            "entry_date": "2026-07-13",
            "entry_weight": 25.5,
            "pen_location": "A-01",
            "force_create": true,
        })
    })
    .await;
    let aid = Uuid::parse_str(created["id"].as_str().expect("animal id")).expect("uuid");

    let weight_date_before: String =
        sqlx::query_scalar("SELECT measure_date::text FROM animal_weights WHERE animal_id = $1")
            .bind(aid)
            .fetch_one(&app.db_pool)
            .await
            .expect("建立動物時應自動寫入一筆初始體重");
    assert_eq!(weight_date_before, "2026-07-13");

    let requester = app.login_new_user_with_role("fc-req", "admin").await;
    let request_id =
        create_field_correction(&app, aid, "entry_date", "2026-07-01", &requester).await;

    let old_value: Option<String> =
        sqlx::query_scalar("SELECT old_value FROM animal_field_correction_requests WHERE id = $1")
            .bind(Uuid::parse_str(&request_id).expect("request uuid"))
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch old_value");
    assert_eq!(
        old_value.as_deref(),
        Some("2026-07-13"),
        "申請應記下修正前的進場日期"
    );

    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": true }),
            &token,
        )
        .await;
    assert_eq!(review.status().as_u16(), 200, "核准應成功");

    let entry_date: String =
        sqlx::query_scalar("SELECT entry_date::text FROM animals WHERE id = $1")
            .bind(aid)
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch entry_date");
    assert_eq!(entry_date, "2026-07-01", "核准後動物進場日期應更新");

    let weight_date_after: String =
        sqlx::query_scalar("SELECT measure_date::text FROM animal_weights WHERE animal_id = $1")
            .bind(aid)
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch weight date");
    assert_eq!(
        weight_date_after, "2026-07-13",
        "初始體重紀錄的量測日不應被連動修改"
    );

    assert_eq!(
        fc_approve_audit_count(&app, aid).await,
        1,
        "核准必須留下稽核"
    );
}

#[tokio::test]
#[serial]
async fn entry_date_correction_rejects_bad_format() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    let res = app
        .auth_post(
            &format!("/api/v1/animals/{aid}/field-corrections"),
            &serde_json::json!({ "field_name": "entry_date", "new_value": "01/05/2026", "reason": "建檔誤植" }),
            &token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 400, "日期格式不對應回 400");
    let text = res.text().await.unwrap_or_default();
    assert!(
        text.contains("進場日期格式"),
        "錯誤訊息應說明原因，實際 {text}"
    );
}

// ── 拒絕：不改動物欄位 ──
#[tokio::test]
#[serial]
async fn reject_field_correction_keeps_animal_unchanged() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    let request_id = create_correction(&app, aid, "099", &token).await;

    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": false, "reject_reason": "不予更正" }),
            &token,
        )
        .await;
    assert_eq!(review.status().as_u16(), 200, "拒絕應成功");

    let ear_tag: String = sqlx::query_scalar("SELECT ear_tag FROM animals WHERE id = $1")
        .bind(aid)
        .fetch_one(&app.db_pool)
        .await
        .expect("fetch ear_tag");
    assert_eq!(ear_tag, "001", "拒絕不應改動物耳號");
}

// ── 職責分離：申請人不可核准自己的申請 ──
#[tokio::test]
#[serial]
async fn requester_cannot_approve_own_request() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    // 同一個帳號申請又想核准
    let request_id = create_correction(&app, aid, "002", &token).await;
    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": true }),
            &token,
        )
        .await;
    assert_eq!(
        review.status().as_u16(),
        403,
        "申請人核准自己的申請應回 403"
    );

    let ear_tag: String = sqlx::query_scalar("SELECT ear_tag FROM animals WHERE id = $1")
        .bind(aid)
        .fetch_one(&app.db_pool)
        .await
        .expect("fetch ear_tag");
    assert_eq!(ear_tag, "001", "被擋下的核准不應改動物耳號");
    let status: String =
        sqlx::query_scalar("SELECT status FROM animal_field_correction_requests WHERE id = $1")
            .bind(Uuid::parse_str(&request_id).expect("request uuid"))
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch request status");
    assert_eq!(status, "pending", "被擋下的核准不應改變申請狀態");
    assert_eq!(
        fc_approve_audit_count(&app, aid).await,
        0,
        "沒有核准就不該有核准稽核"
    );
}

#[tokio::test]
#[serial]
async fn requester_can_withdraw_own_request_by_rejecting() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    let request_id = create_correction(&app, aid, "002", &token).await;
    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": false, "reject_reason": "撤回" }),
            &token,
        )
        .await;
    assert_eq!(
        review.status().as_u16(),
        200,
        "申請人拒絕（撤回）自己的申請不受限"
    );
}

// ── 進場日期的合理性 ──

/// 走 API 建立動物（會自動寫入一筆初始體重，量測日 = 進場日），回傳動物 id。
async fn create_animal_via_api(app: &TestApp, token: &str, birth_date: Option<&str>) -> Uuid {
    let created = common::create_animal_with_free_ear_tag(app, token, |ear_tag| {
        let mut body = serde_json::json!({
            "ear_tag": ear_tag,
            "gender": "male",
            "breed": "minipig",
            "entry_date": "2026-07-13",
            "entry_weight": 25.5,
            "pen_location": "A-01",
            "force_create": true,
        });
        if let Some(birth) = birth_date {
            body["birth_date"] = serde_json::json!(birth);
        }
        body
    })
    .await;
    Uuid::parse_str(created["id"].as_str().expect("animal id")).expect("uuid")
}

async fn post_entry_date_request(
    app: &TestApp,
    animal_id: Uuid,
    new_value: &str,
    token: &str,
) -> (u16, String) {
    let res = app
        .auth_post(
            &format!("/api/v1/animals/{animal_id}/field-corrections"),
            &serde_json::json!({ "field_name": "entry_date", "new_value": new_value, "reason": "建檔誤植" }),
            token,
        )
        .await;
    let status = res.status().as_u16();
    (status, res.text().await.unwrap_or_default())
}

#[tokio::test]
#[serial]
async fn entry_date_correction_rejects_future_date() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let aid = create_animal_via_api(&app, &token, None).await;

    let (status, body) = post_entry_date_request(&app, aid, "2099-01-01", &token).await;
    assert_eq!(status, 400, "未來日期應回 400，實際 {body}");
    assert!(
        body.contains("不可晚於今日"),
        "錯誤訊息應說明原因，實際 {body}"
    );
}

#[tokio::test]
#[serial]
async fn entry_date_correction_rejects_date_before_birth() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let aid = create_animal_via_api(&app, &token, Some("2026-05-10")).await;

    let (status, body) = post_entry_date_request(&app, aid, "2026-05-09", &token).await;
    assert_eq!(status, 400, "早於出生日期應回 400，實際 {body}");
    assert!(
        body.contains("不可早於出生日期"),
        "錯誤訊息應說明原因，實際 {body}"
    );

    // 出生當天進場允許
    let (ok_status, ok_body) = post_entry_date_request(&app, aid, "2026-05-10", &token).await;
    assert_eq!(ok_status, 200, "出生當天進場應允許，實際 {ok_body}");
}

#[tokio::test]
#[serial]
async fn entry_date_correction_moves_only_a_lone_initial_weight() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let requester = app.login_new_user_with_role("fc-req", "admin").await;
    // 初始體重紀錄的量測日 = 2026-07-13
    let aid = create_animal_via_api(&app, &token, None).await;
    let approve = async |request_id: &str| {
        app.auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": true }),
            &token,
        )
        .await
        .status()
        .as_u16()
    };
    let dates = async || -> (String, Vec<String>) {
        sqlx::query_as(
            "SELECT entry_date::text, ARRAY(SELECT measure_date::text FROM animal_weights \
             WHERE animal_id = $1 ORDER BY measure_date) FROM animals WHERE id = $1",
        )
        .bind(aid)
        .fetch_one(&app.db_pool)
        .await
        .expect("dates")
    };

    // 進場前在來源牧場施打的補鐵不算較早的紀錄，也不會被改日期
    sqlx::query(
        "INSERT INTO animal_vaccinations (animal_id, administered_date, deworming_dose) \
         VALUES ($1, '2026-07-14', 'IRON')",
    )
    .bind(aid)
    .execute(&app.db_pool)
    .await
    .expect("insert iron");

    // 只有建檔體重較早：可以申請，核准後體重日期一併更正並留稽核
    let request_id =
        create_field_correction(&app, aid, "entry_date", "2026-07-15", &requester).await;
    assert_eq!(dates().await.1, ["2026-07-13"], "核准前不應改動體重");
    assert_eq!(approve(&request_id).await, 200);
    assert_eq!(
        dates().await,
        ("2026-07-15".into(), vec!["2026-07-15".into()])
    );
    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_activity_logs WHERE event_type = 'WEIGHT_UPDATE' \
         AND entity_id = (SELECT id FROM animal_weights WHERE animal_id = $1)",
    )
    .bind(aid)
    .fetch_one(&app.db_pool)
    .await
    .expect("weight audit");
    assert_eq!(audits, 1, "體重日期的變更必須留稽核");
    let iron: String = sqlx::query_scalar(
        "SELECT administered_date::text FROM animal_vaccinations WHERE animal_id = $1",
    )
    .bind(aid)
    .fetch_one(&app.db_pool)
    .await
    .expect("iron date");
    assert_eq!(iron, "2026-07-14", "施打日期不應改動");

    // 申請後又多一筆較早的紀錄，成為兩筆：核准與新申請都擋下，資料不變
    let request_id =
        create_field_correction(&app, aid, "entry_date", "2026-07-20", &requester).await;
    sqlx::query(
        "INSERT INTO animal_weights (animal_id, measure_date, weight) \
         VALUES ($1, '2026-07-18', 26.0)",
    )
    .bind(aid)
    .execute(&app.db_pool)
    .await
    .expect("second weight");
    assert_eq!(approve(&request_id).await, 400, "核准時應重驗並擋下");
    let (status, body) = post_entry_date_request(&app, aid, "2026-07-20", &token).await;
    assert_eq!(status, 400, "有兩筆較早的紀錄應回 400，實際 {body}");
    assert!(
        body.contains("最早日期（2026-07-15）"),
        "錯誤訊息應說明原因，實際 {body}"
    );
    assert_eq!(
        dates().await,
        (
            "2026-07-15".into(),
            vec!["2026-07-15".into(), "2026-07-18".into()]
        )
    );

    // 唯一較早的紀錄不是建檔體重（日期與進場日期不同）：不可自動改，擋下
    sqlx::query("DELETE FROM animal_weights WHERE animal_id = $1 AND measure_date = '2026-07-15'")
        .bind(aid)
        .execute(&app.db_pool)
        .await
        .expect("remove initial weight");
    let (status, body) = post_entry_date_request(&app, aid, "2026-07-20", &token).await;
    assert_eq!(status, 400, "實際量測的體重不可自動改日期，實際 {body}");
}

#[tokio::test]
#[serial]
async fn approval_revalidates_entry_date_against_records_added_after_request() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let requester = app.login_new_user_with_role("fc-req", "admin").await;
    let aid = create_animal_via_api(&app, &token, None).await;

    // 申請當下合理（2026-07-05 早於初始體重 2026-07-13）
    let request_id =
        create_field_correction(&app, aid, "entry_date", "2026-07-05", &requester).await;

    // 申請之後，動物多了一筆更早的紀錄
    sqlx::query(
        "INSERT INTO animal_weights (animal_id, measure_date, weight) \
         VALUES ($1, '2026-07-02', 24.0)",
    )
    .bind(aid)
    .execute(&app.db_pool)
    .await
    .expect("insert earlier weight");

    let review = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": true }),
            &token,
        )
        .await;
    assert_eq!(review.status().as_u16(), 400, "核准時應重驗並擋下");

    let entry_date: String =
        sqlx::query_scalar("SELECT entry_date::text FROM animals WHERE id = $1")
            .bind(aid)
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch entry_date");
    assert_eq!(entry_date, "2026-07-13", "被擋下的核准不應改進場日期");
}

// ── 實驗日期不可是未來日期（#222 審查發現）──
#[tokio::test]
#[serial]
async fn update_rejects_future_experiment_date_but_allows_past() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let aid = create_animal_via_api(&app, &token, None).await;

    let future = app
        .auth_put(
            &format!("/api/v1/animals/{aid}"),
            &serde_json::json!({ "experiment_date": "2099-01-01" }),
            &token,
        )
        .await;
    assert_eq!(future.status().as_u16(), 400, "未來的實驗日期應回 400");

    let past = app
        .auth_put(
            &format!("/api/v1/animals/{aid}"),
            &serde_json::json!({ "experiment_date": "2026-07-20" }),
            &token,
        )
        .await;
    assert_eq!(
        past.status().as_u16(),
        200,
        "過去的實驗日期（補登）應允許，body={:?}",
        past.text().await
    );
}

// ── 待處理清單：送出即出現在審核人的待辦，審完即消失 ──

/// 某人「待處理」清單裡關於這筆申請的待辦數（條件同 `?entry=todo`）。
async fn pending_todo_count(app: &TestApp, token: &str, request_id: &str) -> usize {
    let res = app
        .auth_get("/api/v1/notifications?entry=todo&per_page=100", token)
        .await;
    assert_eq!(res.status().as_u16(), 200, "讀取待處理清單應成功");
    let body: serde_json::Value = res.json().await.expect("parse todo list");
    body["data"]
        .as_array()
        .expect("data array")
        .iter()
        .filter(|n| {
            n["related_entity_type"] == "animal_field_correction"
                && n["related_entity_id"] == request_id
        })
        .count()
}

async fn review_correction(app: &TestApp, request_id: &str, approved: bool, token: &str) {
    let res = app
        .auth_post(
            &format!("/api/v1/animals/animal-field-corrections/{request_id}/review"),
            &serde_json::json!({ "approved": approved, "reject_reason": "測試" }),
            token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 200, "審核應成功");
}

#[tokio::test]
#[serial]
async fn pending_correction_is_a_todo_for_reviewers_until_reviewed() {
    let app = TestApp::spawn().await;
    let reviewer = app.login_as_admin().await;
    let requester = app.login_new_user_with_role("fc-req", "admin").await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;

    for approved in [true, false] {
        let request_id = create_correction(&app, aid, "003", &requester).await;
        assert_eq!(
            pending_todo_count(&app, &reviewer, &request_id).await,
            1,
            "待審申請應出現在審核人的待處理清單"
        );
        assert_eq!(
            pending_todo_count(&app, &requester, &request_id).await,
            0,
            "申請人不可自核，不應收到自己的待辦"
        );

        review_correction(&app, &request_id, approved, &reviewer).await;
        assert_eq!(
            pending_todo_count(&app, &reviewer, &request_id).await,
            0,
            "審核後（approved={approved}）待辦應消失"
        );
    }
}

/// 接上待辦之前就已送出的申請沒有待辦，由每日排程補上；重跑不可重複。
#[tokio::test]
#[serial]
async fn sync_backfills_todo_for_requests_created_before_the_hook() {
    let app = TestApp::spawn().await;
    let reviewer = app.login_as_admin().await;
    let u = seed_user(&app).await;
    let aid = seed_animal(&app, u).await;
    let request_id: Uuid = sqlx::query_scalar(
        "INSERT INTO animal_field_correction_requests \
             (animal_id, field_name, old_value, new_value, reason, requested_by) \
         VALUES ($1, 'ear_tag', '001', '004', '測試', $2) RETURNING id",
    )
    .bind(aid)
    .bind(u)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert pending request");
    let request_id = request_id.to_string();
    assert_eq!(pending_todo_count(&app, &reviewer, &request_id).await, 0);

    let svc = erp_backend::services::NotificationService::new(app.db_pool.clone());
    for _ in 0..2 {
        svc.sync_pending_field_corrections().await.expect("sync");
        assert_eq!(pending_todo_count(&app, &reviewer, &request_id).await, 1);
    }
}
