//! SEC-28：同一帳號登入的裝置超過上限時，最久沒活動的那台要真的不能續用。
//!
//! 修正前只把 `user_sessions` 標成結束，沒有撤銷 refresh token，所以被「踢掉」的
//! 裝置照樣可以一直續期。
//!
//! 獨立成一支測試檔，理由同 `api_absolute_session_limit.rs`：認證端點的限流是
//! process 內共用的。上限值直接傳給 service，不必真的登入十次。

mod common;

use erp_backend::services::SessionManager;
use serial_test::serial;
use uuid::Uuid;

/// 建一個一次性使用者，回傳 (user_id, email, password)。
async fn seed_user(app: &common::TestApp, label: &str) -> (Uuid, String, &'static str) {
    const PASSWORD: &str = "Session$Cap1xx";
    let id = Uuid::new_v4();
    let email = format!(
        "session-cap-{label}-{}@test.local",
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let hash = erp_backend::services::AuthService::hash_password(PASSWORD)
        .expect("hash password for test user");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password) \
         VALUES ($1, $2, $3, 'session cap test', true, true, false)",
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .execute(&app.db_pool)
    .await
    .expect("insert test user");
    (id, email, PASSWORD)
}

/// 每台裝置用自己的 client：harness 的共用 client 開了 cookie store，
/// 會把上一次登入的 cookie 自動帶進下一個請求，分不出裝置。
fn device_client() -> reqwest::Client {
    reqwest::Client::builder()
        .build()
        .expect("build device client")
}

async fn login(app: &common::TestApp, email: &str, password: &str) -> String {
    let res = device_client()
        .post(app.url("/api/v1/auth/login"))
        .json(&serde_json::json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login request failed");
    assert_eq!(res.status(), 200, "一次性使用者應可登入");
    let body: serde_json::Value = res.json().await.expect("parse login response");
    body["refresh_token"]
        .as_str()
        .expect("refresh_token present")
        .to_string()
}

/// 用 refresh token 續期。成功回傳輪替後的新 token，被拒絕回 None。
async fn refresh(app: &common::TestApp, refresh_token: &str) -> Option<String> {
    let res = device_client()
        .post(app.url("/api/v1/auth/refresh"))
        .json(&serde_json::json!({ "refresh_token": refresh_token }))
        .send()
        .await
        .expect("refresh request failed");
    if res.status() != 200 {
        assert!(
            res.status().is_client_error(),
            "被登出的裝置應收到 4xx，實際 {}",
            res.status()
        );
        return None;
    }
    let body: serde_json::Value = res.json().await.expect("parse refresh response");
    Some(
        body["refresh_token"]
            .as_str()
            .expect("refresh_token present")
            .to_string(),
    )
}

/// 把這顆登入 token 對應的 session 改成 `minutes` 分鐘前最後活動。
async fn set_idle_minutes(app: &common::TestApp, refresh_token: &str, minutes: i32) {
    let updated = sqlx::query(
        "UPDATE user_sessions s SET last_activity_at = NOW() - INTERVAL '1 minute' * $2 \
         FROM refresh_tokens t \
         WHERE t.id = s.refresh_token_id AND t.token_hash = encode(sha256($1::bytea), 'hex')",
    )
    .bind(refresh_token.as_bytes())
    .bind(minutes)
    .execute(&app.db_pool)
    .await
    .expect("age the session");
    assert_eq!(updated.rows_affected(), 1, "應剛好對到一個 session");
}

async fn enforce_cap(app: &common::TestApp, user_id: Uuid, cap: i64) {
    SessionManager::end_excess_sessions(&app.db_pool, user_id, cap)
        .await
        .expect("enforce session cap");
}

/// 超過上限：最久沒活動的裝置不能續用，其他裝置不受影響。
/// 最久沒活動的那台刻意選「較晚登入」的，證明看的是活動時間而不是登入先後。
#[tokio::test]
#[serial]
async fn least_recently_active_device_is_logged_out() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "lru").await;
    let first = login(&app, &email, password).await;
    let second = login(&app, &email, password).await;
    let third = login(&app, &email, password).await;
    set_idle_minutes(&app, &first, 5).await;
    set_idle_minutes(&app, &second, 60).await;

    enforce_cap(&app, user_id, 2).await;
    // 撤銷後 5 秒內的重試一律不發警報；往前推一分鐘，才驗得到「之後重試也不誤報」
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = revoked_at - INTERVAL '1 minute' \
         WHERE user_id = $1 AND revoked_reason = 'session_limit'",
    )
    .bind(user_id)
    .execute(&app.db_pool)
    .await
    .expect("age the revocation");

    assert!(
        refresh(&app, &second).await.is_none(),
        "最久沒活動的裝置應不能續用"
    );
    assert!(refresh(&app, &first).await.is_some(), "較活躍的裝置應保留");
    assert!(refresh(&app, &third).await.is_some(), "剛登入的裝置應保留");

    let reasons: Vec<String> = sqlx::query_scalar(
        "SELECT ended_reason FROM user_sessions WHERE user_id = $1 AND is_active = false",
    )
    .bind(user_id)
    .fetch_all(&app.db_pool)
    .await
    .expect("load ended sessions");
    assert_eq!(reasons, vec!["session_limit".to_string()]);

    // 被登出的裝置重試不是 token 外流，不應產生安全警報
    // （只看重用警報：非工作時間跑測試時，登入本身會另外產生 unusual_login）
    let alerts: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM security_alerts WHERE user_id = $1 AND alert_type = $2",
    )
    .bind(user_id)
    .bind(erp_backend::constants::SEC_EVENT_REFRESH_TOKEN_REUSE)
    .fetch_one(&app.db_pool)
    .await
    .expect("count alerts");
    assert_eq!(alerts, 0, "超過上限的登出不應觸發 token 重用警報");
}

/// session 只連到登入當下那顆 token；輪替過的裝置也要登得出去。
#[tokio::test]
#[serial]
async fn device_with_rotated_token_is_logged_out() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "rotated").await;
    let old_device = login(&app, &email, password).await;
    set_idle_minutes(&app, &old_device, 60).await;
    let rotated = refresh(&app, &old_device)
        .await
        .expect("上限生效前應可續期");
    let new_device = login(&app, &email, password).await;

    enforce_cap(&app, user_id, 1).await;

    assert!(
        refresh(&app, &rotated).await.is_none(),
        "輪替後的 token 也應被撤銷"
    );
    assert!(refresh(&app, &new_device).await.is_some());
}

/// 沒超過上限時誰都不動；別人的裝置也不受影響。
#[tokio::test]
#[serial]
async fn devices_within_the_cap_and_other_users_are_untouched() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "within").await;
    let (_, other_email, other_password) = seed_user(&app, "other").await;
    let device = login(&app, &email, password).await;
    let other = login(&app, &other_email, other_password).await;

    enforce_cap(&app, user_id, 1).await;

    assert!(refresh(&app, &device).await.is_some());
    assert!(refresh(&app, &other).await.is_some());
}
