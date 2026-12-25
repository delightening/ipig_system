//! 受控文件（含 SOP）：編號、改版、核准發行與同仁簽閱（使用者 2026-12-24 決定 SOP 只留受控文件）。

mod common;

use common::TestApp;
use reqwest::{Response, StatusCode};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const DOCS: &str = "/api/v1/admin/documents";
const RELEASED: &str = "/api/v1/released-documents";

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iPig$ecure1".to_string())
}

async fn ok_json(res: Response, step: &str) -> Value {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    assert!(status.is_success(), "{step}：{status} {text}");
    serde_json::from_str(&text).unwrap_or(Value::Null)
}

async fn assert_status(res: Response, expected: StatusCode, step: &str) {
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    assert_eq!(status, expected, "{step}：{text}");
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", &Uuid::new_v4().simple().to_string()[..8])
}

async fn upload(app: &TestApp, token: &str, id: &str, content: &str) -> Response {
    let part =
        reqwest::multipart::Part::bytes(format!("%PDF-1.4\n{content}\n%%EOF\n").into_bytes())
            .file_name("sop.pdf")
            .mime_str("application/pdf")
            .expect("mime");
    app.client
        .post(app.url(&format!("{DOCS}/{id}/upload")))
        .bearer_auth(token)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .expect("upload request")
}

struct Users {
    admin: String,
    qau: String,
    staff: String,
}

async fn users(app: &TestApp) -> Users {
    Users {
        admin: app.login_as_admin().await,
        qau: app.login_new_user_with_role("doc-qau", "QAU").await,
        staff: app
            .login_new_user_with_role("doc-staff", "EXPERIMENT_STAFF")
            .await,
    }
}

async fn create(app: &TestApp, token: &str, body: Value) -> Value {
    ok_json(app.auth_post(DOCS, &body, token).await, "建立文件").await
}

fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("id").to_string()
}

/// 送審並由管理員核准（撰寫者是品保，符合職權分離）。
async fn release(app: &TestApp, u: &Users, id: &str) {
    ok_json(
        app.auth_put(
            &format!("{DOCS}/{id}"),
            &json!({ "status": "under_review" }),
            &u.qau,
        )
        .await,
        "送審",
    )
    .await;
    let doc = ok_json(
        app.auth_post(
            &format!("{DOCS}/{id}/approve"),
            &json!({ "password": admin_password() }),
            &u.admin,
        )
        .await,
        "核准",
    )
    .await;
    assert_eq!(doc["status"], "approved");
}

async fn released_for(app: &TestApp, token: &str, id: &str) -> Option<Value> {
    let list = ok_json(app.auth_get(RELEASED, token).await, "同仁讀取清單").await;
    list["data"]
        .as_array()
        .expect("data")
        .iter()
        .find(|d| d["id"] == id)
        .cloned()
}

#[tokio::test]
#[serial]
async fn staff_read_and_acknowledge_each_released_version() {
    let app = TestApp::spawn().await;
    let u = users(&app).await;
    let number = unique("AD-T");
    let doc = create(
        &app,
        &u.qau,
        json!({ "doc_number": number, "title": "加班作業", "doc_type": "sop" }),
    )
    .await;
    let id = id_of(&doc);
    assert_eq!(doc["doc_number"], number.as_str());
    assert_eq!(doc["version_label"], "A", "SOP 版次由 A 開始");
    ok_json(upload(&app, &u.qau, &id, "version A").await, "上傳 A 版").await;

    assert!(
        released_for(&app, &u.staff, &id).await.is_none(),
        "草稿不開放同仁閱讀"
    );
    assert_status(
        app.auth_post(
            &format!("{RELEASED}/{id}/acknowledge"),
            &json!({}),
            &u.staff,
        )
        .await,
        StatusCode::NOT_FOUND,
        "草稿不能簽閱",
    )
    .await;

    release(&app, &u, &id).await;
    let seen = released_for(&app, &u.staff, &id)
        .await
        .expect("核准後可閱讀");
    assert_eq!(seen["version_label"], "A");
    assert!(seen["my_acknowledged_at"].is_null());
    let ack_path = format!("{RELEASED}/{id}/acknowledge");
    let first = ok_json(
        app.auth_post(&ack_path, &json!({}), &u.staff).await,
        "簽閱 A 版",
    )
    .await;
    let again = ok_json(
        app.auth_post(&ack_path, &json!({}), &u.staff).await,
        "重複簽閱",
    )
    .await;
    assert_eq!(
        first["acknowledged_at"], again["acknowledged_at"],
        "重複簽閱保留第一次的時間"
    );

    let revision = ok_json(
        app.auth_post(
            &format!("{DOCS}/{id}/revisions"),
            &json!({ "change_summary": "修訂 6.1" }),
            &u.qau,
        )
        .await,
        "改版",
    )
    .await;
    assert_eq!(revision["version_label"], "B");
    ok_json(upload(&app, &u.qau, &id, "version B").await, "上傳 B 版").await;
    let seen = released_for(&app, &u.staff, &id)
        .await
        .expect("改版期間仍可閱讀舊版");
    assert_eq!(seen["version_label"], "A");
    let file = app
        .auth_get(&format!("{RELEASED}/{id}/download"), &u.staff)
        .await;
    assert!(
        file.text().await.expect("file").contains("version A"),
        "新版核准前，同仁下載到的是已發行的 A 版"
    );

    release(&app, &u, &id).await;
    let seen = released_for(&app, &u.staff, &id).await.expect("B 版已發行");
    assert_eq!(seen["version_label"], "B");
    assert!(
        seen["my_acknowledged_at"].is_null(),
        "新版次要重新簽閱：{seen}"
    );
    ok_json(
        app.auth_post(&ack_path, &json!({}), &u.staff).await,
        "簽閱 B 版",
    )
    .await;

    let detail = ok_json(
        app.auth_get(&format!("{DOCS}/{id}"), &u.qau).await,
        "品保查看明細",
    )
    .await;
    assert_eq!(detail["acknowledgments"].as_array().map(Vec::len), Some(2));
    assert_eq!(detail["document"]["ack_count"], 1, "只計目前發行版次");
    for revision in detail["revisions"].as_array().expect("revisions") {
        assert!(revision["approved_by"].is_string(), "各版次保留核准人");
        assert!(revision["file_path"].is_string(), "各版次保留檔案");
    }
    let old = app
        .auth_get(&format!("{DOCS}/{id}/revisions/1/download"), &u.qau)
        .await;
    assert!(old.text().await.expect("file").contains("version A"));

    let logged: Vec<String> = sqlx::query_scalar(
        "SELECT event_type FROM user_activity_logs \
         WHERE event_category = 'GLP' AND entity_display_name LIKE $1 ORDER BY event_type",
    )
    .bind(format!("{number}%"))
    .fetch_all(&app.db_pool)
    .await
    .expect("logs");
    for event in ["CREATE", "UPDATE", "APPROVE", "ACKNOWLEDGE"] {
        assert!(
            logged.iter().any(|e| e == event),
            "缺少 {event}：{logged:?}"
        );
    }
    assert_eq!(logged.iter().filter(|e| *e == "ACKNOWLEDGE").count(), 2);
}

