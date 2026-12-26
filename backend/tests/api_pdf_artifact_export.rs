//! PDF 匯出存證（`pdf_artifacts`）的整合測試。
//!
//! `pdf_artifacts` 表與 `services::pdf_artifact` 自 R32-A6 就存在，但在 2026-12 之前
//! 沒有任何匯出端點呼叫它，表永遠是空的。這支測試釘住四件事：
//!
//! 1. 真的打一次匯出端點之後，表裡會多一筆，雜湊與大小等於使用者拿到的那份檔案，
//!    並且連到同一次匯出的稽核事件。
//! 2. 稽核事件與存證同進退：存證寫不進去時，稽核事件不會單獨留下。
//! 3. 存證寫不進去時，匯出端點回錯誤並說明原因，使用者拿不到檔案。
//! 4. 非 PDF 的匯出只寫稽核事件，不寫存證。
//!
//! print-pdf 在測試環境不存在，所以這裡起一個只會回固定 bytes 的替身服務。

mod common;

use std::sync::OnceLock;

use axum::{
    http::{header, HeaderValue},
    response::IntoResponse,
    routing::post,
    Router,
};
use erp_backend::{
    middleware::CurrentUser,
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        pdf_artifact::{self, doc_type, PdfExport, PdfFingerprint},
    },
    ActorContext,
};
use serial_test::serial;
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// 替身 print-pdf 回傳的內容。只要開頭像 PDF 即可，後端不解析它。
const STUB_PDF: &[u8] = b"%PDF-1.7\n% stand-in for print-pdf output\n%%EOF\n";

async fn stub_render() -> impl IntoResponse {
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/pdf"),
            ),
            (
                header::HeaderName::from_static("x-pdf-renderer"),
                HeaderValue::from_static("chromium"),
            ),
        ],
        STUB_PDF,
    )
}

/// 啟動替身服務並回傳它的 base URL。整個測試 process 只起一次。
///
/// 跑在自己的 thread 與 runtime 上：`#[tokio::test]` 每個測試各有一個 runtime，
/// 測試結束 runtime 就被丟掉，掛在上面的 server 會跟著消失。
fn stub_pdf_service_url() -> &'static str {
    static URL: OnceLock<String> = OnceLock::new();
    URL.get_or_init(|| {
        let listener =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind stand-in pdf service");
        listener
            .set_nonblocking(true)
            .expect("set stand-in listener nonblocking");
        let addr = listener.local_addr().expect("stand-in local addr");
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build stand-in runtime");
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).expect("adopt stand-in listener");
                let app = Router::new()
                    .route("/render-blood-test/from-blood-test-data", post(stub_render));
                axum::serve(listener, app)
                    .await
                    .expect("stand-in pdf service stopped");
            });
        });
        format!("http://{addr}")
    })
}

