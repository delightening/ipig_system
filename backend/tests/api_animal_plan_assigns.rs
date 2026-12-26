//! 未分配的動物一填入計畫編號就轉為「實驗中」：編輯、批次分配與 CSV 匯入。

mod common;

use chrono::{Duration, NaiveDate};
use common::TestApp;
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

fn days_ago(days: i64) -> NaiveDate {
    erp_backend::time::today_taiwan_naive() - Duration::days(days)
}

async fn seed_animal(app: &TestApp, status: &str, plan: Option<&str>) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO animals (id, ear_tag, status, breed, gender, entry_date, iacuc_no) \
         VALUES ($1, $2, $3::animal_status, 'white', 'male', $4, $5)",
    )
    .bind(id)
    .bind(format!("P{}", &id.simple().to_string()[..7]))
    .bind(status)
    .bind(days_ago(60))
    .bind(plan)
    .execute(&app.db_pool)
    .await
    .expect("insert animal");
    id
}

async fn new_plan(app: &TestApp) -> String {
    let iacuc_no = format!("PA-{}", &Uuid::new_v4().simple().to_string()[..12]);
    common::ensure_approved_protocol(app, &iacuc_no).await;
    iacuc_no
}

async fn close_plan(app: &TestApp, iacuc_no: &str) {
    sqlx::query("UPDATE protocols SET status = 'CLOSED' WHERE iacuc_no = $1")
        .bind(iacuc_no)
        .execute(&app.db_pool)
        .await
        .expect("close plan");
}

async fn put(app: &TestApp, token: &str, id: Uuid, body: Value) -> (u16, String) {
    let res = app
        .auth_put(&format!("/api/v1/animals/{id}"), &body, token)
        .await;
    (res.status().as_u16(), res.text().await.unwrap_or_default())
}

async fn state(app: &TestApp, id: Uuid) -> (String, Option<String>, Option<NaiveDate>) {
    sqlx::query_as("SELECT status::text, iacuc_no, experiment_date FROM animals WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("animal state")
}

#[tokio::test]
#[serial]
async fn filling_in_a_plan_assigns_only_unassigned_animals() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let assigned = |date| ("in_experiment".to_string(), Some(plan.clone()), Some(date));

    // 沒填日期用今天；整份表單會帶原本的「未分配」狀態，一樣要轉
    let quick = seed_animal(&app, "unassigned", None).await;
    let (code, text) = put(&app, &token, quick, json!({"iacuc_no": plan})).await;
    assert_eq!(code, 200, "{text}");
    assert_eq!(state(&app, quick).await, assigned(days_ago(0)));

    let form = seed_animal(&app, "unassigned", None).await;
    let body = json!({"status": "unassigned", "iacuc_no": plan, "experiment_date": days_ago(2)});
    let (code, text) = put(&app, &token, form, body).await;
    assert_eq!(code, 200, "{text}");
    assert_eq!(state(&app, form).await, assigned(days_ago(2)));

    // 實驗完成的動物換計畫，狀態不變
    let completed = seed_animal(&app, "completed", None).await;
    let (code, text) = put(&app, &token, completed, json!({"iacuc_no": plan})).await;
    assert_eq!(code, 200, "{text}");
    assert_eq!(state(&app, completed).await.0, "completed");
}

/// 計畫早就填了、狀態卻停在未分配的舊資料：補上實驗日期才轉，改別的欄位不動狀態。
#[tokio::test]
#[serial]
async fn stuck_animal_is_assigned_when_the_date_is_supplied() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", Some(&plan)).await;

    let body = json!({"status": "unassigned", "iacuc_no": plan, "remark": "只改備註"});
    let (code, text) = put(&app, &token, id, body).await;
    assert_eq!(code, 200, "{text}");
    assert_eq!(state(&app, id).await.0, "unassigned");

    let body = json!({"iacuc_no": plan, "experiment_date": days_ago(2)});
    close_plan(&app, &plan).await;
    let (code, text) = put(&app, &token, id, body.clone()).await;
    assert_eq!(code, 400, "已結案的計畫不可分配：{text}");

    sqlx::query("UPDATE protocols SET status = 'APPROVED' WHERE iacuc_no = $1")
        .bind(&plan)
        .execute(&app.db_pool)
        .await
        .expect("reopen plan");
    let (code, text) = put(&app, &token, id, body).await;
    assert_eq!(code, 200, "{text}");
    let expected = ("in_experiment".to_string(), Some(plan), Some(days_ago(2)));
    assert_eq!(state(&app, id).await, expected);
}

#[tokio::test]
#[serial]
async fn batch_assign_uses_the_given_date() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", None).await;
    let url = "/api/v1/animals/batch/assign";

    let body = json!({"animal_ids": [id], "iacuc_no": plan, "experiment_date": days_ago(-1)});
    let res = app.auth_post(url, &body, &token).await;
    assert_eq!(res.status(), 400, "未來日期要擋下");

    let body = json!({"animal_ids": [id], "iacuc_no": plan, "experiment_date": days_ago(5)});
    let res = app.auth_post(url, &body, &token).await;
    assert_eq!(res.status(), 200);
    assert_eq!(state(&app, id).await.2, Some(days_ago(5)));
}

