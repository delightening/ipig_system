//! PI 帳號開通守衛回歸測試（code-review H2 / H3）。
//!
//! H2：provision_pi_account 建新外部 PI 帳號時未走 UserService::create，
//!     原本不寫 USER_CREATE 稽核 → 帳號在 user 稽核軸上隱形。修復後補記。
//! H3：relink 會關聯到任意 email 相符的既有帳號（含內部 admin）→ 可被用於
//!     對既有帳號觸發密碼重設信、或把計畫 PI 誤掛內部高權帳號。修復後拒絕
//!     relink 到內部或具非 PI 高權角色的帳號。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::middleware::ActorContext;
use erp_backend::models::ImportApprovedProtocolRequest;
use erp_backend::services::ProtocolService;
use erp_backend::AppError;

const SYSTEM_TEST: ActorContext = ActorContext::System {
    reason: "pi_provision_guard_regression",
};

async fn seed_sd(app: &TestApp) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password)
           VALUES ($1, $2, 'fake', 'guard sd', true, false)"#,
    )
    .bind(id)
    .bind(format!("guard-sd-{}@test.local", &Uuid::new_v4().to_string()[..6]))
    .execute(&app.db_pool)
    .await
    .expect("insert sd user");
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = 'EXPERIMENT_STAFF'",
    )
    .bind(id)
    .execute(&app.db_pool)
    .await
    .expect("assign EXPERIMENT_STAFF role");
    id
}

/// 種一個指定 email / is_internal / 角色的帳號。
async fn seed_account(
    app: &TestApp,
    email: &str,
    is_internal: bool,
    role_code: Option<&str>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password)
           VALUES ($1, $2, 'fake', 'existing acct', $3, true, false)"#,
    )
    .bind(id)
    .bind(email)
    .bind(is_internal)
    .execute(&app.db_pool)
    .await
    .expect("insert account");
    if let Some(code) = role_code {
        sqlx::query(
            "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
        )
        .bind(id)
        .bind(code)
        .execute(&app.db_pool)
        .await
        .expect("assign role");
    }
    id
}

/// 建立一個 import_pending（外部 PI）計劃，working_content.basic.pi.email = `pi_email`。
async fn seed_import_protocol(app: &TestApp, pi_email: &str) -> Uuid {
    let importer = seed_sd(app).await;
    let sd = seed_sd(app).await;
    let unique = &Uuid::new_v4().to_string()[..8];
    let req = ImportApprovedProtocolRequest {
        title: "PI 開通守衛測試計劃".to_string(),
        pi_user_id: None, // 外部 PI
        study_director_user_id: sd,
        iacuc_no: format!("PIG-{unique}"),
        application_no: Some(format!("APIG-{unique}")),
        working_content: Some(serde_json::json!({
            "basic": { "pi": { "name": "外部李教授" } }
        })),
        start_date: None,
        end_date: None,
        submitted_at: None,
        pre_review_at: None,
        vet_review_at: None,
        committee_first_review_at: None,
        revision_required_at: None,
        committee_second_review_at: None,
        approved_at: None,
        remark: None,
        notice_version_label: None,
        notice_attachment_id: None,
        notice_acknowledged_at: None,
        source_form_version: None,
    };
    let p = ProtocolService::import_approved(&app.db_pool, &SYSTEM_TEST, &req, importer)
        .await
        .expect("外部 PI 匯入應成功");
    // 有信箱時匯入當下就會建好帳號；這裡重現「匯入後才補上信箱」，由人手動開通的情形
    sqlx::query(
        "UPDATE protocols SET working_content = jsonb_set(working_content, '{basic,pi,email}', to_jsonb($2::text)) WHERE id = $1",
    )
    .bind(p.id)
    .bind(pi_email)
    .execute(&app.db_pool)
    .await
    .expect("補上 PI 信箱");
    p.id
}

async fn user_create_audit_count(app: &TestApp, user_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_activity_logs \
         WHERE event_type = 'USER_CREATE' AND entity_type = 'user' AND entity_id = $1",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count USER_CREATE audit")
}

