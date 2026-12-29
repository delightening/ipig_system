//! 桌面工作儀表（`GET /api/v1/ai/dashboard`）整合測試。
//!
//! 測試庫沒有 teardown，豬隻數字用「前後差」比對，案子用本次建立的 id 找。

mod common;

use common::TestApp;
use erp_backend::middleware::ai_auth::{generate_api_key, hash_api_key};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

async fn seed_user(app: &TestApp, name: &str, staff: bool) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
         VALUES ($1, $2, 'fake', $3, true, true, false)",
    )
    .bind(id)
    .bind(format!("dash-{id}@test.local"))
    .bind(name)
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    if staff {
        let n = sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = 'EXPERIMENT_STAFF'",
        )
        .bind(id)
        .execute(&app.db_pool)
        .await
        .expect("assign role")
        .rows_affected();
        assert_eq!(n, 1);
    }
    id
}

async fn seed_key(app: &TestApp, owner: Uuid, scopes: Value) -> String {
    let key = generate_api_key();
    sqlx::query(
        "INSERT INTO ai_api_keys (id, name, key_hash, key_prefix, scopes, is_active, created_by, rate_limit_per_minute)
         VALUES ($1, 'dash', $2, $3, $4, true, $5, 60)",
    )
    .bind(Uuid::new_v4())
    .bind(hash_api_key(&key))
    .bind(&key[..12])
    .bind(scopes)
    .bind(owner)
    .execute(&app.db_pool)
    .await
    .expect("insert key");
    key
}

async fn seed_protocol(
    app: &TestApp,
    sd: Option<Uuid>,
    pi: Uuid,
    end_in_days: i32,
    surgery_description: &str,
) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let no = format!("D-{}", &id.to_string()[..8]);
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by,
                                study_director_user_id, end_date, working_content)
         VALUES ($1, $2, $2, 'dash case', 'APPROVED', $3, $3, $4,
                 (now() AT TIME ZONE 'Asia/Taipei')::date + $5, $6)",
    )
    .bind(id)
    .bind(&no)
    .bind(pi)
    .bind(sd)
    .bind(end_in_days)
    .bind(json!({
        "basic": {"sponsor": {"name": " 範例單位 "}, "pi": {"name": " 範例主持人 "}},
        "animals": {"animals": [{"number": 4}, {"number": "2"}]},
        "surgery": {"surgery_description": surgery_description}
    }))
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    (id, no)
}

async fn seed_pig(app: &TestApp, status: &str, iacuc: Option<&str>, entered_days_ago: i32) -> Uuid {
    let id = Uuid::new_v4();
    let tag = common::free_ear_tag(&app.db_pool).await;
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, status, breed, gender, entry_date, iacuc_no)
         VALUES ($1, $2, $3::animal_status, 'miniature', 'male',
                 (now() AT TIME ZONE 'Asia/Taipei')::date - $4, $5)",
    )
    .bind(id)
    .bind(tag)
    .bind(status)
    .bind(entered_days_ago)
    .bind(iacuc)
    .execute(&app.db_pool)
    .await
    .expect("insert pig");
    id
}

async fn dashboard(app: &TestApp, key: &str) -> Value {
    let res = app.auth_get("/api/v1/ai/dashboard", key).await;
    assert_eq!(res.status(), 200);
    TestApp::json(res).await
}

#[tokio::test]
#[serial]
async fn dashboard_reports_pigs_and_cases_per_sd() {
    let app = TestApp::spawn().await;
    let busy = seed_user(&app, "dash busy", true).await;
    let free = seed_user(&app, "dash free", true).await;
    let key = seed_key(&app, busy, json!(["animal.read", "protocol.read"])).await;
    let before = dashboard(&app, &key).await["pigs"].clone();

    let (case_a, no_a) = seed_protocol(&app, Some(busy), free, -3, "切開皮膚").await;
    let (case_b, _) = seed_protocol(&app, None, free, 30, "N/A").await;
    let operated = seed_pig(&app, "in_experiment", Some(&no_a), 60).await;
    seed_pig(&app, "in_experiment", Some(&no_a), 60).await;
    seed_pig(&app, "euthanized", Some(&no_a), 60).await;
    seed_pig(&app, "unassigned", None, 14).await;
    seed_pig(&app, "unassigned", None, 13).await;
    sqlx::query("INSERT INTO animal_surgeries (animal_id, surgery_date, surgery_site) VALUES ($1, CURRENT_DATE, 'x')")
        .bind(operated)
        .execute(&app.db_pool)
        .await
        .expect("insert surgery");

    let after = dashboard(&app, &key).await;
    let delta = |k: &str| {
        after["pigs"][k].as_i64().expect("dashboard shape")
            - before[k].as_i64().expect("dashboard shape")
    };
    assert_eq!(delta("total"), 4, "安樂死的不算在場");
    assert_eq!(delta("in_experiment"), 2);
    assert_eq!(delta("idle"), 1, "滿 14 天當天起可分配");
    assert_eq!(delta("quarantine"), 1);

    let staff = after["staff"].as_array().expect("dashboard shape");
    let row = |id: Uuid| {
        staff
            .iter()
            .find(|s| s["id"] == json!(id))
            .expect("staff row")
    };
    assert_eq!(row(free)["cases"], json!([]), "沒有案子的員工也要列出");
    let a = &row(busy)["cases"][0];
    assert_eq!(a["id"], json!(case_a));
    assert_eq!(
        (&a["pigs_used"], &a["pigs_approved"]),
        (&json!(3), &json!(6))
    );
    assert_eq!(a["stage"], "surgery");
    assert_eq!(a["sponsor_name"], "範例單位");
    assert_eq!(a["pi_name"], "範例主持人");
    assert_eq!(a["overdue_days"], 3);
    let last = staff.last().expect("dashboard shape");
    assert!(last["id"].is_null());
    assert!(last["cases"]
        .as_array()
        .expect("dashboard shape")
        .iter()
        .any(|c| c["id"] == json!(case_b)));
}

