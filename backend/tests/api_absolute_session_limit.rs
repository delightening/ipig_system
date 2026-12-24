//! SEC-AUDIT-009：絕對 session 上限（登入後 24 小時）的回歸測試。
//!
//! 背景：這道上限原本寫在 `SessionManager::update_activity`，但 2026-05-18 heartbeat
//! 改呼叫 `update_activity_by_user` 之後它就沒有任何呼叫端。refresh token 每次
//! rotation 都拿到全新的 `expires_at`，持續使用即可無限續期，上限形同未啟用。
//! 修正後檢查放在 refresh 流程（`AuthService::reject_if_absolute_timeout`），以 token
//! family 的起點計時。
//!
//! 獨立成一支測試檔：認證端點的限流是 process 內共用的 30 次／分鐘，這幾支測試的
//! 登入與 refresh 若併進 `api_auth.rs`，會讓該檔排在後面的測試吃到 429。

mod common;

use serial_test::serial;

async fn refresh(app: &common::TestApp, refresh_token: &str) -> (u16, String) {
    let res = app
        .client
        .post(app.url("/api/v1/auth/refresh"))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await
        .expect("HTTP request failed");
    let status = res.status().as_u16();
    let body = res.text().await.expect("read refresh body");
    (status, body)
}

/// 建一個可登入的一次性使用者並登入，回傳 (user_id, refresh_token)。
///
/// 不用 admin：這幾支測試會回溯 refresh_tokens.created_at，用獨立帳號才不會動到
/// 其他測試共用的 admin token family。
async fn login_fresh_user(app: &common::TestApp, label: &str) -> (uuid::Uuid, String) {
    const PASSWORD: &str = "Absolute$Limit1";
    let id = uuid::Uuid::new_v4();
    let email = format!(
        "abs-limit-{label}-{}@test.local",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let hash = erp_backend::services::AuthService::hash_password(PASSWORD)
        .expect("hash password for test user");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password) \
         VALUES ($1, $2, $3, 'absolute limit test', true, true, false)",
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .execute(&app.db_pool)
    .await
    .expect("insert test user");

    let res = app
        .client
        .post(app.url("/api/v1/auth/login"))
        .json(&serde_json::json!({ "email": email, "password": PASSWORD }))
        .send()
        .await
        .expect("HTTP request failed");
    assert_eq!(res.status(), 200, "一次性使用者應可登入");
    let body: serde_json::Value = res.json().await.expect("parse login response");
    let token = body["refresh_token"]
        .as_str()
        .expect("refresh_token should be present in login response")
        .to_string();
    (id, token)
}

/// 把某使用者 token family 的起點（登入當下那顆 token）回溯到 `hours` 小時前。
/// 只動 `created_at`：`last_used_at` / `expires_at` 維持新鮮，確保擋下來的是絕對上限
/// 而不是 idle timeout 或 token 過期。
async fn backdate_session_start(app: &common::TestApp, user_id: uuid::Uuid, hours: i32) {
    let updated = sqlx::query(
        "UPDATE refresh_tokens SET created_at = NOW() - make_interval(hours => $2) \
         WHERE user_id = $1 AND id = family_id",
    )
    .bind(user_id)
    .bind(hours)
    .execute(&app.db_pool)
    .await
    .expect("backdate family root");
    assert_eq!(updated.rows_affected(), 1, "應恰好有一顆 family 起點 token");
}

async fn live_token_count(app: &common::TestApp, user_id: uuid::Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM refresh_tokens WHERE user_id = $1 AND revoked_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count live refresh tokens")
}

/// 登入未滿上限：refresh 照常成功（回溯 23 小時仍在 24 小時上限內）。
#[tokio::test]
#[serial]
async fn refresh_within_absolute_session_limit_succeeds() {
    let app = common::TestApp::spawn().await;
    let (user_id, token) = login_fresh_user(&app, "within").await;
    backdate_session_start(&app, user_id, 23).await;

    let (status, body) = refresh(&app, &token).await;
    assert_eq!(status, 200, "未滿絕對上限不應被擋，實得 {status}：{body}");
}