async fn spawn_app_with_stub_pdf_service() -> common::TestApp {
    std::env::set_var("TEST_PDF_SERVICE_URL", stub_pdf_service_url());
    common::TestApp::spawn().await
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 任何一位真實存在的使用者都可以當操作者：稽核與存證都有 FK 指向 `users`。
/// 取最早建立的那一位，也就是啟動時種下的管理員。
async fn admin_actor(pool: &sqlx::PgPool) -> ActorContext {
    let (id, email): (Uuid, String) =
        sqlx::query_as("SELECT id, email FROM users ORDER BY created_at ASC LIMIT 1")
            .fetch_one(pool)
            .await
            .expect("at least one user exists");
    ActorContext::User(CurrentUser {
        id,
        email,
        roles: vec![],
        permissions: vec![],
        jti: "test".into(),
        exp: 0,
        impersonated_by: None,
    })
}

async fn audit_rows_for_entity(pool: &sqlx::PgPool, entity_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM user_activity_logs WHERE entity_id = $1")
        .bind(entity_id)
        .fetch_one(pool)
        .await
        .expect("count audit rows")
}

async fn artifact_rows_for_resource(pool: &sqlx::PgPool, resource_id: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM pdf_artifacts WHERE resource_id = $1")
        .bind(resource_id)
        .fetch_one(pool)
        .await
        .expect("count artifact rows")
}

#[derive(sqlx::FromRow, Debug)]
struct ArtifactRow {
    resource_type: String,
    pdf_blob_hash: String,
    pdf_size_bytes: i64,
    doc_type: String,
    generated_by: Uuid,
    storage_strategy: String,
    attachment_id: Option<Uuid>,
    hmac_chain_link: Option<String>,
}

#[derive(sqlx::FromRow, Debug)]
struct AuditRow {
    event_category: String,
    event_type: String,
    entity_type: Option<String>,
    entity_id: Option<Uuid>,
    actor_user_id: Option<Uuid>,
}

/// 從 HTTP 端點一路走到資料庫：匯出血檢 PDF 之後，存證的雜湊就是使用者拿到的檔案。
#[tokio::test]
#[serial]
async fn blood_test_pdf_export_leaves_an_artifact_linked_to_its_audit_event() {
    let app = spawn_app_with_stub_pdf_service().await;
    let token = app.login_as_admin().await;

    let created = common::create_animal_with_free_ear_tag(&app, &token, |ear_tag| {
        serde_json::json!({
            "ear_tag": ear_tag,
            "breed": "white",
            "gender": "female",
            "entry_date": "2026-01-15",
            "entry_weight": 25.5,
            "pen_location": "A-01",
            "force_create": true
        })
    })
    .await;
    let animal_id: Uuid = created["id"]
        .as_str()
        .expect("created animal has id")
        .parse()
        .expect("animal id is a uuid");

    let response = app
        .auth_get(
            &format!("/api/v1/animals/{animal_id}/export-blood-test-pdf"),
            &token,
        )
        .await;
    assert_eq!(response.status().as_u16(), 200, "匯出端點應回 200");
    let downloaded = response.bytes().await.expect("read exported pdf");
    assert_eq!(
        &downloaded[..],
        STUB_PDF,
        "使用者拿到的應是 print-pdf 回的內容"
    );

    let artifacts: Vec<ArtifactRow> = sqlx::query_as(
        r#"SELECT resource_type, pdf_blob_hash, pdf_size_bytes, doc_type, generated_by,
                  storage_strategy, attachment_id, hmac_chain_link
           FROM pdf_artifacts WHERE resource_id = $1"#,
    )
    .bind(animal_id.to_string())
    .fetch_all(&app.db_pool)
    .await
    .expect("load artifacts");
    assert_eq!(artifacts.len(), 1, "一次匯出應恰好留下一筆存證");
    let artifact = &artifacts[0];

    assert_eq!(artifact.resource_type, "animal");
    assert_eq!(artifact.doc_type, doc_type::BLOOD_TEST);
    assert_eq!(
        artifact.pdf_blob_hash,
        sha256_hex(&downloaded),
        "存證的雜湊必須等於使用者實際拿到的檔案"
    );
    assert_eq!(artifact.pdf_size_bytes, downloaded.len() as i64);
    assert_eq!(artifact.storage_strategy, "transient");
    assert_eq!(artifact.attachment_id, None);

    let log_id: Uuid = artifact
        .hmac_chain_link
        .as_deref()
        .expect("存證應連到一筆稽核事件")
        .parse()
        .expect("hmac_chain_link 應為稽核事件的 uuid");
    let audit: AuditRow = sqlx::query_as(
        r#"SELECT event_category, event_type, entity_type, entity_id, actor_user_id
           FROM user_activity_logs WHERE id = $1"#,
    )
    .bind(log_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("存證連到的稽核事件應存在");
    assert_eq!(audit.event_category, "ANIMAL");
    assert_eq!(audit.event_type, "EXPORT_BLOOD_TEST");
    assert_eq!(audit.entity_type.as_deref(), Some("animal"));
    assert_eq!(audit.entity_id, Some(animal_id));
    assert_eq!(
        audit.actor_user_id,
        Some(artifact.generated_by),
        "存證的產生者應與稽核事件的操作者是同一人"
    );
}

/// 存證寫不進去時擋下匯出：使用者拿不到檔案，只看到原因；排除後可以再匯出。
#[tokio::test]
#[serial]
async fn export_is_blocked_until_the_artifact_can_be_written() {
    let app = spawn_app_with_stub_pdf_service().await;
    let token = app.login_as_admin().await;
    let created = common::create_animal_with_free_ear_tag(&app, &token, |ear_tag| {
        serde_json::json!({
            "ear_tag": ear_tag,
            "breed": "white",
            "gender": "female",
            "entry_date": "2026-01-15",
            "entry_weight": 25.5,
            "pen_location": "A-01",
            "force_create": true
        })
    })
    .await;
    let animal_id: Uuid = created["id"]
        .as_str()
        .expect("created animal has id")
        .parse()
        .expect("animal id is a uuid");
    let path = format!("/api/v1/animals/{animal_id}/export-blood-test-pdf");
    let exports_logged = || async {
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM user_activity_logs
             WHERE entity_id = $1 AND event_type = 'EXPORT_BLOOD_TEST'",
        )
        .bind(animal_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("count export audit rows")
    };

    // 只讓這一隻動物的存證寫不進去，不影響其他測試
    // SQL-SAFE: animal_id 是 Uuid；DDL 不能用 bind
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "ALTER TABLE pdf_artifacts ADD CONSTRAINT test_block_artifact
         CHECK (resource_id <> '{animal_id}') NOT VALID"
    )))
    .execute(&app.db_pool)
    .await
    .expect("add blocking constraint");
    let blocked = app.auth_get(&path, &token).await;
    sqlx::raw_sql("ALTER TABLE pdf_artifacts DROP CONSTRAINT test_block_artifact")
        .execute(&app.db_pool)
        .await
        .expect("drop blocking constraint");

    assert_eq!(blocked.status().as_u16(), 500);
    let body = blocked.bytes().await.expect("read blocked response");
    assert!(!body.starts_with(b"%PDF"), "擋下時不可交付檔案");
    let json: serde_json::Value = serde_json::from_slice(&body).expect("error body is json");
    let message = json["error"]["message"].as_str().expect("has message");
    assert!(
        message.contains("PDF 存證寫入失敗"),
        "應說明原因：{message}"
    );
    assert!(
        !message.contains("test_block_artifact"),
        "不可外洩資料庫的原始錯誤：{message}"
    );
    assert_eq!(exports_logged().await, 0, "沒有交付就不該有匯出紀錄");

    let retried = app.auth_get(&path, &token).await;
    assert_eq!(retried.status().as_u16(), 200, "排除後應可再匯出");
    assert_eq!(exports_logged().await, 1);
    assert_eq!(
        artifact_rows_for_resource(&app.db_pool, &animal_id.to_string()).await,
        1
    );
}

