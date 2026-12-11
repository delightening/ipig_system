//! 登出（POST /auth/logout）與模擬登入的互動。
//!
//! 模擬登入期間登出時，結束的應是管理員本人的 session 與 refresh token；
//! 被模擬者自己的 session 與 refresh token 不受影響。一般登出的行為不變。
//!
//! 稽核紀錄的操作者（`actor_user_id`）記管理員本人，模擬關係改記在 `after_data`
//! 的註記裡（使用者 2026-12-09 裁定）。

mod common;

use erp_backend::constants::ROLE_PI;
use serial_test::serial;
use uuid::Uuid;

const TARGET_PASSWORD: &str = "Target$Pw1";

struct LoginTokens {
    user_id: Uuid,
    access_token: String,
    refresh_token: String,
}

async fn login_tokens(app: &common::TestApp, email: &str, password: &str) -> LoginTokens {
    let res = app
        .client
        .post(app.url("/api/v1/auth/login"))
        .json(&serde_json::json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login request");
    assert_eq!(res.status(), 200, "login should succeed for {email}");
    let body: serde_json::Value = res.json().await.expect("login body");
    LoginTokens {
        user_id: body["user"]["id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .expect("login body user.id"),
        access_token: body["access_token"]
            .as_str()
            .expect("access_token")
            .to_string(),
        refresh_token: body["refresh_token"]
            .as_str()
            .expect("refresh_token")
            .to_string(),
    }
}

fn admin_password() -> String {
    std::env::var("ADMIN_INITIAL_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "iPig$ecure1".to_string())
}

/// 管理員帳號沿用 common 的登入設定；另外登入一次以取得 refresh token。
async fn login_admin(app: &common::TestApp) -> LoginTokens {
    let token = app.login_as_admin().await;
    let me: serde_json::Value = app
        .auth_get("/api/v1/me", &token)
        .await
        .json()
        .await
        .expect("me body");
    let email = me["email"].as_str().expect("admin email").to_string();
    login_tokens(app, &email, &admin_password()).await
}

/// 建一位可登入、非管理員（PI）的使用者，回傳 email。
async fn seed_pi_user(app: &common::TestApp) -> String {
    let id = Uuid::new_v4();
    let email = format!("t-logout-{}@test.local", &id.simple().to_string()[..8]);
    let hash = erp_backend::services::AuthService::hash_password(TARGET_PASSWORD)
        .expect("hash password for test user");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password) \
         VALUES ($1, $2, $3, 'logout test user', true, true, false)",
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .execute(&app.db_pool)
    .await
    .expect("insert test user");
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) SELECT $1, id FROM roles WHERE code = $2",
    )
    .bind(id)
    .bind(ROLE_PI)
    .execute(&app.db_pool)
    .await
    .expect("assign PI role to test user");
    email
}

async fn active_session_count(app: &common::TestApp, user_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM user_sessions WHERE user_id = $1 AND is_active = true")
        .bind(user_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("count active sessions")
}

async fn refresh_succeeds(app: &common::TestApp, refresh_token: &str) -> bool {
    app.client
        .post(app.url("/api/v1/auth/refresh"))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await
        .expect("refresh request")
        .status()
        .is_success()
}

async fn db_now(app: &common::TestApp) -> chrono::DateTime<chrono::Utc> {
    sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&app.db_pool)
        .await
        .expect("read db clock")
}

async fn logout_event_count_since(
    app: &common::TestApp,
    user_id: Uuid,
    since: chrono::DateTime<chrono::Utc>,
) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM login_events \
         WHERE user_id = $1 AND event_type = 'logout' AND created_at >= $2",
    )
    .bind(user_id)
    .bind(since)
    .fetch_one(&app.db_pool)
    .await
    .expect("count logout events")
}

/// LOGOUT 稽核列中與「誰登出、是否在模擬期間」有關的欄位。
#[derive(Debug, PartialEq, sqlx::FromRow)]
struct LogoutAuditRow {
    actor_user_id: Option<Uuid>,
    entity_id: Option<Uuid>,
    impersonated_by_user_id: Option<Uuid>,
    /// 模擬期間登出才有的註記（取自 `after_data`）；一般登出為 None。
    impersonated_user_id: Option<String>,
    note: Option<String>,
}

/// 回傳 `since` 之後的 LOGOUT 稽核列。
async fn logout_audit_rows_since(
    app: &common::TestApp,
    since: chrono::DateTime<chrono::Utc>,
) -> Vec<LogoutAuditRow> {
    sqlx::query_as(
        "SELECT actor_user_id, entity_id, impersonated_by_user_id, \
                after_data->>'impersonated_user_id' AS impersonated_user_id, \
                after_data->>'note' AS note \
         FROM user_activity_logs \
         WHERE event_type = 'LOGOUT' AND created_at >= $1 ORDER BY created_at",
    )
    .bind(since)
    .fetch_all(&app.db_pool)
    .await
    .expect("read LOGOUT audit rows")
}

