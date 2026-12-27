//! 回歸測試：畫面送出的內容後端要真的收到。
//!
//! 後端會忽略不認得的 JSON 欄位，前端呼叫不存在的路徑也只在執行時才會失敗，
//! 所以這裡以前端實際使用的路徑與欄位打一次 HTTP，再讀回結果。

mod common;

use common::{
    create_animal_with_free_ear_tag, ensure_approved_protocol, ensure_fixture_pen, TestApp,
};
use serde_json::{json, Value};
use serial_test::serial;
use uuid::Uuid;

const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

async fn upload_pdf(app: &TestApp, path: &str, token: &str) -> reqwest::Response {
    let part = reqwest::multipart::Part::bytes(PDF.to_vec())
        .file_name("report.pdf")
        .mime_str("application/pdf")
        .expect("mime");
    app.client
        .post(app.url(path))
        .bearer_auth(token)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .expect("upload request")
}

/// 依 entity 列出附件，下載第一筆並比對內容。
async fn assert_listed_and_downloadable(app: &TestApp, entity: &str, id: Uuid, token: &str) {
    let list = app
        .auth_get(
            &format!("/api/v1/attachments?entity_type={entity}&entity_id={id}"),
            token,
        )
        .await;
    assert_eq!(list.status().as_u16(), 200, "列表");
    let list: Vec<Value> = TestApp::json(list).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["file_name"], "report.pdf");

    let attachment_id = list[0]["id"].as_str().expect("attachment id");
    let res = app
        .auth_get(&format!("/api/v1/attachments/{attachment_id}"), token)
        .await;
    assert_eq!(res.status().as_u16(), 200, "下載");
    assert_eq!(res.bytes().await.expect("body").as_ref(), PDF);
}

async fn seed_animal(app: &TestApp) -> Uuid {
    let admin = app.login_as_admin().await;
    ensure_fixture_pen(&app.db_pool).await;
    let animal = create_animal_with_free_ear_tag(app, &admin, |ear_tag| {
        json!({
            "ear_tag": ear_tag,
            "breed": "minipig",
            "gender": "female",
            "entry_date": "2026-01-15",
            "birth_date": "2025-06-15",
            "entry_weight": 25.0,
            "pen_location": "A-01",
            "force_create": true,
        })
    })
    .await;
    animal["id"].as_str().expect("id").parse().expect("uuid")
}

async fn seed_protocol(app: &TestApp, status: &str) -> Uuid {
    let id = Uuid::new_v4();
    let unique = &id.simple().to_string()[..8];
    sqlx::query(
        r#"INSERT INTO protocols (id, protocol_no, title, status, pi_user_id, created_by)
           SELECT $1, $2, '畫面欄位測試', $3::protocol_status, u.id, u.id
           FROM (SELECT id FROM users ORDER BY created_at LIMIT 1) u"#,
    )
    .bind(id)
    .bind(format!("FBA-{unique}"))
    .bind(status)
    .execute(&app.db_pool)
    .await
    .expect("insert protocol");
    id
}

#[tokio::test]
#[serial]
async fn pathology_report_can_be_uploaded_listed_and_downloaded() {
    let app = TestApp::spawn().await;
    let token = app
        .login_new_user_with_role("patho", "EXPERIMENT_STAFF")
        .await;
    let animal_id = seed_animal(&app).await;
    let path = format!("/api/v1/animals/{animal_id}/pathology/attachments");

    let before_assignment = upload_pdf(&app, &path, &token).await;
    assert!(
        before_assignment.status().is_client_error(),
        "未指派計畫的動物不可上傳病理報告，實得 {}",
        before_assignment.status()
    );

    ensure_approved_protocol(&app, "FBA-PATHO").await;
    sqlx::query("UPDATE animals SET iacuc_no = 'FBA-PATHO' WHERE id = $1")
        .bind(animal_id)
        .execute(&app.db_pool)
        .await
        .expect("assign protocol");

    let res = upload_pdf(&app, &path, &token).await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    assert_listed_and_downloadable(&app, "pathology", animal_id, &token).await;
}

#[tokio::test]
#[serial]
async fn protocol_attachment_can_be_listed_and_downloaded() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let protocol_id = seed_protocol(&app, "DRAFT").await;

    let res = upload_pdf(
        &app,
        &format!("/api/v1/protocols/{protocol_id}/attachments"),
        &token,
    )
    .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    assert_listed_and_downloadable(&app, "protocol", protocol_id, &token).await;
}