#[tokio::test]
#[serial]
async fn released_content_cannot_be_replaced_without_a_new_version() {
    let app = TestApp::spawn().await;
    let u = users(&app).await;
    let doc = create(
        &app,
        &u.qau,
        json!({ "title": "滅菌作業", "doc_type": "sop" }),
    )
    .await;
    let id = id_of(&doc);
    let path = format!("{DOCS}/{id}");
    ok_json(upload(&app, &u.qau, &id, "original").await, "上傳").await;
    assert_status(
        app.auth_post(
            &format!("{path}/revisions"),
            &json!({ "change_summary": "x" }),
            &u.qau,
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "草稿不能改版",
    )
    .await;
    for status in ["approved", "active", "effective"] {
        assert_status(
            app.auth_put(&path, &json!({ "status": status }), &u.qau)
                .await,
            StatusCode::UNPROCESSABLE_ENTITY,
            "不能跳過核准直接發行",
        )
        .await;
    }

    ok_json(
        app.auth_put(&path, &json!({ "status": "under_review" }), &u.qau)
            .await,
        "送審",
    )
    .await;
    assert_status(
        upload(&app, &u.qau, &id, "swapped").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "審查中不能換檔",
    )
    .await;
    ok_json(
        app.auth_put(&path, &json!({ "status": "draft" }), &u.qau)
            .await,
        "退回修改",
    )
    .await;
    release(&app, &u, &id).await;
    assert_status(
        upload(&app, &u.qau, &id, "swapped").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "已發行不能換檔",
    )
    .await;

    ok_json(
        app.auth_put(&path, &json!({ "status": "obsolete" }), &u.qau)
            .await,
        "廢止",
    )
    .await;
    assert!(released_for(&app, &u.staff, &id).await.is_none());
    assert_status(
        app.auth_get(&format!("{RELEASED}/{id}/download"), &u.staff)
            .await,
        StatusCode::NOT_FOUND,
        "廢止後同仁不能下載",
    )
    .await;
}

#[tokio::test]
#[serial]
async fn readers_only_see_released_sops() {
    let app = TestApp::spawn().await;
    let u = users(&app).await;
    let pi = app.login_new_user_with_role("doc-pi", "PI").await;
    let policy = create(
        &app,
        &u.qau,
        json!({ "title": "內部政策", "doc_type": "policy" }),
    )
    .await;
    let id = id_of(&policy);
    ok_json(upload(&app, &u.qau, &id, "policy").await, "上傳").await;
    release(&app, &u, &id).await;

    assert!(released_for(&app, &u.qau, &id).await.is_some());
    assert!(
        released_for(&app, &u.staff, &id).await.is_none(),
        "一般同仁只看得到 SOP"
    );
    for (path, token) in [
        (format!("{RELEASED}/{id}/download"), &u.staff),
        (format!("{RELEASED}/{}/download", Uuid::new_v4()), &u.staff),
    ] {
        assert_status(
            app.auth_get(&path, token).await,
            StatusCode::NOT_FOUND,
            &path,
        )
        .await;
    }
    for (path, token) in [
        (DOCS.to_string(), &u.staff),
        (format!("{DOCS}/{id}"), &u.staff),
        (format!("{DOCS}/{id}/revisions/1/download"), &u.staff),
        (RELEASED.to_string(), &pi),
    ] {
        assert_status(
            app.auth_get(&path, token).await,
            StatusCode::FORBIDDEN,
            &path,
        )
        .await;
    }
}

#[tokio::test]
#[serial]
async fn document_numbers_are_unique() {
    let app = TestApp::spawn().await;
    let u = users(&app).await;
    let body = json!({ "doc_number": unique("TU-T"), "title": "稱重", "doc_type": "sop" });
    create(&app, &u.qau, body.clone()).await;
    assert_status(
        app.auth_post(DOCS, &body, &u.qau).await,
        StatusCode::CONFLICT,
        "編號重複",
    )
    .await;

    let auto = json!({ "title": "自動編號", "doc_type": "form" });
    let first = create(&app, &u.qau, auto.clone()).await;
    let second = create(&app, &u.qau, auto).await;
    assert_ne!(first["doc_number"], second["doc_number"]);
    assert!(first["version_label"].is_null(), "非 SOP 不預設英文版次");
}