/// 存證寫不進去時，稽核事件也不能留下：兩者在同一個 tx。
#[tokio::test]
#[serial]
async fn artifact_failure_rolls_back_the_audit_event() {
    let app = common::TestApp::spawn().await;
    let actor = admin_actor(&app.db_pool).await;
    let entity_id = Uuid::new_v4();
    let resource_id = entity_id.to_string();

    // 雜湊格式不合法 → insert_artifact_tx 會拒絕
    let broken = PdfFingerprint {
        sha256_hex: "not-a-sha256".into(),
        size_bytes: 10,
    };
    let result = pdf_artifact::record_export(
        &app.db_pool,
        &actor,
        ActivityLogEntry {
            event_category: "ANIMAL",
            event_type: "EXPORT_BLOOD_TEST",
            entity: Some(AuditEntity::new("animal", entity_id, "rollback probe")),
            data_diff: None,
            request_context: None,
        },
        Some(PdfExport {
            resource_type: "animal",
            resource_id: &resource_id,
            doc_type: doc_type::BLOOD_TEST,
            fingerprint: &broken,
        }),
    )
    .await;

    assert!(result.is_err(), "不合法的雜湊應讓整次記錄失敗");
    assert_eq!(
        audit_rows_for_entity(&app.db_pool, entity_id).await,
        0,
        "存證失敗時稽核事件必須一起 rollback"
    );
    assert_eq!(
        artifact_rows_for_resource(&app.db_pool, &resource_id).await,
        0
    );
}

/// 沒有 PDF 的匯出（例如 JSON 格式）只寫稽核事件。
#[tokio::test]
#[serial]
async fn export_without_pdf_writes_audit_only() {
    let app = common::TestApp::spawn().await;
    let actor = admin_actor(&app.db_pool).await;
    let entity_id = Uuid::new_v4();

    let log_id = pdf_artifact::record_export(
        &app.db_pool,
        &actor,
        ActivityLogEntry {
            event_category: "ANIMAL",
            event_type: "EXPORT_MEDICAL",
            entity: Some(AuditEntity::new("animal", entity_id, "json export probe")),
            data_diff: None,
            request_context: None,
        },
        None,
    )
    .await
    .expect("audit-only export should succeed");

    assert_eq!(audit_rows_for_entity(&app.db_pool, entity_id).await, 1);
    assert_eq!(
        artifact_rows_for_resource(&app.db_pool, &entity_id.to_string()).await,
        0
    );
    let linked: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM pdf_artifacts WHERE hmac_chain_link = $1")
            .bind(log_id.to_string())
            .fetch_one(&app.db_pool)
            .await
            .expect("count linked artifacts");
    assert_eq!(linked, 0);
}

/// 同一份內容匯出兩次是兩筆存證（每次下載都留紀錄），雜湊相同。
#[tokio::test]
#[serial]
async fn each_export_gets_its_own_artifact_row() {
    let app = common::TestApp::spawn().await;
    let actor = admin_actor(&app.db_pool).await;
    let entity_id = Uuid::new_v4();
    let resource_id = entity_id.to_string();
    let fingerprint = PdfFingerprint::of(STUB_PDF);

    for _ in 0..2 {
        pdf_artifact::record_export(
            &app.db_pool,
            &actor,
            ActivityLogEntry {
                event_category: "ANIMAL",
                event_type: "EXPORT_SURGERY",
                entity: Some(AuditEntity::new(
                    "animal_surgeries",
                    entity_id,
                    "repeat export probe",
                )),
                data_diff: None,
                request_context: None,
            },
            Some(PdfExport {
                resource_type: "animal_surgeries",
                resource_id: &resource_id,
                doc_type: doc_type::SURGERY,
                fingerprint: &fingerprint,
            }),
        )
        .await
        .expect("record export");
    }

    let rows: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT pdf_blob_hash, hmac_chain_link FROM pdf_artifacts WHERE resource_id = $1",
    )
    .bind(&resource_id)
    .fetch_all(&app.db_pool)
    .await
    .expect("load artifacts");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, rows[1].0, "同一份內容的雜湊應相同");
    assert_eq!(rows[0].0, sha256_hex(STUB_PDF));
    assert_ne!(rows[0].1, rows[1].1, "兩次匯出各自連到自己的稽核事件");
    assert_eq!(audit_rows_for_entity(&app.db_pool, entity_id).await, 2);
}
