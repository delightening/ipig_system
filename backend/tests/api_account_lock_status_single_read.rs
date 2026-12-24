//! `AuthService::account_lock_status` 回傳值的自洽性測試。
//!
//! admin 後台的鎖定狀態沒有持久旗標：`locked` / `fail_count` / `unlock_at` /
//! `cleared_at` 全是對 `login_events` 同一份資料做的推論。本檔釘住「這四個欄位彼此
//! 自洽」——尤其 `locked == true` 時 `unlock_at` 必須有值，且其值等於「讓計數掉回門檻
//! 以下的那筆失敗」滑出視窗的時刻。
//!
//! 這些斷言在拆成多個語句的舊實作下平時同樣會綠：矛盾只在跨越視窗邊界的那一瞬間
//! 出現，而那一瞬間無法從公開介面穩定重現（三個 autocommit 語句之間沒有可插入的
//! 同步點；列鎖擋不住 MVCC 讀，能擋住讀的 `ACCESS EXCLUSIVE` 會連第一句一起擋）。
//! 因此本檔**不是**那個競態的回歸測試，而是把合併成單一語句之後的行為釘住：單一語句
//! 只取一次 `statement_timestamp()` 與一次 snapshot，上述自洽性於是從「希望」變成
//! 結構上的必然，本檔防的是日後把這些值算錯、或把它再拆開。
//!
//! 環境（JWT 測試金鑰 / HMAC 稽核金鑰 / migration）借 `common::TestApp::spawn` 就緒；
//! `#[serial]` 因 spawn 會設 process 層級 env。

mod common;

use chrono::{DateTime, Duration, Utc};
use common::TestApp;
use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

use erp_backend::config::Config;
use erp_backend::services::AuthService;

const MAX_ATTEMPTS: i64 = 5;
const WINDOW_MINUTES: i64 = 15;

/// 就緒環境 + 固定的鎖定門檻與視窗。
///
/// 門檻與視窻一律從 env 釘死再 `from_env()`，不繼承外部 `.env` / CI 設定：
/// CI 的 cargo test job 設了 `DISABLE_ACCOUNT_LOCKOUT=true`（見 .github/workflows/ci.yml），
/// 照單全收的話 `locked` 恆為 false，整支測試失去意義；視窗長度若被外部改小，
/// 下面「幾百秒前」的 fixture 也會整批落到窗外。
async fn setup() -> (PgPool, Config, Uuid, String) {
    let app = TestApp::spawn().await;

    std::env::set_var("DISABLE_ACCOUNT_LOCKOUT", "false");
    std::env::set_var("ACCOUNT_LOCKOUT_MAX_ATTEMPTS", MAX_ATTEMPTS.to_string());
    std::env::set_var(
        "ACCOUNT_LOCKOUT_DURATION_MINUTES",
        WINDOW_MINUTES.to_string(),
    );
    let config = Config::from_env().expect("build config from env");

    let (user_id, email) = seed_active_user(&app.db_pool).await;
    (app.db_pool.clone(), config, user_id, email)
}

/// 建立專屬測試使用者，避免與其他測試共用 email 而污染失敗計數。
async fn seed_active_user(pool: &PgPool) -> (Uuid, String) {
    let id = Uuid::new_v4();
    let email = format!("lock-status-{}@test.local", &id.to_string()[..8]);
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password)
           VALUES ($1, $2, 'x', 'lock status user', true, false)"#,
    )
    .bind(id)
    .bind(&email)
    .execute(pool)
    .await
    .expect("insert user");
    (id, email)
}

