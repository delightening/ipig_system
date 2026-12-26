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
//!
//! 最後一條同時是成功路徑的規則：2FA 驗證的每個時間戳都在嘗試鎖之後才寫，
//! 所以都必須用 `statement_timestamp()`，不能用交易開始時刻。失敗紀錄的
//! `created_at` 與成功時的 `users.last_login_at` 各有一個測試守著。

mod common;

use std::time::Duration;

use chrono::{DateTime, Utc};
use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::config::Config;
use erp_backend::constants::{TWO_FA_ATTEMPT_LOCK_PREFIX, TWO_FA_LOCKOUT_WINDOW_MINS};
use erp_backend::services::AuthService;

const PASSWORD: &str = "iPig$ecure1";
const CODE_A: &str = "11111111";
const CODE_B: &str = "22222222";
const WRONG_CODE: &str = "00000000";
/// 與 `verify_2fa_and_load_user` 的上限相同（視窗內失敗 >= 5 次即拒絕）。
const FAILURE_LIMIT: i64 = 5;
/// 確認請求已卡在嘗試鎖上之後，再多持鎖這麼久：回填量至少這麼多，
/// 時間戳測試的紅綠差距不靠排程運氣，也不會被時鐘毫秒級誤差蓋過。
const LOCK_HOLD_AFTER_BLOCKED: Duration = Duration::from_millis(1500);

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