#[tokio::test]
#[serial]
async fn import_assigns_or_explains_why_not() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let closed = new_plan(&app).await;
    close_plan(&app, &closed).await;
    // 建立動物要求三位數耳號，挑沒用過的
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT n::text FROM generate_series(100, 999) n \
         WHERE NOT EXISTS (SELECT 1 FROM animals WHERE ear_tag = n::text) LIMIT 4",
    )
    .fetch_all(&app.db_pool)
    .await
    .expect("free ear tags");
    let (old, new, date) = (days_ago(60), days_ago(3), days_ago(2));
    let csv = format!(
        "耳號,品種,性別,進場日期,進場體重,欄位編號,計畫編號,實驗日期,備註\n\
         {},white,female,{old},22.5,A01,{plan},{date},甲\n\
         {},white,female,{old},22.5,A01,{closed},{date},\n\
         {},white,female,{new},22.5,A01,{plan},,\n\
         {},white,female,{old},22.5,A01,,,\n",
        tags[0], tags[1], tags[2], tags[3]
    );
    let part = reqwest::multipart::Part::bytes(csv.into_bytes())
        .file_name("animals.csv")
        .mime_str("text/csv")
        .expect("mime");
    let res = app
        .client
        .post(app.url("/api/v1/animals/import/basic"))
        .bearer_auth(&token)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .expect("import request");
    let body: Value = res.json().await.expect("json");
    assert_eq!(body["success_count"], 4, "{body}");
    assert_eq!(body["warnings"].as_array().map(Vec::len), Some(2), "{body}");
    assert_eq!(body["warnings"][0]["ear_tag"], tags[1].as_str());
    assert!(
        body["warnings"][1]["error"]
            .as_str()
            .is_some_and(|e| e.contains("隔離期")),
        "{body}"
    );

    let rows: Vec<(String, String, Option<String>, Option<NaiveDate>)> = sqlx::query_as(
        "SELECT ear_tag, status::text, iacuc_no, experiment_date FROM animals WHERE ear_tag = ANY($1)",
    )
    .bind(&tags)
    .fetch_all(&app.db_pool)
    .await
    .expect("imported animals");
    let row = |tag: &str| {
        let r = rows.iter().find(|r| r.0 == tag).expect("imported");
        (r.1.as_str(), r.2.as_deref(), r.3)
    };
    assert_eq!(
        row(&tags[0]),
        ("in_experiment", Some(plan.as_str()), Some(date))
    );
    assert_eq!(row(&tags[1]), ("unassigned", Some(closed.as_str()), None));
    assert_eq!(row(&tags[2]), ("unassigned", Some(plan.as_str()), None));
    assert_eq!(row(&tags[3]), ("unassigned", None, None));
}

/// 填錯計畫的未分配動物可以清除計畫；已進入實驗的不行。
#[tokio::test]
#[serial]
async fn plan_can_be_cleared_only_while_unassigned() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let plan = new_plan(&app).await;
    let id = seed_animal(&app, "unassigned", Some(&plan)).await;

    let body = json!({"status": "in_experiment", "iacuc_no": ""});
    let (code, text) = put(&app, &token, id, body).await;
    assert_eq!(code, 400, "{text}");

    // 隔離期未滿也能清除：清除不是分配
    sqlx::query("UPDATE animals SET entry_date = $2 WHERE id = $1")
        .bind(id)
        .bind(days_ago(1))
        .execute(&app.db_pool)
        .await
        .expect("still in quarantine");
    let body = json!({"status": "unassigned", "iacuc_no": ""});
    let (code, text) = put(&app, &token, id, body).await;
    assert_eq!(code, 200, "{text}");
    assert_eq!(
        state(&app, id).await,
        ("unassigned".to_string(), None, None)
    );
    let (before, after): (Value, Value) = sqlx::query_as(
        "SELECT before_data, after_data FROM user_activity_logs \
         WHERE entity_id = $1 AND event_type = 'IACUC_CHANGE'",
    )
    .bind(id)
    .fetch_one(&app.db_pool)
    .await
    .expect("清除要留下稽核");
    assert_eq!(before["iacuc_no"], plan.as_str());
    assert!(after["iacuc_no"].is_null(), "{after}");

    for status in ["in_experiment", "completed"] {
        let id = seed_animal(&app, status, Some(&plan)).await;
        let (code, text) = put(&app, &token, id, json!({"iacuc_no": ""})).await;
        assert_eq!(code, 400, "{status}: {text}");
        assert_eq!(state(&app, id).await.1.as_deref(), Some(plan.as_str()));
    }
}
