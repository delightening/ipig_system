//! `user_sessions` 與裝置的對應（改善點：session 追蹤）。
//!
//! 背景：`user_sessions.refresh_token_id` 這個欄位一直都在，但登入時從來沒有寫入。
//! heartbeat 因此認不出請求來自哪個裝置，只能更新「該使用者最近開始的那個 session」。
//! 同一個人用兩台裝置時，舊裝置的活動全部記在新裝置的 session 上，舊裝置的 session
//! 看起來像閒置，會被 timeout 排程當成不活躍而結束。
//!
//! 修正後：登入時把 session 連到發出的 refresh token；heartbeat 用 refresh token 所屬
//! 的 family 找回對應的 session。
//!
//! 獨立成一支測試檔，理由同 `api_absolute_session_limit.rs`：認證端點的限流是
//! process 內共用的。

mod common;

use serial_test::serial;
use uuid::Uuid;

/// 一台「裝置」：登入後各自持有的 access token 與 refresh token。
struct Device {
    access_token: String,
    refresh_token: String,
}

#[derive(sqlx::FromRow, Debug)]
struct SessionRow {
    id: Uuid,
    refresh_token_id: Option<Uuid>,
    page_view_count: i32,
}

/// 建一個一次性使用者，回傳 (user_id, email, password)。
async fn seed_user(app: &common::TestApp, label: &str) -> (Uuid, String, &'static str) {
    const PASSWORD: &str = "Session$Track1";
    let id = Uuid::new_v4();
    let email = format!(
        "session-track-{label}-{}@test.local",
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let hash = erp_backend::services::AuthService::hash_password(PASSWORD)
        .expect("hash password for test user");
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active, must_change_password) \
         VALUES ($1, $2, $3, 'session tracking test', true, true, false)",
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

async fn login(app: &common::TestApp, email: &str, password: &str) -> Device {
    let res = device_client()
        .post(app.url("/api/v1/auth/login"))
        .json(&serde_json::json!({ "email": email, "password": password }))
        .send()
        .await
        .expect("login request failed");
    assert_eq!(res.status(), 200, "一次性使用者應可登入");
    let body: serde_json::Value = res.json().await.expect("parse login response");
    Device {
        access_token: body["access_token"]
            .as_str()
            .expect("access_token present")
            .to_string(),
        refresh_token: body["refresh_token"]
            .as_str()
            .expect("refresh_token present")
            .to_string(),
    }
}

/// 送一次 heartbeat。`with_cookie` 決定要不要像瀏覽器一樣帶上 refresh token cookie。
async fn heartbeat(app: &common::TestApp, device: &Device, with_cookie: bool) {
    let mut request = device_client()
        .post(app.url("/api/v1/auth/heartbeat"))
        .bearer_auth(&device.access_token)
        .json(&serde_json::json!({}));
    if with_cookie {
        request = request.header(
            reqwest::header::COOKIE,
            format!("refresh_token={}", device.refresh_token),
        );
    }
    let res = request.send().await.expect("heartbeat request failed");
    assert_eq!(res.status(), 200, "heartbeat 應回 200");
}

/// 該使用者的 active sessions，依開始時間由舊到新。
async fn sessions_of(app: &common::TestApp, user_id: Uuid) -> Vec<SessionRow> {
    sqlx::query_as(
        "SELECT id, refresh_token_id, page_view_count FROM user_sessions \
         WHERE user_id = $1 AND is_active = true ORDER BY started_at ASC",
    )
    .bind(user_id)
    .fetch_all(&app.db_pool)
    .await
    .expect("load sessions")
}

async fn page_views(app: &common::TestApp, session_id: Uuid) -> i32 {
    sqlx::query_scalar("SELECT page_view_count FROM user_sessions WHERE id = $1")
        .bind(session_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("load page_view_count")
}

/// 登入後，session 應連到這次登入發出的 refresh token。
#[tokio::test]
#[serial]
async fn login_links_the_session_to_its_refresh_token() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "link").await;

    let _device = login(&app, &email, password).await;

    let sessions = sessions_of(&app, user_id).await;
    assert_eq!(sessions.len(), 1, "一次登入應有一個 active session");
    let linked_token = sessions[0]
        .refresh_token_id
        .expect("登入後 refresh_token_id 不應為 NULL");

    // 只登入過一次，所以該使用者名下唯一那顆 refresh token 就是這次發的
    let issued_tokens: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM refresh_tokens WHERE user_id = $1")
            .bind(user_id)
            .fetch_all(&app.db_pool)
            .await
            .expect("load refresh tokens");
    assert_eq!(issued_tokens.len(), 1, "一次登入應只有一顆 refresh token");
    let issued_token = issued_tokens[0];
    assert_eq!(
        linked_token, issued_token,
        "session 應連到這次登入發出的那顆 refresh token"
    );
}

