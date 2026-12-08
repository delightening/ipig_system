//! 2FA 失敗上限的回歸測試。
//!
//! 守的規則：同一使用者在視窗內最多只能猜錯 5 次 2FA 驗證碼，之後連正確的碼也要擋下；
//! 停用 2FA 與 2FA 登入兩個入口算同一個上限，且並發請求不能一起闖過上限。
//!
//! 舊行為：
//! - `POST /auth/2fa/disable` 驗證碼錯誤只回 400，不寫 `2fa_failure`、也不查計數，
//!   持有登入 session 的人可以無限次猜 TOTP／備用碼。
//! - 2FA 登入的「計數 → 驗證 → 寫入失敗」是三條各自取連線的語句，沒有鎖。
//!   並發請求全部在寫入前讀到同一個計數，一起通過門檻，實際失敗次數超過上限。
//! - 計數與寫入改到同一個持鎖交易後，失敗紀錄用 `NOW()` 蓋章 ——
//!   `NOW()` 是交易開始時間，不含等鎖的時間，失敗時刻被回填、提早離開視窗。

mod common;

use chrono::{DateTime, Utc};
use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::constants::TWO_FA_ATTEMPT_LOCK_PREFIX;
use erp_backend::services::AuthService;

const PASSWORD: &str = "iPig$ecure1";
const CODE_A: &str = "11111111";
const CODE_B: &str = "22222222";
const WRONG_CODE: &str = "00000000";
/// 與 `verify_2fa_and_load_user` 的上限相同（視窗內失敗 >= 5 次即拒絕）。
const FAILURE_LIMIT: i64 = 5;

/// 建一個已啟用 2FA、只有備用碼可用的使用者，回傳 (user_id, email)。
///
/// `totp_secret_encrypted` 只需非 NULL；內容不是合法 secret，TOTP 比對失敗後落到備用碼路徑。
async fn seed_2fa_user(app: &TestApp) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!("tfa-limit-{}@test.local", &Uuid::new_v4().to_string()[..8]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    let codes = vec![
        AuthService::hash_password(CODE_A).expect("hash code a"),
        AuthService::hash_password(CODE_B).expect("hash code b"),
    ];
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active,
                              must_change_password, totp_enabled, totp_secret_encrypted,
                              totp_backup_codes)
           VALUES ($1, $2, $3, '2fa limit test', true, true, false, true, 'not-a-real-secret', $4)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(&codes)
    .execute(&app.db_pool)
    .await
    .expect("insert 2fa user");
    (id, email)
}

/// 密碼登入第一步：回傳 temp token。
async fn temp_token_for(app: &TestApp, email: &str) -> String {
    let res = app
        .client
        .post(app.url("/api/v1/auth/login"))
        .json(&serde_json::json!({ "email": email, "password": PASSWORD }))
        .send()
        .await
        .expect("login request");
    assert_eq!(res.status().as_u16(), 200, "密碼登入第一步應回 200");
    let body: serde_json::Value = res.json().await.expect("parse login body");
    assert_eq!(body["requires_2fa"], true, "已啟用 2FA 應要求第二步");
    body["temp_token"]
        .as_str()
        .expect("temp_token 應為字串")
        .to_owned()
}

async fn verify_2fa(app: &TestApp, temp_token: &str, code: &str) -> reqwest::Response {
    app.client
        .post(app.url("/api/v1/auth/2fa/verify"))
        .json(&serde_json::json!({ "temp_token": temp_token, "code": code }))
        .send()
        .await
        .expect("2fa verify request")
}

async fn disable_2fa(app: &TestApp, access_token: &str, code: &str) -> u16 {
    app.auth_post(
        "/api/v1/auth/2fa/disable",
        &serde_json::json!({ "password": PASSWORD, "code": code }),
        access_token,
    )
    .await
    .status()
    .as_u16()
}

async fn failure_count(app: &TestApp, user_id: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM login_events WHERE user_id = $1 AND event_type = '2fa_failure'",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count 2fa failures")
}