/// 插入一筆 `secs_ago` 秒前的 `login_failure`，回傳資料庫實際寫下的 `created_at`。
///
/// 回傳實際值而不是在 Rust 端自己算期望值：`timestamptz` 只存到微秒，拿 chrono 的
/// 奈秒時間去比會間歇性差一點點。時間戳由 DB 產生、斷言以它為基準，測試才穩。
async fn seed_failure(pool: &PgPool, user_id: Uuid, email: &str, secs_ago: f64) -> DateTime<Utc> {
    sqlx::query_scalar(
        r#"INSERT INTO login_events (id, user_id, email, event_type, created_at)
           VALUES ($1, $2, $3, 'login_failure',
                   statement_timestamp() - make_interval(secs => $4::double precision))
           RETURNING created_at"#,
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(email)
    .bind(secs_ago)
    .fetch_one(pool)
    .await
    .expect("insert login_failure")
}

/// 依序插入 `secs_ago` 列出的失敗，回傳各自的 `created_at`（順序同輸入）。
async fn seed_failures(
    pool: &PgPool,
    user_id: Uuid,
    email: &str,
    secs_ago: &[f64],
) -> Vec<DateTime<Utc>> {
    let mut stamps = Vec::with_capacity(secs_ago.len());
    for secs in secs_ago {
        stamps.push(seed_failure(pool, user_id, email, *secs).await);
    }
    stamps
}

/// `n` 筆落在視窗內、由舊到新、間隔 100 秒的失敗（最舊的 `100n` 秒前）。
///
/// 視窗 15 分鐘 = 900 秒，`n` 最多到 7 時最舊那筆也還在 700 秒前，離邊界有餘裕——
/// 本檔不靠逼近邊界取巧，邊界本身由 [`failures_outside_the_window_count_for_neither_the_tally_nor_the_unlock_moment`] 另測。
fn in_window_secs_ago(n: i64) -> Vec<f64> {
    (0..n)
        .map(|i| 100.0 + ((n - 1 - i) as f64) * 100.0)
        .collect()
}

fn window() -> Duration {
    Duration::minutes(WINDOW_MINUTES)
}

/// 達門檻時必須同時回報鎖定與解鎖時刻，解鎖時刻＝最舊那筆計入的失敗出窗的時間。
///
/// `locked == true` 卻 `unlock_at == None`（後台顯示「已鎖定」卻沒有解鎖時刻）正是
/// 拆成多個語句時會出現的矛盾狀態。
#[tokio::test]
#[serial]
async fn at_the_threshold_the_unlock_moment_is_the_oldest_counted_failure_leaving_the_window() {
    let (pool, config, user_id, email) = setup().await;
    let stamps = seed_failures(&pool, user_id, &email, &in_window_secs_ago(MAX_ATTEMPTS)).await;

    let status = AuthService::account_lock_status(&pool, &config, &email)
        .await
        .expect("account_lock_status");

    assert!(status.user_exists, "email 對應到實際帳號");
    assert_eq!(status.fail_count, MAX_ATTEMPTS);
    assert_eq!(status.max_attempts, MAX_ATTEMPTS);
    assert!(status.locked, "達門檻應回報鎖定");
    assert_eq!(
        status.unlock_at,
        Some(stamps[0] + window()),
        "解鎖時刻應為最舊那筆計入的失敗滑出視窗的時刻"
    );
    assert_eq!(
        status.cleared_at, None,
        "沒有解鎖標記時 cleared_at 應為 None"
    );
}

/// 超過門檻時，解鎖時刻是「讓計數掉回門檻以下的那一筆」出窗的時間，不是最舊那筆。
///
/// 這一題釘住 OFFSET 的算術（偏移量 = fail_count - max_attempts）。算錯會讓後台顯示
/// 比實際早的解鎖時刻，管理員以為已經放行。
#[tokio::test]
#[serial]
async fn failures_beyond_the_threshold_push_the_unlock_moment_later() {
    let (pool, config, user_id, email) = setup().await;
    let extra = 2;
    let total = MAX_ATTEMPTS + extra;
    let stamps = seed_failures(&pool, user_id, &email, &in_window_secs_ago(total)).await;

    let status = AuthService::account_lock_status(&pool, &config, &email)
        .await
        .expect("account_lock_status");

    assert_eq!(status.fail_count, total);
    assert!(status.locked);
    assert_eq!(
        status.unlock_at,
        Some(stamps[extra as usize] + window()),
        "第 (fail_count - max_attempts) 筆（0 起算）出窗時，計數才掉到門檻以下"
    );
    assert!(
        status.unlock_at > Some(stamps[0] + window()),
        "多出來的失敗必須把解鎖時刻往後推，不得停在最舊那筆"
    );
}

/// 已出窗的失敗對計數與解鎖時刻都不算數——兩者必須用同一條視窗邊界。
#[tokio::test]
#[serial]
async fn failures_outside_the_window_count_for_neither_the_tally_nor_the_unlock_moment() {
    let (pool, config, user_id, email) = setup().await;
    let window_secs = (WINDOW_MINUTES * 60) as f64;

    // 三筆早已出窗的失敗：計數與解鎖時刻都不該看到它們
    seed_failures(
        &pool,
        user_id,
        &email,
        &[
            window_secs + 300.0,
            window_secs + 200.0,
            window_secs + 100.0,
        ],
    )
    .await;
    let in_window = seed_failures(&pool, user_id, &email, &in_window_secs_ago(MAX_ATTEMPTS)).await;

    let status = AuthService::account_lock_status(&pool, &config, &email)
        .await
        .expect("account_lock_status");

    assert_eq!(status.fail_count, MAX_ATTEMPTS, "出窗的失敗不得計入");
    assert_eq!(
        status.unlock_at,
        Some(in_window[0] + window()),
        "解鎖時刻應以視窗內最舊那筆為準，不受已出窗的失敗影響"
    );
}

/// 管理員解鎖後，`cleared_at` 與計數起算點必須同時生效。
///
/// 兩者在舊實作來自不同語句、不同 snapshot：解鎖剛好落在兩句之間時，會回報
/// 「沒有解鎖紀錄」卻又「失敗 0 筆」。
#[tokio::test]
#[serial]
async fn an_admin_clear_moves_the_tally_and_the_marker_together() {
    let (pool, config, user_id, email) = setup().await;
    let stamps = seed_failures(&pool, user_id, &email, &in_window_secs_ago(MAX_ATTEMPTS)).await;

    AuthService::clear_account_lockout(&pool, &email)
        .await
        .expect("admin 解鎖應成功");

    let status = AuthService::account_lock_status(&pool, &config, &email)
        .await
        .expect("account_lock_status");

    assert_eq!(status.fail_count, 0, "標記之前的失敗不再計入");
    assert!(!status.locked);
    assert_eq!(status.unlock_at, None, "沒被鎖就沒有解鎖時刻可報");
    let cleared_at = status.cleared_at.expect("解鎖標記應回報時間");
    assert!(
        cleared_at > *stamps.last().expect("至少一筆失敗"),
        "解鎖標記必須晚於它所豁免的失敗"
    );
}

/// 鎖定總開關關閉時，即使失敗已達門檻也不回報鎖定與解鎖時刻。
#[tokio::test]
#[serial]
async fn the_lockout_kill_switch_reports_unlocked_without_an_unlock_moment() {
    let (pool, mut config, user_id, email) = setup().await;
    config.disable_account_lockout = true;
    seed_failures(&pool, user_id, &email, &in_window_secs_ago(MAX_ATTEMPTS)).await;

    let status = AuthService::account_lock_status(&pool, &config, &email)
        .await
        .expect("account_lock_status");

    assert_eq!(
        status.fail_count, MAX_ATTEMPTS,
        "總開關不影響失敗計數（後台仍要看得到次數）"
    );
    assert!(!status.locked, "總開關關閉時不得回報鎖定");
    assert_eq!(status.unlock_at, None, "沒鎖定就沒有解鎖時刻");
}

/// 不存在的 email（帳號枚舉產生的警報）：沒有帳號、沒有失敗、沒有東西可解。
#[tokio::test]
#[serial]
async fn an_unknown_email_has_no_account_and_no_failures() {
    let (pool, config, _user_id, _email) = setup().await;
    let unknown = format!("no-such-{}@test.local", &Uuid::new_v4().to_string()[..8]);

    let status = AuthService::account_lock_status(&pool, &config, &unknown)
        .await
        .expect("account_lock_status");

    assert!(!status.user_exists);
    assert_eq!(status.fail_count, 0);
    assert!(!status.locked);
    assert_eq!(status.unlock_at, None);
    assert_eq!(status.cleared_at, None);
}