#[tokio::test]
#[serial]
async fn template_version_document_can_be_listed_and_downloaded() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let version_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO protocol_template_versions (id, version_label, created_by) \
         SELECT $1, $2, id FROM users ORDER BY created_at LIMIT 1",
    )
    .bind(version_id)
    .bind(format!("fba-{}", &version_id.simple().to_string()[..8]))
    .execute(&app.db_pool)
    .await
    .expect("insert template version");

    let res = upload_pdf(
        &app,
        &format!("/api/v1/protocol-template-versions/{version_id}/documents"),
        &token,
    )
    .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    assert_listed_and_downloadable(&app, "protocol_template_version", version_id, &token).await;
}

#[tokio::test]
#[serial]
async fn staff_batch_return_creates_comments_and_returns_protocol() {
    let app = TestApp::spawn().await;
    let token = app
        .login_new_user_with_role("batchret", "IACUC_STAFF")
        .await;
    let protocol_id = seed_protocol(&app, "PRE_REVIEW").await;
    sqlx::query(
        "INSERT INTO protocol_versions (id, protocol_id, version_no, content_snapshot, submitted_by) \
         SELECT gen_random_uuid(), id, 1, '{}'::jsonb, created_by FROM protocols WHERE id = $1",
    )
    .bind(protocol_id)
    .execute(&app.db_pool)
    .await
    .expect("insert version");
    let review_id: Uuid = sqlx::query_scalar(
        "INSERT INTO protocol_ai_reviews (protocol_id, review_type) VALUES ($1, 'staff_pre_review') RETURNING id",
    )
    .bind(protocol_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert ai review");

    let res = app
        .auth_post(
            &format!("/api/v1/protocols/{protocol_id}/staff-review-assist/batch-return"),
            &json!({
                "ai_review_id": review_id,
                "flags": [{
                    "flag_type": "needs_attention",
                    "section": "動物數量",
                    "message": "數量未說明",
                    "suggestion": "請補充估算依據",
                }],
                "additional_note": "請於一週內補件",
            }),
            &token,
        )
        .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );

    let status: String = sqlx::query_scalar("SELECT status::text FROM protocols WHERE id = $1")
        .bind(protocol_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("status");
    assert_eq!(status, "PRE_REVIEW_REVISION_REQUIRED");
    let comments: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM review_comments c JOIN protocol_versions v ON v.id = c.protocol_version_id WHERE v.protocol_id = $1",
    )
    .bind(protocol_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("comments");
    assert_eq!(comments, 2);
}

#[tokio::test]
#[serial]
async fn animal_source_keeps_sort_order_on_create() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let code = format!("S{}", &Uuid::new_v4().simple().to_string()[..8]);

    let res = app
        .auth_post(
            "/api/v1/animal-sources",
            &json!({ "code": code, "name": "排序測試", "sort_order": 7 }),
            &token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let source: Value = TestApp::json(res).await;
    assert_eq!(source["sort_order"], 7);
}

#[tokio::test]
#[serial]
async fn maintenance_reported_at_can_be_corrected() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    let equipment_id = Uuid::new_v4();
    sqlx::query("INSERT INTO equipment (id, name, status) VALUES ($1, '報修日期測試', 'active')")
        .bind(equipment_id)
        .execute(&app.db_pool)
        .await
        .expect("insert equipment");
    let record_id: Uuid = sqlx::query_scalar(
        r#"INSERT INTO equipment_maintenance_records
               (equipment_id, maintenance_type, status, reported_at, created_by)
           SELECT $1, 'repair', 'pending', '2026-12-20', id FROM users ORDER BY created_at LIMIT 1
           RETURNING id"#,
    )
    .bind(equipment_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("insert record");
    let path = format!("/api/v1/equipment-maintenance/{record_id}");

    let res = app
        .auth_put(&path, &json!({ "reported_at": "2026-12-18" }), &token)
        .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "{}",
        res.text().await.unwrap_or_default()
    );
    let res = app
        .auth_put(&path, &json!({ "notes": "只改備註" }), &token)
        .await;
    assert_eq!(res.status().as_u16(), 200);
    let record: Value = TestApp::json(res).await;
    assert_eq!(record["reported_at"], "2026-12-18", "沒帶日期時保留原值");
}