/// 不動手術的計畫，表單會在手術欄位填 `N/A`；這類案子有豬在試驗時不該停在「手術」。
#[tokio::test]
#[serial]
async fn case_without_surgery_content_is_running() {
    let app = TestApp::spawn().await;
    let sd = seed_user(&app, "dash no surgery", true).await;
    let key = seed_key(&app, sd, json!(["animal.read", "protocol.read"])).await;
    for (days, description) in [(1, "N/A"), (2, " \n"), (3, "略")] {
        let (_, no) = seed_protocol(&app, Some(sd), sd, days, description).await;
        seed_pig(&app, "in_experiment", Some(&no), 60).await;
    }

    let body = dashboard(&app, &key).await;
    let staff = body["staff"].as_array().expect("dashboard shape");
    let row = staff
        .iter()
        .find(|s| s["id"] == json!(sd))
        .expect("staff row");
    let cases = row["cases"].as_array().expect("dashboard shape");
    assert_eq!(cases.len(), 3);
    for case in cases {
        assert_eq!(case["has_surgery"], false);
        assert_eq!(case["stage"], "running");
    }
}

/// 結案的案子另外列，附結案日（台灣時間），不算進行中。
#[tokio::test]
#[serial]
async fn closed_cases_are_listed_separately_with_closing_date() {
    let app = TestApp::spawn().await;
    let sd = seed_user(&app, "dash closed", true).await;
    let key = seed_key(&app, sd, json!(["animal.read", "protocol.read"])).await;
    seed_protocol(&app, Some(sd), sd, 5, "N/A").await;
    let before = dashboard(&app, &key).await["active_cases"].clone();
    let (closed, _) = seed_protocol(&app, Some(sd), sd, -400, "N/A").await;
    let (undated, _) = seed_protocol(&app, Some(sd), sd, -400, "N/A").await;
    sqlx::query("UPDATE protocols SET status = 'CLOSED' WHERE id = ANY($1)")
        .bind(vec![closed, undated])
        .execute(&app.db_pool)
        .await
        .expect("close");
    // UTC 還在 2025 年，台灣已經是 2026 年
    sqlx::query(
        "INSERT INTO protocol_activities (protocol_id, activity_type, actor_id, created_at)
         VALUES ($1, 'CLOSED', $2, '2025-12-31T17:00:00Z')",
    )
    .bind(closed)
    .bind(sd)
    .execute(&app.db_pool)
    .await
    .expect("insert activity");

    let body = dashboard(&app, &key).await;
    assert_eq!(body["active_cases"], before, "結案的不算進行中");
    let staff = body["staff"].as_array().expect("dashboard shape");
    let row = staff
        .iter()
        .find(|s| s["id"] == json!(sd))
        .expect("staff row");
    assert_eq!(row["cases"].as_array().expect("cases").len(), 1);
    let listed: Vec<_> = row["closed_cases"]
        .as_array()
        .expect("closed cases")
        .iter()
        .map(|c| (c["id"].clone(), c["closed_on"].clone()))
        .collect();
    assert_eq!(
        listed,
        [
            (json!(closed), json!("2026-01-01")),
            (json!(undated), Value::Null)
        ]
    );
}

#[tokio::test]
#[serial]
async fn dashboard_requires_both_scopes() {
    let app = TestApp::spawn().await;
    let owner = seed_user(&app, "dash scope", false).await;
    let key = seed_key(&app, owner, json!(["animal.read"])).await;
    let res = app.auth_get("/api/v1/ai/dashboard", &key).await;
    assert_eq!(res.status(), 403);
}

async fn seed_notification(app: &TestApp, user: Uuid, title: &str, kind: &str, priority: i16) {
    sqlx::query(
        "INSERT INTO notifications (user_id, type, title, related_entity_type, related_entity_id, kind, priority)
         VALUES ($1, 'system_alert', $2, 'leave_request', $3, $4, $5)",
    )
    .bind(user)
    .bind(title)
    .bind(Uuid::new_v4())
    .bind(kind)
    .bind(priority)
    .execute(&app.db_pool)
    .await
    .expect("insert notification");
}

