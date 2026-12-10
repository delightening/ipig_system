//! 2FA 備用碼一次性的回歸測試。
//!
//! 守的規則：同一組備用碼並發送出兩次，至多一次成功，且另一組備用碼不受影響。
//!
//! 舊行為：`verify_backup_code` 用呼叫前載入的清單算出剩餘，再整包寫回，無鎖無條件。
//! 兩個並發請求都讀到完整清單、都比對成功，於是同一組一次性碼可登入兩次，
//! 且後寫者會把先寫者已移除的碼寫回。TOTP 路徑有 `last_totp_step < $2` 的原子條件，
//! 備用碼路徑沒有。
//!
//! 走 HTTP（login → 2fa/verify）而不是直接呼叫 service：`verify_2fa_and_load_user`
//! 需要 `Config` 與 temp token，TestApp 沒有暴露，而 HTTP 路徑才是真實的並發入口。

mod common;

use common::TestApp;
use serial_test::serial;
use uuid::Uuid;

use erp_backend::services::AuthService;

const PASSWORD: &str = "iPig$ecure1";
const CODE_A: &str = "11111111";
const CODE_B: &str = "22222222";

/// 建一個已啟用 2FA、只有備用碼可用的使用者，回傳 (user_id, email, 原始備用碼雜湊)。
///
/// `totp_secret_encrypted` 只需非 NULL（`verify_2fa_and_load_user` 要求有值才往下走）；
/// 內容不是合法密文，TOTP 解碼失敗後自然落到備用碼路徑。
async fn seed_2fa_user(app: &TestApp) -> (Uuid, String, Vec<String>) {
    let id = Uuid::new_v4();
    let email = format!("bk-code-{}@test.local", &Uuid::new_v4().to_string()[..8]);
    let hash = AuthService::hash_password(PASSWORD).expect("hash password");
    let codes = vec![
        AuthService::hash_password(CODE_A).expect("hash code a"),
        AuthService::hash_password(CODE_B).expect("hash code b"),
    ];
    sqlx::query(
        r#"INSERT INTO users (id, email, password_hash, display_name, is_internal, is_active,
                              must_change_password, totp_enabled, totp_secret_encrypted,
                              totp_backup_codes)
           VALUES ($1, $2, $3, 'backup code test', true, true, false, true, 'not-a-real-secret', $4)"#,
    )
    .bind(id)
    .bind(&email)
    .bind(&hash)
    .bind(&codes)
    .execute(&app.db_pool)
    .await
    .expect("insert 2fa user");
    (id, email, codes)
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

async fn verify_2fa(app: &TestApp, temp_token: &str, code: &str) -> u16 {
    app.client
        .post(app.url("/api/v1/auth/2fa/verify"))
        .json(&serde_json::json!({ "temp_token": temp_token, "code": code }))
        .send()
        .await
        .expect("2fa verify request")
        .status()
        .as_u16()
}

/// 等到「被 `blocker_pid` 這條連線（直接或間接）卡住」的 session 數達到 `want`，回傳實際數字。
///
/// 只數這條鎖持有者造成的等待鏈：用 `pg_blocking_pids` 一層層往外追，所以同一顆測試庫裡
/// 其他 test binary 的等待者算不進來。先前的寫法數的是「本資料庫所有 `wait_event = 'advisory'`
/// 或正在跑那條 UPDATE 的等待者」，不相干的等待者會讓這裡提早放鎖，兩個請求因此沒有真的
/// 重疊，後面「恰一次成功」的斷言就連序列執行也能通過，證明不了序列化。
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

async fn stored_codes(app: &TestApp, user_id: Uuid) -> Vec<String> {
    sqlx::query_scalar("SELECT totp_backup_codes FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&app.db_pool)
        .await
        .expect("query backup codes")
}

#[tokio::test]
#[serial]
async fn same_backup_code_used_concurrently_succeeds_at_most_once() {
    let app = TestApp::spawn().await;
    let (user_id, email, original) = seed_2fa_user(&app).await;
    let temp_token = temp_token_for(&app, &email).await;

    // 確定性重疊：先由測試持有使用者列的 FOR UPDATE 鎖（純 SELECT 不受影響），
    // 再送兩個請求，確認兩個都卡住後才放鎖。沒有序列化的實作會讓兩個請求都讀到完整
    // 備用碼清單、一起卡在「消耗備用碼的 UPDATE」上——讀後整包寫回的舊實作必然雙雙成功。
    // 有 2FA 嘗試鎖的實作則是一個卡在 UPDATE、另一個卡在等待前者釋放的 advisory lock。
    let mut lock_tx = app.db_pool.begin().await.expect("begin lock tx");
    sqlx::query("SELECT id FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .fetch_one(&mut *lock_tx)
        .await
        .expect("lock user row");
    // 等待鏈的根：只數「被這條連線卡住」的 session，排除同一顆測試庫裡其他測試的等待者。
    let lock_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock_tx)
        .await
        .expect("lock tx backend pid");

    let release = async {
        // 預期的等待鏈恰好兩層：一個請求卡在「消耗備用碼的 UPDATE」（被本測試的
        // FOR UPDATE 擋住），另一個卡在等前者釋放的 2FA 嘗試鎖（被前者擋住）。
        let blocked = wait_for_sessions_blocked_by(&app, lock_pid, 2).await;
        // 先放鎖再斷言：斷言失敗時也不要讓兩個請求永遠卡著。
        lock_tx.commit().await.expect("release user row lock");
        assert_eq!(blocked, 2, "兩個請求都應卡在本測試的鎖鏈上後才放鎖");
    };

    let (a, b, ()) = tokio::join!(
        verify_2fa(&app, &temp_token, CODE_A),
        verify_2fa(&app, &temp_token, CODE_A),
        release,
    );

    let successes = [a, b].iter().filter(|s| **s == 200).count();
    assert_eq!(
        successes, 1,
        "同一組備用碼並發兩次，應恰一次成功（實得 {a} / {b}）"
    );

    // 只消耗 CODE_A；留下的必須正是原本的 CODE_B 雜湊，不是被後寫者覆蓋成別的東西。
    assert_eq!(
        stored_codes(&app, user_id).await,
        vec![original[1].clone()],
        "只應消耗被使用的那一組，另一組要原封不動留著"
    );
}

#[tokio::test]
#[serial]
async fn consumed_backup_code_cannot_be_reused_sequentially() {
    let app = TestApp::spawn().await;
    let (user_id, email, _original) = seed_2fa_user(&app).await;
    let temp_token = temp_token_for(&app, &email).await;

    assert_eq!(
        verify_2fa(&app, &temp_token, CODE_A).await,
        200,
        "第一次應成功"
    );
    assert_ne!(
        verify_2fa(&app, &temp_token, CODE_A).await,
        200,
        "已消耗的備用碼不得再用"
    );
    assert_eq!(
        verify_2fa(&app, &temp_token, CODE_B).await,
        200,
        "另一組備用碼不受影響"
    );
    assert!(
        stored_codes(&app, user_id).await.is_empty(),
        "兩組都用掉後清單應為空"
    );
}