/// 登入已滿上限：refresh 被拒，且整個 token family 以 `absolute_timeout` 撤銷。
#[tokio::test]
#[serial]
async fn refresh_past_absolute_session_limit_is_rejected() {
    let app = common::TestApp::spawn().await;
    let (user_id, token) = login_fresh_user(&app, "past").await;
    backdate_session_start(&app, user_id, 25).await;

    let (status, body) = refresh(&app, &token).await;
    assert_eq!(status, 401, "超過絕對上限應回 401，實得 {status}：{body}");
    assert!(
        body.contains(erp_backend::constants::SESSION_ERROR_ABSOLUTE_TIMEOUT),
        "回應應帶絕對上限錯誤碼，實得：{body}"
    );

    assert_eq!(
        live_token_count(&app, user_id).await,
        0,
        "超過上限後不應留下任何可用的 refresh token"
    );
    let reasons: Vec<Option<String>> =
        sqlx::query_scalar("SELECT revoked_reason FROM refresh_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&app.db_pool)
            .await
            .expect("fetch revoke reasons");
    assert!(
        reasons.iter().all(|r| r.as_deref()
            == Some(erp_backend::constants::REFRESH_TOKEN_REVOKED_ABSOLUTE_TIMEOUT)),
        "撤銷原因應為 absolute_timeout，實得 {reasons:?}"
    );
}

/// 上限自**登入**起算：rotation 換到的新 token 不會把時鐘歸零。
/// 這正是修正前的洞：每次 refresh 都拿到全新的 `expires_at`，持續使用即可無限續期。
#[tokio::test]
#[serial]
async fn rotation_does_not_extend_absolute_session_limit() {
    let app = common::TestApp::spawn().await;
    let (user_id, first) = login_fresh_user(&app, "rotate").await;

    let (status, body) = refresh(&app, &first).await;
    assert_eq!(status, 200, "第一次 rotation 應成功：{body}");
    let rotated: serde_json::Value = serde_json::from_str(&body).expect("parse refresh body");
    let second = rotated["refresh_token"].as_str().expect("rotated token");

    // 新 token 剛發出，但這次登入已是 25 小時前的事
    backdate_session_start(&app, user_id, 25).await;

    let (status, body) = refresh(&app, second).await;
    assert_eq!(
        status, 401,
        "剛 rotation 出來的 token 也應受登入時間約束，實得 {status}：{body}"
    );
    assert_eq!(live_token_count(&app, user_id).await, 0);
}

/// 排程收尾：登入滿上限的 `user_sessions` 標為結束，未滿的不受影響。
#[tokio::test]
#[serial]
async fn end_absolute_timeout_only_ends_sessions_past_the_limit() {
    let app = common::TestApp::spawn().await;
    let (user_id, _token) = login_fresh_user(&app, "sessions").await;

    let old_session = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_sessions (id, user_id, started_at, last_activity_at, is_active) \
         VALUES ($1, $2, NOW() - INTERVAL '25 hours', NOW(), true)",
    )
    .bind(old_session)
    .bind(user_id)
    .execute(&app.db_pool)
    .await
    .expect("insert old session");

    erp_backend::services::SessionManager::end_absolute_timeout(&app.db_pool)
        .await
        .expect("end_absolute_timeout");

    let rows: Vec<(uuid::Uuid, bool, Option<String>)> =
        sqlx::query_as("SELECT id, is_active, ended_reason FROM user_sessions WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&app.db_pool)
            .await
            .expect("fetch sessions");

    for (id, is_active, reason) in &rows {
        if *id == old_session {
            assert!(!is_active, "登入滿 25 小時、仍有活動的 session 也應被結束");
            assert_eq!(reason.as_deref(), Some("absolute_timeout"));
        } else {
            assert!(is_active, "剛登入的 session 不應被結束");
        }
    }
    assert!(rows.len() >= 2, "應同時看得到舊 session 與剛登入的 session");
}