async fn totp_enabled(app: &TestApp, user_id: Uuid) -> bool {
    sqlx::query_scalar("SELECT totp_enabled FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query totp_enabled")
}

#[tokio::test]
#[serial]
async fn disable_2fa_wrong_codes_are_counted_and_limited() {
    let app = TestApp::spawn().await;
    let (user_id, email) = seed_2fa_user(&app).await;

    // 先用一組備用碼完成 2FA 登入，取得停用端點需要的 access token。
    let temp_token = temp_token_for(&app, &email).await;
    let res = verify_2fa(&app, &temp_token, CODE_A).await;
    assert_eq!(res.status().as_u16(), 200, "備用碼登入應成功");
    let body: serde_json::Value = res.json().await.expect("parse 2fa verify body");
    let access_token = body["access_token"]
        .as_str()
        .expect("access_token 應為字串")
        .to_owned();

    for attempt in 1..=FAILURE_LIMIT {
        let status = disable_2fa(&app, &access_token, WRONG_CODE).await;
        assert_eq!(status, 400, "第 {attempt} 次錯誤驗證碼應回 400");
    }

    // 上限已滿：即使這次給的是正確備用碼，也不得停用 2FA。
    let status = disable_2fa(&app, &access_token, CODE_B).await;
    assert_eq!(
        status, 429,
        "停用 2FA 猜錯 {FAILURE_LIMIT} 次後應被擋下（實得 {status}）"
    );
    assert!(totp_enabled(&app, user_id).await, "被擋下時 2FA 必須仍啟用");
    assert_eq!(
        failure_count(&app, user_id).await,
        FAILURE_LIMIT,
        "每次停用失敗都應留下一筆 2fa_failure"
    );
}

#[tokio::test]
#[serial]
async fn concurrent_2fa_login_failures_cannot_exceed_limit() {
    let app = TestApp::spawn().await;
    let (user_id, email) = seed_2fa_user(&app).await;
    let temp_token = temp_token_for(&app, &email).await;

    // 距上限只剩一次。
    for _ in 0..FAILURE_LIMIT - 1 {
        sqlx::query(
            r#"INSERT INTO login_events (id, user_id, email, event_type, created_at)
               VALUES (gen_random_uuid(), $1, $2, '2fa_failure', NOW())"#,
        )
        .bind(user_id)
        .bind(&email)
        .execute(&app.db_pool)
        .await
        .expect("seed 2fa_failure");
    }

    // 確定性重疊：測試先對 login_events 持 SHARE 鎖（擋 INSERT、不擋 SELECT），
    // 再送兩個錯誤驗證碼的請求，確認兩個都卡住後才放鎖。
    // 舊實作兩個請求都會先讀到「差一次」的計數、一起卡在寫失敗紀錄上，放鎖後雙雙寫入。
    // 有序列化的實作則是一個卡在寫入、另一個卡在等待前者釋放的鎖上。
    let mut lock_tx = app.db_pool.begin().await.expect("begin lock tx");
    sqlx::query("LOCK TABLE login_events IN SHARE MODE")
        .execute(&mut *lock_tx)
        .await
        .expect("lock login_events");

    let release = async {
        let mut blocked = 0_i64;
        for _ in 0..300 {
            blocked = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pg_stat_activity \
                 WHERE datname = current_database() \
                   AND wait_event_type = 'Lock' \
                   AND pid <> pg_backend_pid() \
                   AND (query LIKE '%2fa_failure%' OR wait_event = 'advisory')",
            )
            .fetch_one(&app.db_pool)
            .await
            .expect("query pg_stat_activity");
            if blocked >= 2 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        // 先放鎖再斷言：斷言失敗時也不要讓兩個請求永遠卡著。
        lock_tx.commit().await.expect("release login_events lock");
        assert_eq!(blocked, 2, "兩個請求都應卡住後才放鎖");
    };

    let (a, b, ()) = tokio::join!(
        verify_2fa(&app, &temp_token, WRONG_CODE),
        verify_2fa(&app, &temp_token, WRONG_CODE),
        release,
    );
    let (a, b) = (a.status().as_u16(), b.status().as_u16());

    let failures = failure_count(&app, user_id).await;
    assert!(
        failures <= FAILURE_LIMIT,
        "並發猜錯不得突破上限：實際記錄 {failures} 次失敗（回應 {a} / {b}）"
    );
    assert!(
        a == 429 || b == 429,
        "上限只剩一次時，並發的第二個請求應被擋下（實得 {a} / {b}）"
    );
}