async fn start_impersonation(app: &common::TestApp, admin: &LoginTokens, target: Uuid) -> String {
    let reauth = app
        .auth_post(
            "/api/v1/auth/confirm-password",
            &serde_json::json!({ "password": admin_password() }),
            &admin.access_token,
        )
        .await;
    assert_eq!(reauth.status(), 200, "confirm-password should succeed");
    let reauth_body: serde_json::Value = reauth.json().await.expect("reauth body");
    let reauth_token = reauth_body["reauth_token"]
        .as_str()
        .expect("reauth_token")
        .to_string();

    let res = app
        .client
        .post(app.url(&format!("/api/v1/users/{target}/impersonate")))
        .bearer_auth(&admin.access_token)
        .header("X-Reauth-Token", reauth_token)
        .json(&serde_json::json!({}))
        .send()
        .await
        .expect("impersonate request");
    assert_eq!(res.status(), 200, "impersonate should succeed");
    let body: serde_json::Value = res.json().await.expect("impersonate body");
    body["access_token"]
        .as_str()
        .expect("impersonation access_token")
        .to_string()
}

#[tokio::test]
#[serial]
async fn logout_during_impersonation_ends_admin_session_and_keeps_target_session() {
    let app = common::TestApp::spawn().await;
    let admin = login_admin(&app).await;
    let target_email = seed_pi_user(&app).await;
    let target = login_tokens(&app, &target_email, TARGET_PASSWORD).await;

    let impersonation_token = start_impersonation(&app, &admin, target.user_id).await;
    let since = db_now(&app).await;

    let logout = app
        .auth_post("/api/v1/auth/logout", &(), &impersonation_token)
        .await;
    assert_eq!(logout.status(), 200, "logout during impersonation");

    let after = app.auth_get("/api/v1/me", &impersonation_token).await;
    assert_eq!(after.status(), 401, "impersonation token must be revoked");

    assert_eq!(
        active_session_count(&app, target.user_id).await,
        1,
        "impersonated user's own session must stay active"
    );
    assert!(
        refresh_succeeds(&app, &target.refresh_token).await,
        "impersonated user's own refresh token must stay valid"
    );

    assert_eq!(
        active_session_count(&app, admin.user_id).await,
        0,
        "admin's sessions must be ended"
    );
    assert!(
        !refresh_succeeds(&app, &admin.refresh_token).await,
        "admin's refresh token must be revoked"
    );

    assert_eq!(
        logout_event_count_since(&app, admin.user_id, since).await,
        1,
        "logout event is recorded for the admin"
    );
    assert_eq!(
        logout_event_count_since(&app, target.user_id, since).await,
        0,
        "no logout event is recorded for the impersonated user"
    );
    let rows = logout_audit_rows_since(&app, since).await;
    assert_eq!(rows.len(), 1, "exactly one LOGOUT audit row");
    let row = &rows[0];
    assert_eq!(
        row.actor_user_id,
        Some(admin.user_id),
        "LOGOUT audit actor is the administrator, not the impersonated user"
    );
    assert_eq!(
        row.entity_id,
        Some(admin.user_id),
        "entity is the account that was logged out"
    );
    assert_eq!(
        row.impersonated_by_user_id, None,
        "actor is already the real operator, so no SEC-11 marker applies"
    );
    let target_id = target.user_id.to_string();
    assert_eq!(
        row.impersonated_user_id.as_deref(),
        Some(target_id.as_str()),
        "the note keeps the impersonated user's id"
    );
    // 文字照使用者 2026-12-11 的要求：讀起來是「管理員模擬 A 登出」，
    // 與登入側的「管理員 → 模擬登入 → A」對稱。整句比對，換掉措辭會紅。
    let expected_note = format!("管理員模擬 {target_email} 登出");
    assert_eq!(
        row.note.as_deref(),
        Some(expected_note.as_str()),
        "the note must read as the administrator logging out while impersonating"
    );
}

#[tokio::test]
#[serial]
async fn logout_without_impersonation_ends_only_own_session() {
    let app = common::TestApp::spawn().await;
    let bystander_email = seed_pi_user(&app).await;
    let bystander = login_tokens(&app, &bystander_email, TARGET_PASSWORD).await;
    let admin = login_admin(&app).await;
    let since = db_now(&app).await;

    let logout = app
        .auth_post("/api/v1/auth/logout", &(), &admin.access_token)
        .await;
    assert_eq!(logout.status(), 200, "plain logout");

    let after = app.auth_get("/api/v1/me", &admin.access_token).await;
    assert_eq!(after.status(), 401, "access token must be revoked");
    assert_eq!(active_session_count(&app, admin.user_id).await, 0);
    assert!(!refresh_succeeds(&app, &admin.refresh_token).await);

    assert_eq!(active_session_count(&app, bystander.user_id).await, 1);
    assert!(refresh_succeeds(&app, &bystander.refresh_token).await);

    assert_eq!(
        logout_event_count_since(&app, admin.user_id, since).await,
        1
    );
    assert_eq!(
        logout_audit_rows_since(&app, since).await,
        vec![LogoutAuditRow {
            actor_user_id: Some(admin.user_id),
            entity_id: Some(admin.user_id),
            impersonated_by_user_id: None,
            impersonated_user_id: None,
            note: None,
        }]
    );
}
