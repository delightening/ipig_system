//! 鎖定計數的時間戳不得回填到「等鎖之前」的回歸測試。
//!
//! 登入帳號鎖定（[`AuthService::validate_credentials`]）與 step-up 密碼重驗鎖定
//! （[`AuthService::verify_password_by_id`]）都把「數失敗」與「寫失敗」收進同一個
//! 持 `pg_advisory_xact_lock` 的交易，以消掉 TOCTOU。但 PostgreSQL 的 `NOW()`
//! 是 `transaction_timestamp()`，回傳的是**交易開始時刻**，**不含**等那把 advisory
//! lock 的時間（實測：等鎖 8 秒時 `statement_timestamp() - now()` = 7.70 秒）。
//! 兩處的 `NOW()` 因此都不代表「現在」：
//!
//! - 失敗寫入用 `NOW()` 蓋章 → `created_at` 被回填到等鎖之前，那筆紀錄提早離開
//!   鎖定視窗，攻擊者提早拿回失敗額度 → 視窗內的實際失敗次數可超過上限。
//! - 視窗比較用 `NOW()` → 基準比實際查詢時刻早，把早該出窗的失敗也算進來，
//!   鎖定時間比設計的視窗長。方向相反，但同樣不是設計意圖。
//!
//! 測法不靠 sleep 抓時序：另一條連線先搶下同一把 advisory lock，確認請求確實被它
//! 擋住（證明該請求的交易已開始、`NOW()` 已經定住）之後才放鎖，再斷言寫下的
//! `created_at` 不早於放鎖時刻。失敗寫入只可能發生在取得鎖之後，所以這個斷言在
//! 正確實作下恆真。
//!
//! 兩顆測試都釘「寫入端」。視窗比較端的方向是「鎖得比設計更久」（偏保守、非放寬
//! 上限），要寫成測試得讓失敗紀錄剛好坐在視窗邊界上、再用毫秒級餘裕比時序，
//! 代價與脆弱度都不值得，故留給程式碼註解與本檔的機制說明。

mod common;

use chrono::{DateTime, Utc};
use common::TestApp;
use serial_test::serial;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use erp_backend::config::Config;
use erp_backend::models::LoginRequest;
use erp_backend::services::AuthService;
use erp_backend::AppError;

const TEST_PASSWORD: &str = "iPig$ecure1";
const WRONG_PASSWORD: &str = "iPig$ecure1-wrong";

/// 建立啟用中的專屬測試使用者（密碼為 `TEST_PASSWORD`）。
///
/// 用獨立帳號而非預設 admin：失敗紀錄會累積在該帳號上，借用 admin 會污染其他
/// 測試的鎖定計數。
async fn seed_active_user(pool: &PgPool) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!(
        "lockout-window-{}@test.local",
        &Uuid::new_v4().to_string()[..8]
    );
    let hash = AuthService::hash_password(TEST_PASSWORD).expect("hash password");
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password)
           VALUES ($1, $2, $3, 'lockout window user', true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .execute(pool)
    .await
    .expect("insert user");
    (id, email)
}

/// 本測試專用的 Config。
///
/// **必須顯式打開鎖定**：CI 的 cargo test / coverage job 設了
/// `DISABLE_ACCOUNT_LOCKOUT=true`（見 .github/workflows/ci.yml），`Config::from_env()`
/// 會照單全收，於是 `validate_credentials` 連 advisory lock 都不押、整段跳過——
/// 而那把鎖正是本測試的前提。不從環境繼承這個旗標，本機與 CI 才會得到同一個結果。
fn lockout_enabled_config() -> Config {
    let mut config = Config::from_env().expect("build config");
    config.disable_account_lockout = false;
    config
}

/// 先搶下受測路徑要用的那把 advisory lock，把受測請求逼進「等鎖」狀態。
///
/// 分兩段是必要的：鎖必須在請求開始**之前**就到手，否則請求可能先拿到鎖、
/// 根本沒有等鎖時間可言，測試就失去紅綠分辨力。
struct LockHolder {
    tx: Transaction<'static, Postgres>,
    pid: i32,
}