/// 失敗紀錄的 `created_at` 必須是實際失敗的那一刻，不是交易開始的那一刻。
///
/// `begin_2fa_attempt` 在交易內第一件事就是等 `pg_advisory_xact_lock`，而 PostgreSQL 的
/// `NOW()`（= `transaction_timestamp()`）回傳的是交易開始時間，**不含等鎖的時間**
/// （實測：等鎖 8 秒時 `statement_timestamp() - now()` = 7.70 秒）。
/// 用 `NOW()` 蓋章會把失敗時刻回填到等鎖之前，那筆紀錄就提早離開
/// `TWO_FA_LOCKOUT_WINDOW_MINS` 視窗，攻擊者提早拿回失敗額度 —— 視窗內的失敗次數
/// 可以超過 `TWO_FA_LOCKOUT_MAX_FAILURES`。
///
/// 測法：另一條連線先搶下同一把嘗試鎖，確認請求確實卡在鎖上（證明它的交易已經開始、
/// `NOW()` 已經定住）之後才放鎖，然後斷言寫下的 `created_at` 不早於放鎖的時刻。
/// 寫入只可能發生在取得鎖之後，所以這個斷言在正確實作下恆真，不靠 sleep 抓時序。
#[tokio::test]
#[serial]
async fn failure_timestamp_is_not_backdated_to_before_the_lock_wait() {
    let app = TestApp::spawn().await;
    let (user_id, email) = seed_2fa_user(&app).await;
    let temp_token = temp_token_for(&app, &email).await;

    // 先搶下該使用者的 2FA 嘗試鎖，讓接下來的請求必須排隊。
    let mut lock_tx = app.db_pool.begin().await.expect("begin lock tx");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(format!("{TWO_FA_ATTEMPT_LOCK_PREFIX}:{user_id}"))
        .execute(&mut *lock_tx)
        .await
        .expect("acquire 2fa attempt lock");

    let release = async {
        // 等到請求真的卡在 advisory lock 上，紅綠才有分辨力：
        // 卡住代表它的交易已開始，放鎖時刻必晚於它的交易開始時刻。
        let mut waiting = 0_i64;
        for _ in 0..200 {
            waiting = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pg_locks \
                 WHERE locktype = 'advisory' AND NOT granted \
                   AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
            )
            .fetch_one(&app.db_pool)
            .await
            .expect("query pg_locks");
            if waiting >= 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        // 放鎖時刻取自 DB 時鐘（`clock_timestamp()` 不受交易開始時間影響），
        // 與 `created_at` 同一個時鐘才可比。
        let released_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *lock_tx)
            .await
            .expect("read db clock");
        // 先放鎖再斷言：斷言失敗時也不要讓請求永遠卡著。
        lock_tx.commit().await.expect("release 2fa attempt lock");
        assert!(waiting >= 1, "請求應先卡在 2FA 嘗試鎖上，才有等鎖時間可言");
        released_at
    };

    let (res, released_at) = tokio::join!(verify_2fa(&app, &temp_token, WRONG_CODE), release);
    assert_eq!(res.status().as_u16(), 400, "錯誤驗證碼應回 400");

    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "SELECT created_at FROM login_events \
         WHERE user_id = $1 AND event_type = '2fa_failure' \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("read 2fa_failure created_at");

    assert!(
        created_at >= released_at,
        "2fa_failure 的 created_at 被回填到等鎖之前：created_at={created_at}、\
         放鎖於 {released_at}（早了 {:?}）",
        released_at - created_at
    );
}