/// 兩台裝置：舊裝置的 heartbeat 要記在舊裝置自己的 session，不能記到新裝置上。
#[tokio::test]
#[serial]
async fn heartbeat_updates_the_callers_own_session() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "two-devices").await;

    let older = login(&app, &email, password).await;
    // 讓兩個 session 的 started_at 明確分出先後
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let _newer = login(&app, &email, password).await;

    let sessions = sessions_of(&app, user_id).await;
    assert_eq!(sessions.len(), 2, "兩次登入應有兩個 active sessions");
    let (older_session, newer_session) = (&sessions[0], &sessions[1]);

    heartbeat(&app, &older, true).await;

    assert_eq!(
        page_views(&app, older_session.id).await,
        older_session.page_view_count + 1,
        "舊裝置的 heartbeat 應記在舊裝置的 session"
    );
    assert_eq!(
        page_views(&app, newer_session.id).await,
        newer_session.page_view_count,
        "新裝置的 session 不應被別台裝置的 heartbeat 更新"
    );
}

/// refresh token 輪替後換了一顆新的，heartbeat 仍要找得到同一個 session。
#[tokio::test]
#[serial]
async fn heartbeat_follows_the_session_across_token_rotation() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "rotation").await;

    let older = login(&app, &email, password).await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let _newer = login(&app, &email, password).await;
    let sessions = sessions_of(&app, user_id).await;
    let (older_session, newer_session) = (&sessions[0], &sessions[1]);

    let res = device_client()
        .post(app.url("/api/v1/auth/refresh"))
        .json(&serde_json::json!({ "refresh_token": older.refresh_token }))
        .send()
        .await
        .expect("refresh request failed");
    assert_eq!(res.status(), 200, "refresh 應成功");
    let body: serde_json::Value = res.json().await.expect("parse refresh response");
    let rotated = Device {
        access_token: body["access_token"]
            .as_str()
            .expect("access_token present")
            .to_string(),
        refresh_token: body["refresh_token"]
            .as_str()
            .expect("refresh_token present")
            .to_string(),
    };
    assert_ne!(
        rotated.refresh_token, older.refresh_token,
        "輪替後應拿到不同的 refresh token"
    );

    heartbeat(&app, &rotated, true).await;

    assert_eq!(
        page_views(&app, older_session.id).await,
        older_session.page_view_count + 1,
        "輪替後的 token 仍應對到原本的 session"
    );
    assert_eq!(
        page_views(&app, newer_session.id).await,
        newer_session.page_view_count
    );
}

/// 不帶 cookie 的用戶端（只有 bearer token）認不出裝置，維持舊行為：更新最近的 session。
#[tokio::test]
#[serial]
async fn heartbeat_without_cookie_falls_back_to_latest_session() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "fallback").await;

    let older = login(&app, &email, password).await;
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let _newer = login(&app, &email, password).await;
    let sessions = sessions_of(&app, user_id).await;
    let (older_session, newer_session) = (&sessions[0], &sessions[1]);

    heartbeat(&app, &older, false).await;

    assert_eq!(
        page_views(&app, newer_session.id).await,
        newer_session.page_view_count + 1,
        "沒有 cookie 時退回更新最近開始的 session"
    );
    assert_eq!(
        page_views(&app, older_session.id).await,
        older_session.page_view_count
    );
}

/// 上線前就存在的 session 沒有連結：即使帶了 cookie 也要退回舊行為，不能變成沒人更新。
#[tokio::test]
#[serial]
async fn heartbeat_for_unlinked_session_still_updates_something() {
    let app = common::TestApp::spawn().await;
    let (user_id, email, password) = seed_user(&app, "legacy").await;

    let device = login(&app, &email, password).await;
    sqlx::query("UPDATE user_sessions SET refresh_token_id = NULL WHERE user_id = $1")
        .bind(user_id)
        .execute(&app.db_pool)
        .await
        .expect("simulate a pre-existing unlinked session");
    let before = sessions_of(&app, user_id).await;
    assert_eq!(before.len(), 1);

    heartbeat(&app, &device, true).await;

    assert_eq!(
        page_views(&app, before[0].id).await,
        before[0].page_view_count + 1,
        "沒有連結的 session 仍應被 heartbeat 更新"
    );
}