impl LockHolder {
    /// 以 `lock_key` 搶鎖。key 必須與受測路徑所用的字串逐字相同
    /// （`hashtext(key)`），否則擋不到它。
    async fn acquire(pool: &PgPool, lock_key: &str) -> Self {
        let mut tx = pool.begin().await.expect("begin lock tx");
        // 記下自己的 backend pid，用來認出「被我擋住的那個請求」。
        let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *tx)
            .await
            .expect("read lock holder backend pid");
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
            .bind(lock_key)
            .execute(&mut *tx)
            .await
            .expect("acquire advisory lock");
        Self { tx, pid }
    }

    /// 等到真的有人被這把鎖擋住才放鎖，回傳放鎖時刻。
    ///
    /// 時刻取自 DB 的 `clock_timestamp()`（不受交易開始時間影響），與 `created_at`
    /// 同一個時鐘才可比。用 `pg_blocking_pids` 只認「被我這個 pid 擋住的」，
    /// 不去數全庫的 advisory 等待者——後者會被同時執行的其他測試干擾。
    async fn release_when_blocked(mut self, pool: &PgPool) -> DateTime<Utc> {
        let mut blocked = 0_i64;
        for _ in 0..200 {
            blocked = sqlx::query_scalar(
                "SELECT COUNT(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(self.pid)
            .fetch_one(pool)
            .await
            .expect("query pg_blocking_pids");
            if blocked >= 1 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let released_at: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *self.tx)
            .await
            .expect("read db clock");
        // 先放鎖再斷言：斷言失敗時也不要讓受測請求永遠卡著。
        self.tx.commit().await.expect("release advisory lock");
        assert!(
            blocked >= 1,
            "受測請求應先被這把 advisory lock 擋住，才有等鎖時間可言"
        );
        released_at
    }
}

/// 讀該使用者最新一筆指定型別的 login_events 時間戳。
async fn latest_event_created_at(pool: &PgPool, user_id: Uuid, event_type: &str) -> DateTime<Utc> {
    sqlx::query_scalar(
        "SELECT created_at FROM login_events \
         WHERE user_id = $1 AND event_type = $2 \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(event_type)
    .fetch_one(pool)
    .await
    .expect("read login_event created_at")
}

/// step-up 密碼重驗：`reauth_failure` 的 `created_at` 必須是實際失敗的那一刻。
///
/// `verify_password_by_id` 在交易內第一件事就是等 `pg_advisory_xact_lock`
/// （key = user id），失敗寫入排在等鎖、計數與 Argon2 驗證之後。用 `NOW()` 蓋章
/// 會把失敗時刻回填到等鎖之前，該筆紀錄提早離開 `STEP_UP_LOCKOUT_WINDOW_MINS`
/// 視窗 → 視窗內的失敗次數可超過 `STEP_UP_LOCKOUT_MAX_ATTEMPTS`。
#[tokio::test]
#[serial]
async fn reauth_failure_timestamp_is_not_backdated_to_before_the_lock_wait() {
    let app = TestApp::spawn().await;
    let (user_id, _email) = seed_active_user(&app.db_pool).await;

    // key 與 verify_password_by_id 一致：hashtext(user_id 的字串形式)。
    let holder = LockHolder::acquire(&app.db_pool, &user_id.to_string()).await;

    let (result, released_at) = tokio::join!(
        AuthService::verify_password_by_id(&app.db_pool, user_id, WRONG_PASSWORD),
        holder.release_when_blocked(&app.db_pool)
    );
    assert!(
        matches!(result, Err(AppError::Unauthorized)),
        "錯誤密碼的 step-up 重驗應回 Unauthorized，實際: {result:?}"
    );

    let created_at = latest_event_created_at(&app.db_pool, user_id, "reauth_failure").await;
    assert!(
        created_at >= released_at,
        "reauth_failure 的 created_at 被回填到等鎖之前：created_at={created_at}、\
         放鎖於 {released_at}（早了 {:?}）",
        released_at - created_at
    );
}

/// 登入帳號鎖定：`login_failure` 的 `created_at` 必須是實際失敗的那一刻。
///
/// `validate_credentials` 在交易內第一件事就是等 `pg_advisory_xact_lock`
/// （key = 送出的 email），失敗寫入排在等鎖、計數與 Argon2 驗證之後。用 `NOW()`
/// 蓋章會把失敗時刻回填到等鎖之前，該筆紀錄提早離開
/// `account_lockout_duration_minutes` 視窗 → 視窗內的失敗次數可超過
/// `account_lockout_max_attempts`，帳號鎖定的上限保證失效。
#[tokio::test]
#[serial]
async fn login_failure_timestamp_is_not_backdated_to_before_the_lock_wait() {
    let app = TestApp::spawn().await;
    let config = lockout_enabled_config();
    let (user_id, email) = seed_active_user(&app.db_pool).await;

    // key 與 validate_credentials 一致：hashtext(送出的 email)。
    let holder = LockHolder::acquire(&app.db_pool, &email).await;

    let req = LoginRequest {
        email: email.clone(),
        password: WRONG_PASSWORD.to_string(),
    };
    let (result, released_at) = tokio::join!(
        AuthService::validate_credentials(&app.db_pool, &config, &req, None),
        holder.release_when_blocked(&app.db_pool)
    );
    assert!(
        matches!(result, Err(AppError::InvalidCredentials(_))),
        "錯誤密碼的登入應回 InvalidCredentials，實際: {result:?}"
    );

    let created_at = latest_event_created_at(&app.db_pool, user_id, "login_failure").await;
    assert!(
        created_at >= released_at,
        "login_failure 的 created_at 被回填到等鎖之前：created_at={created_at}、\
         放鎖於 {released_at}（早了 {:?}）",
        released_at - created_at
    );
}