/// 管理員建立 key 時指定待辦對象，儀表只帶出那一位的未完成待辦。
#[tokio::test]
#[serial]
async fn dashboard_shows_todos_of_the_chosen_user_only() {
    let app = TestApp::spawn().await;
    let admin = app.login_as_admin().await;
    let boss = seed_user(&app, "dash boss", false).await;
    let other = seed_user(&app, "dash other", false).await;
    seed_notification(&app, boss, "待我簽核", "action", 1).await;
    seed_notification(&app, boss, "已處理完", "action", 0).await;
    seed_notification(&app, boss, "一般通知", "info", 0).await;
    seed_notification(&app, other, "別人的待辦", "action", 1).await;

    let create = |todo_user: Value| json!({"name": "widget", "todo_user_id": todo_user});
    let res = app
        .auth_post("/api/v1/ai/admin/keys", &create(json!(boss)), &admin)
        .await;
    assert_eq!(res.status(), 201);
    let created: Value = TestApp::json(res).await;
    let key = created["api_key"].as_str().expect("raw key").to_string();

    let todos = dashboard(&app, &key).await["todos"].clone();
    assert_eq!(todos["user_name"], "dash boss");
    assert_eq!(todos["total"], 1);
    assert_eq!(todos["items"].as_array().expect("items").len(), 1);
    assert_eq!(todos["items"][0]["title"], "待我簽核");
    assert_eq!(todos["items"][0]["entity_type"], "leave_request");

    let keys: Value = TestApp::json(app.auth_get("/api/v1/ai/admin/keys", &admin).await).await;
    let listed = keys
        .as_array()
        .expect("key list")
        .iter()
        .find(|k| k["id"] == created["id"])
        .expect("created key");
    assert_eq!(listed["todo_user_name"], "dash boss");

    sqlx::query("UPDATE users SET is_active = false WHERE id = $1")
        .bind(boss)
        .execute(&app.db_pool)
        .await
        .expect("deactivate");
    assert!(
        dashboard(&app, &key).await["todos"].is_null(),
        "停用的帳號不再帶出待辦"
    );
    let res = app
        .auth_post("/api/v1/ai/admin/keys", &create(json!(boss)), &admin)
        .await;
    assert!(res.status().is_client_error(), "不能指定停用的帳號");
}

/// 沒有指定對象的 key（含這次更新前建立的）不能帶出任何人的待辦。
#[tokio::test]
#[serial]
async fn dashboard_without_todo_user_has_no_todos() {
    let app = TestApp::spawn().await;
    let owner = seed_user(&app, "dash no todo", false).await;
    seed_notification(&app, owner, "建立者的待辦", "action", 1).await;
    let key = seed_key(&app, owner, json!(["read"])).await;
    assert!(dashboard(&app, &key).await["todos"].is_null());
}

/// 網站儀表板：負責人只看得到自己的進行中案子，逾期的在前。
#[tokio::test]
#[serial]
async fn my_case_progress_lists_only_own_open_cases() {
    let app = TestApp::spawn().await;
    let label = format!("prog{}", &Uuid::new_v4().simple().to_string()[..8]);
    let token = app
        .login_new_user_with_role(&label, "EXPERIMENT_STAFF")
        .await;
    let me: Uuid = sqlx::query_scalar("SELECT id FROM users WHERE email LIKE '%' || $1 || '%'")
        .bind(&label)
        .fetch_one(&app.db_pool)
        .await
        .expect("current user");
    let other = seed_user(&app, "prog other", true).await;
    let (later, _) = seed_protocol(&app, Some(me), other, 10, "N/A").await;
    let (overdue, no) = seed_protocol(&app, Some(me), other, -3, "切開皮膚").await;
    let (closed, _) = seed_protocol(&app, Some(me), other, -9, "N/A").await;
    seed_protocol(&app, Some(other), me, -3, "N/A").await;
    sqlx::query("UPDATE protocols SET status = 'CLOSED' WHERE id = $1")
        .bind(closed)
        .execute(&app.db_pool)
        .await
        .expect("close");
    seed_pig(&app, "in_experiment", Some(&no), 60).await;

    let res = app.auth_get("/api/v1/my-projects/progress", &token).await;
    assert_eq!(res.status(), 200);
    let cases: Vec<Value> = TestApp::json(res).await;
    let ids: Vec<&str> = cases.iter().filter_map(|c| c["id"].as_str()).collect();
    assert_eq!(ids, [overdue.to_string(), later.to_string()]);
    assert_eq!(cases[0]["stage"], "surgery");
    assert_eq!(cases[0]["overdue_days"], 3);
    assert_eq!(cases[0]["pigs_used"], 1);
    assert_eq!(cases[0]["pigs_approved"], 6);
    assert_eq!(cases[1]["overdue_days"], 0);
}