// ── H2：開通新外部 PI 帳號須留 USER_CREATE 稽核 ──
#[tokio::test]
#[serial]
async fn provision_new_pi_writes_user_create_audit() {
    let app = TestApp::spawn().await;
    let pi_email = format!(
        "new-pi-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    let protocol_id = seed_import_protocol(&app, &pi_email).await;

    let (pi_user_id, _email, created_new) =
        ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
            .await
            .expect("開通新 PI 帳號應成功");

    assert!(created_new, "email 不存在時應建立新帳號");
    assert_eq!(
        user_create_audit_count(&app, pi_user_id).await,
        1,
        "新建 PI 帳號必須留下一筆 USER_CREATE 稽核（修復前完全沒有）"
    );
}

// ── H3：email 對應內部帳號 → 拒絕 relink ──
#[tokio::test]
#[serial]
async fn provision_rejects_relink_to_internal_account() {
    let app = TestApp::spawn().await;
    let email = format!(
        "internal-{}@ipigsystem.asia",
        &Uuid::new_v4().to_string()[..8]
    );
    seed_account(&app, &email, true, None).await; // 內部帳號
    let protocol_id = seed_import_protocol(&app, &email).await;

    let err = ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
        .await
        .expect_err("relink 到內部帳號應被拒絕");
    assert!(
        matches!(err, AppError::BusinessRule(_)),
        "應回 BusinessRule(422)（email 衝突屬業務規則，非權限拒絕），實得：{err:?}"
    );
}

// ── H3：email 對應具非 PI 高權角色的帳號 → 拒絕 relink ──
#[tokio::test]
#[serial]
async fn provision_rejects_relink_to_privileged_account() {
    let app = TestApp::spawn().await;
    let email = format!(
        "staff-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    seed_account(&app, &email, false, Some("IACUC_STAFF")).await; // 外部但具高權角色
    let protocol_id = seed_import_protocol(&app, &email).await;

    let err = ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
        .await
        .expect_err("relink 到高權帳號應被拒絕");
    assert!(
        matches!(err, AppError::BusinessRule(_)),
        "應回 BusinessRule(422)（email 衝突屬業務規則，非權限拒絕），實得：{err:?}"
    );
}

// ── 對照：email 對應外部、僅具 PI 角色的帳號 → 允許 relink（不新建） ──
#[tokio::test]
#[serial]
async fn provision_relinks_to_external_pi_only_account() {
    let app = TestApp::spawn().await;
    let email = format!(
        "ext-pi-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    let existing = seed_account(&app, &email, false, Some("PI")).await;
    let protocol_id = seed_import_protocol(&app, &email).await;

    let (pi_user_id, _email, created_new) =
        ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
            .await
            .expect("relink 到外部 PI 帳號應成功");

    assert!(!created_new, "email 已存在外部 PI 帳號時不應新建");
    assert_eq!(pi_user_id, existing, "應 relink 到既有外部 PI 帳號");
}

// ── migration 009：開通完帳號後 pi_is_external 應撥回 false ──
//
// 開通前這份計畫的 PI 是外部佔位（pi_user_id = importer，pi_is_external = true，
// 見 import_approved）；provision_pi_account relink/新建真正的 PI 帳號後，
// pi_user_id 已經是真實、可識別的人，若 pi_is_external 沒有一併撥回 false，
// 裁定 16（PI≠SD）的比對會繼續把這份計畫當成「沒有真正的 PI」而略過，
// 等於白開通——見 services/protocol/pi_provision.rs 的修復說明。
#[tokio::test]
#[serial]
async fn provision_pi_account_clears_pi_is_external_flag() {
    let app = TestApp::spawn().await;
    let pi_email = format!(
        "clears-flag-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    let protocol_id = seed_import_protocol(&app, &pi_email).await;

    let before: bool = sqlx::query_scalar("SELECT pi_is_external FROM protocols WHERE id = $1")
        .bind(protocol_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("read pi_is_external before provision");
    assert!(
        before,
        "匯入的外部 PI 佔位計畫，開通前應標記為 pi_is_external = true"
    );

    ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
        .await
        .expect("開通 PI 帳號應成功");

    let after: bool = sqlx::query_scalar("SELECT pi_is_external FROM protocols WHERE id = $1")
        .bind(protocol_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("read pi_is_external after provision");
    assert!(
        !after,
        "開通真正的 PI 帳號後，pi_is_external 應撥回 false（否則裁定 16 的 PI≠SD 比對會繼續被跳過）"
    );
}

async fn pi_members(app: &TestApp, protocol_id: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar(
        "SELECT user_id FROM user_protocols WHERE protocol_id = $1 AND role_in_protocol = 'PI'",
    )
    .bind(protocol_id)
    .fetch_all(&app.db_pool)
    .await
    .expect("pi members")
}

// ── 換主持人後，匯入者不再以 PI 身分留在計畫上；已殘留的可用工具更正 ──
#[tokio::test]
#[serial]
async fn importer_does_not_stay_as_pi_member() {
    let app = TestApp::spawn().await;
    let pi_email = format!(
        "member-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    let protocol_id = seed_import_protocol(&app, &pi_email).await;
    let (importer, iacuc_no): (Uuid, String) =
        sqlx::query_as("SELECT created_by, iacuc_no FROM protocols WHERE id = $1")
            .bind(protocol_id)
            .fetch_one(&app.db_pool)
            .await
            .expect("protocol");
    let add_importer = || async {
        sqlx::query(
            "INSERT INTO user_protocols (user_id, protocol_id, role_in_protocol, granted_at, granted_by) \
             VALUES ($1, $2, 'PI', NOW(), $1) ON CONFLICT DO NOTHING",
        )
        .bind(importer)
        .bind(protocol_id)
        .execute(&app.db_pool)
        .await
        .expect("importer row");
    };
    add_importer().await;

    let (pi, _, _) = ProtocolService::provision_pi_account(&app.db_pool, &SYSTEM_TEST, protocol_id)
        .await
        .expect("provision");
    assert_eq!(pi_members(&app, protocol_id).await, vec![pi]);

    // 重現修正前留下的資料：匯入者有 PI 成員列、主持人沒有
    sqlx::query("DELETE FROM user_protocols WHERE protocol_id = $1")
        .bind(protocol_id)
        .execute(&app.db_pool)
        .await
        .expect("clear");
    add_importer().await;
    let plans = vec![iacuc_no];
    let fix =
        |apply| ProtocolService::fix_pi_memberships(&app.db_pool, &SYSTEM_TEST, &plans, apply);

    assert!(fix(false).await.expect("preview")[0].stale);
    assert_eq!(
        pi_members(&app, protocol_id).await,
        vec![importer],
        "預覽不寫入"
    );
    assert!(fix(true).await.expect("apply")[0].stale);
    assert_eq!(pi_members(&app, protocol_id).await, vec![pi]);
    assert!(!fix(true).await.expect("rerun")[0].stale, "可重跑");
}

// ── M4：finalize 後（import_pending=false）admin 仍可開通 PI 帳號 ──
#[tokio::test]
#[serial]
async fn admin_can_provision_after_finalize() {
    let app = TestApp::spawn().await;
    let admin_token = app.login_as_admin().await;
    let pi_email = format!(
        "m4-pi-{}@external.example",
        &Uuid::new_v4().to_string()[..8]
    );
    let protocol_id = seed_import_protocol(&app, &pi_email).await;

    // 模擬完成補登：import_pending=false 後 can_manage_import_pending 對所有人回 false
    sqlx::query("UPDATE protocols SET import_pending = false WHERE id = $1")
        .bind(protocol_id)
        .execute(&app.db_pool)
        .await
        .expect("set import_pending=false");

    // M4：admin 不受 import_pending 限制，finalize 後仍可補開通（修復前回 403）
    let res = app
        .auth_post(
            &format!("/api/v1/protocols/{protocol_id}/provision-pi"),
            &serde_json::json!({}),
            &admin_token,
        )
        .await;
    assert_eq!(
        res.status().as_u16(),
        200,
        "admin 在 finalize 後仍應可開通 PI 帳號（M4），實得 {}",
        res.status()
    );
}