async fn disable_2fa(app: &TestApp, access_token: &str, code: &str) -> reqwest::Response {
    app.auth_post(
        "/api/v1/auth/2fa/disable",
        &serde_json::json!({ "password": PASSWORD, "code": code }),
        access_token,
    )
    .await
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

/// 等到「被 `blocker_pid` 這條連線（直接或間接）卡住」的 session 數達到 `want`，回傳實際數字。
///
/// 只數這條鎖持有者造成的等待鏈：用 `pg_blocking_pids` 一層層往外追，所以同一顆測試庫裡
/// 其他 test binary 的等待者算不進來。先前的寫法數的是「本資料庫所有 `wait_event = 'advisory'`
/// 的等待者」，不相干的等待者會讓這裡提早放鎖：並行測試的兩個請求因此可能根本沒重疊，
/// 時間戳測試則可能在受測請求的交易還沒開始前就放鎖——那一刻起 `NOW()` 的錯誤實作也會
/// 蓋出晚於放鎖時刻的 `created_at`，測試照樣綠。
///
/// `UNION`（非 `UNION ALL`）負責去重，等待圖萬一成環也會收斂。
async fn wait_for_sessions_blocked_by(app: &TestApp, blocker_pid: i32, want: i64) -> i64 {
    let mut blocked = 0_i64;
    for _ in 0..300 {
        blocked = sqlx::query_scalar(
            "WITH RECURSIVE chain(pid) AS ( \
                 SELECT $1::int \
               UNION \
                 SELECT a.pid FROM pg_stat_activity a JOIN chain c \
                      ON c.pid = ANY (pg_blocking_pids(a.pid)) \
                  WHERE a.datname = current_database() \
                    AND a.wait_event_type = 'Lock' \
             ) \
             SELECT COUNT(*) FROM chain WHERE pid <> $1::int",
        )
        .bind(blocker_pid)
        .fetch_one(&app.db_pool)
        .await
        .expect("query blocked session chain");
        if blocked >= want {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    blocked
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
        let status = disable_2fa(&app, &access_token, WRONG_CODE)
            .await
            .status()
            .as_u16();
        assert_eq!(status, 400, "第 {attempt} 次錯誤驗證碼應回 400");
    }

    // 上限已滿：即使這次給的是正確備用碼，也不得停用 2FA。
    let res = disable_2fa(&app, &access_token, CODE_B).await;
    let status = res.status().as_u16();
    assert_eq!(
        status, 429,
        "停用 2FA 猜錯 {FAILURE_LIMIT} 次後應被擋下（實得 {status}）"
    );

    // 擋下的訊息必須指向真正的解除條件：等視窗過去。
    // 鎖定依據是「視窗內的 `2fa_failure` 事件數」這個滑動視窗，重新登入**不會**清掉
    // 這些事件，重登後的 2FA 步驟會撞到同一個上限、同樣回 429。叫使用者重新登入是
    // 把人送進一個解不開的迴圈，所以這裡連「重新登入」四個字都不准出現。
    let body: serde_json::Value = res.json().await.expect("parse disable 2fa error body");
    let message = body["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&format!("{TWO_FA_LOCKOUT_WINDOW_MINS} 分鐘後再試")),
        "被擋下的訊息應告知等 {TWO_FA_LOCKOUT_WINDOW_MINS} 分鐘後再試（實得「{message}」）"
    );
    assert!(
        !message.contains("重新登入"),
        "重新登入清不掉視窗內的失敗事件，訊息不該叫使用者重新登入（實得「{message}」）"
    );

    assert!(totp_enabled(&app, user_id).await, "被擋下時 2FA 必須仍啟用");
    assert_eq!(
        failure_count(&app, user_id).await,
        FAILURE_LIMIT,
        "每次停用失敗都應留下一筆 2fa_failure"
    );
}

/// 停用 2FA 時密碼打錯要回 400：回 401 會讓前端重送（多算一次失敗）再把人登出。
#[tokio::test]
#[serial]
async fn disable_2fa_wrong_password_returns_400_and_counts_once() {
    let app = TestApp::spawn().await;
    let (user_id, email) = seed_2fa_user(&app).await;
    let temp_token = temp_token_for(&app, &email).await;
    let res = verify_2fa(&app, &temp_token, CODE_A).await;
    let body: serde_json::Value = res.json().await.expect("parse 2fa verify body");
    let access_token = body["access_token"]
        .as_str()
        .expect("access_token 應為字串");

    let res = app
        .auth_post(
            "/api/v1/auth/2fa/disable",
            &serde_json::json!({ "password": "wrong-password", "code": CODE_B }),
            access_token,
        )
        .await;
    assert_eq!(res.status().as_u16(), 400, "密碼錯誤應回 400，不是 401");

    let failures: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM login_events WHERE user_id = $1 AND event_type = 'reauth_failure'",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("count reauth failures");
    assert_eq!(failures, 1, "一次打錯只記一筆失敗");
    assert!(totp_enabled(&app, user_id).await, "密碼錯誤不得停用 2FA");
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
    // 等待鏈的根：只數「被這條連線卡住」的 session，排除同一顆測試庫裡其他測試的等待者。
    let lock_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock_tx)
        .await
        .expect("lock tx backend pid");

    let release = async {
        // 預期的等待鏈恰好兩層：一個請求卡在寫 `2fa_failure`（被本測試的 SHARE 鎖擋住），
        // 另一個卡在等前者釋放的 2FA 嘗試鎖（被前者擋住）。
        let blocked = wait_for_sessions_blocked_by(&app, lock_pid, 2).await;
        // 先放鎖再斷言：斷言失敗時也不要讓兩個請求永遠卡著。
        lock_tx.commit().await.expect("release login_events lock");
        assert_eq!(blocked, 2, "兩個請求都應卡在本測試的鎖鏈上後才放鎖");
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
    // 等待鏈的根：這條連線只持有上面那把嘗試鎖，所以「被它卡住」就等於「卡在這把鎖上」。
    let lock_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock_tx)
        .await
        .expect("lock tx backend pid");

    let release = async {
        // 等到請求真的卡在**本測試這把**嘗試鎖上，紅綠才有分辨力：
        // 卡住代表它的交易已開始，放鎖時刻必晚於它的交易開始時刻。
        let waiting = wait_for_sessions_blocked_by(&app, lock_pid, 1).await;
        // 放鎖時刻取自 DB 時鐘（`clock_timestamp()` 不受交易開始時間影響），
        // 與 `created_at` 同一個時鐘才可比。
        let released_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *lock_tx)
            .await
            .expect("read db clock");
        // 先放鎖再斷言：斷言失敗時也不要讓請求永遠卡著。
        lock_tx.commit().await.expect("release 2fa attempt lock");
        assert!(
            waiting >= 1,
            "請求應先卡在本測試這把 2FA 嘗試鎖上，才有等鎖時間可言"
        );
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

/// 驗證成功寫下的 `last_login_at` 必須是真正登入的那一刻，不是交易開始的那一刻。
///
/// 與上面失敗紀錄同源：`verify_2fa_and_load_user` 的交易第一件事就是等
/// `pg_advisory_xact_lock`，`NOW()`（= `transaction_timestamp()`）在等鎖之前就定住。
/// 成功路徑的 `UPDATE users SET last_login_at = ...` 若用 `NOW()`，等鎖 N 秒就把最後
/// 登入時間回填 N 秒，稽核與「最後登入」顯示看到的是排隊前的時刻而非登入時刻。
///
/// 直接呼叫 service、不走 HTTP：handler 在這個函式之後還會跑 `issue_login_tokens`，
/// 它在 pool 上另下一條 `UPDATE users SET last_login_at = NOW()`（自動提交，`NOW()`
/// 等於當下），把回填值蓋掉，所以 HTTP 路徑照不出這個回填。本測試守的是
/// `verify_2fa_and_load_user` 自己寫下的那個時間戳。
#[tokio::test]
#[serial]
async fn successful_2fa_last_login_is_not_backdated_to_before_the_lock_wait() {
    let app = TestApp::spawn().await;
    let (user_id, _email) = seed_2fa_user(&app).await;
    let config = Config::from_env().expect("build Config from env");
    let temp_token =
        AuthService::generate_2fa_temp_token(&config, user_id).expect("generate 2fa temp token");

    // 先搶下該使用者的 2FA 嘗試鎖，讓接下來的驗證必須排隊。
    let mut lock_tx = app.db_pool.begin().await.expect("begin lock tx");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
        .bind(format!("{TWO_FA_ATTEMPT_LOCK_PREFIX}:{user_id}"))
        .execute(&mut *lock_tx)
        .await
        .expect("acquire 2fa attempt lock");
    // 等待鏈的根：這條連線只持有上面那把嘗試鎖，所以「被它卡住」就等於「卡在這把鎖上」。
    let lock_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock_tx)
        .await
        .expect("lock tx backend pid");

    let release = async {
        // 等到驗證真的卡在**本測試這把**嘗試鎖上，紅綠才有分辨力：
        // 卡住代表它的交易已開始，放鎖時刻必晚於它的交易開始時刻。
        let waiting = wait_for_sessions_blocked_by(&app, lock_pid, 1).await;
        tokio::time::sleep(LOCK_HOLD_AFTER_BLOCKED).await;
        // 放鎖時刻取自 DB 時鐘（`clock_timestamp()` 不受交易開始時間影響），
        // 與 `last_login_at` 同一個時鐘才可比。
        let released_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *lock_tx)
            .await
            .expect("read db clock");
        // 先放鎖再斷言：斷言失敗時也不要讓驗證永遠卡著。
        lock_tx.commit().await.expect("release 2fa attempt lock");
        assert!(
            waiting >= 1,
            "驗證應先卡在本測試這把 2FA 嘗試鎖上，才有等鎖時間可言"
        );
        released_at
    };

    let (verified, released_at) = tokio::join!(
        AuthService::verify_2fa_and_load_user(&app.db_pool, &config, &temp_token, CODE_A, None),
        release,
    );
    let verified = verified.expect("正確的備用碼應驗證成功");
    assert_eq!(verified.id, user_id, "應回傳受測的使用者");

    let last_login_at: DateTime<Utc> = sqlx::query_scalar::<_, Option<DateTime<Utc>>>(
        "SELECT last_login_at FROM users WHERE id = $1",
    )
    .bind(user_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("read last_login_at")
    .expect("驗證成功後 last_login_at 不應為 NULL");

    assert!(
        last_login_at >= released_at,
        "last_login_at 被回填到等鎖之前：last_login_at={last_login_at}、\
         放鎖於 {released_at}（早了 {:?}）",
        released_at - last_login_at
    );
}
