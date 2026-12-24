//! 帳號鎖定的查詢與管理員手動解除。
//!
//! 鎖定沒有持久旗標：`validate_credentials` 每次登入現算「視窗內的 login_failure
//! 筆數 >= 門檻」。因此「解鎖」不是清一個 flag，而是在 `login_events` 寫一筆
//! **解鎖標記**，把計數起點推到那一刻——失敗紀錄原封不動留在稽核鏈上，只是不再計入。
//!
//! 標記機制沿用 #1086（密碼變更寫 `lockout_reset`），本檔補上管理員手動的
//! `lockout_admin_clear`。兩種標記在計數端等價，分開型別是為了日後查稽核時
//! 分得出「使用者自己改了密碼」還是「管理員放行」。

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    config::Config,
    constants::{LOGIN_EVENT_LOCKOUT_ADMIN_CLEAR, LOGIN_EVENT_LOCKOUT_RESET},
    models::AccountLockoutStatus,
    AppError, Result,
};

use super::AuthService;

impl AuthService {
    /// 計算目前計入鎖定的失敗次數。
    ///
    /// 起算點取「N 分鐘前」與「最後一筆解鎖標記」的較晚者。登入路徑用本函式，
    /// admin 後台的 [`Self::account_lock_status`] 把同一份判定條件內嵌進它那一個語句
    /// （理由見該函式）。兩邊的條件必須一致，否則會算出不同結果、後台顯示「已解鎖」
    /// 但實際還進不去。
    ///
    /// 視窗基準用 `statement_timestamp()`（本語句開始的時刻）而非 `NOW()`
    /// （= `transaction_timestamp()`，交易開始時刻）：[`Self::validate_credentials`]
    /// 在同一個交易內先等 `pg_advisory_xact_lock` 才呼叫本函式，`NOW()` **不含**那段
    /// 等鎖時間。等鎖 N 秒時 `NOW()` 會讓視窗往前挪 N 秒，算進早該出窗的失敗，鎖定
    /// 比設計的視窗更久。與 `insert_failure_event_in_tx` 的寫入時間戳同一基準。
    /// 不用 `clock_timestamp()`：它 volatile、逐列求值，會讓同一次查詢的各列用到
    /// 不同的截止點；`statement_timestamp()` 在單一語句內固定。
    pub(crate) async fn count_active_failures<'e, E>(
        executor: E,
        email: &str,
        window_minutes: i64,
    ) -> Result<i64>
    where
        E: sqlx::Executor<'e, Database = sqlx::Postgres>,
    {
        let (fail_count,): (i64,) = sqlx::query_as(
            r#"
            SELECT COUNT(*) FROM login_events
            WHERE email = $1
              AND event_type = 'login_failure'
              AND created_at > statement_timestamp() - make_interval(mins => $2::integer)
              AND created_at > COALESCE(
                    (SELECT MAX(created_at) FROM login_events
                      WHERE email = $1 AND event_type IN ($3, $4)),
                    '-infinity'::timestamptz)
            "#,
        )
        .bind(email)
        .bind(window_minutes)
        .bind(LOGIN_EVENT_LOCKOUT_RESET)
        .bind(LOGIN_EVENT_LOCKOUT_ADMIN_CLEAR)
        .fetch_one(executor)
        .await?;

        Ok(fail_count)
    }

    /// 查帳號目前的鎖定狀態（唯讀，供 admin 後台顯示）。
    ///
    /// # 為什麼四個欄位必須出自**同一個語句**
    ///
    /// 鎖定沒有持久旗標，`fail_count` / `unlock_at` / `cleared_at` 全是對
    /// `login_events` 同一份資料、同一個時間基準所做的推論。本函式原本拆成三個
    /// autocommit 語句（帳號與標記、計數、推算解鎖時刻），而每個 autocommit 語句
    /// **各有自己的 MVCC snapshot 與自己的 `statement_timestamp()`**，於是跨越視窗
    /// 邊界的那一瞬間，兩次讀會互相矛盾：
    ///
    /// 計數那一句在最舊那筆失敗到期**前**執行，數到 5 筆（= 門檻）→ `locked = true`；
    /// 推算解鎖時刻那一句在到期**後**才送出，視窗基準已越過那筆失敗，它被排除在外。
    /// 若那批失敗是短時間內的連續嘗試（暴力破解的典型形狀），整批會一起出窗，
    /// `OFFSET` 取不到任何列 → `unlock_at = None`。後台因此顯示「已鎖定、沒有解鎖
    /// 時刻」，而同一刻 `validate_credentials` 用它自己的新時間基準重算會是 0 筆、
    /// 直接放行——顯示的狀態與實際行為相反。
    ///
    /// 收進一個語句後 `statement_timestamp()` 與 snapshot 都只取一次，
    /// `locked == true` 於是**蘊含** `unlock_at.is_some()`：同一份 `active` 既然至少有
    /// `max_attempts` 列，`OFFSET fail_count - max_attempts` 必然取得到一列。
    /// `cleared` CTE 也只求值一次，回報的 `cleared_at` 與計數用的起算點保證同源。
    ///
    /// `active` 的條件是 [`Self::count_active_failures`] 的內嵌複本（登入路徑走那一支，
    /// 它要能吃交易內的 executor）。兩邊改動必須同步。
    pub async fn account_lock_status(
        pool: &PgPool,
        config: &Config,
        email: &str,
    ) -> Result<AccountLockoutStatus> {
        let window = config.account_lockout_duration_minutes;
        let max_attempts = config.account_lockout_max_attempts;

        // 自動解鎖時刻＝「第 (fail_count - max_attempts + 1) 舊的那筆失敗」滑出視窗的時間，
        // 也就是計數第一次掉到門檻以下的瞬間。OFFSET 從 0 起算，故偏移量為兩者之差；
        // `GREATEST(..., 0)` 同時擋住負 OFFSET（Postgres 會報錯）與
        // `max_attempts <= 0` 的畸形設定（偏移量 >= 列數 → 取不到列 → None）。
        let (user_exists, cleared_at, fail_count, next_unlock_at): (
            bool,
            Option<DateTime<Utc>>,
            i64,
            Option<DateTime<Utc>>,
        ) = sqlx::query_as(
            r#"
            WITH cleared AS (
                SELECT MAX(created_at) AS at FROM login_events
                WHERE email = $1 AND event_type IN ($3, $4)
            ),
            active AS (
                SELECT created_at FROM login_events
                WHERE email = $1
                  AND event_type = 'login_failure'
                  AND created_at > statement_timestamp() - make_interval(mins => $2::integer)
                  AND created_at > COALESCE((SELECT at FROM cleared), '-infinity'::timestamptz)
            )
            SELECT
                EXISTS (SELECT 1 FROM users WHERE email = $1),
                (SELECT at FROM cleared),
                (SELECT COUNT(*) FROM active),
                (SELECT created_at + make_interval(mins => $2::integer) FROM active
                  ORDER BY created_at ASC
                  OFFSET GREATEST((SELECT COUNT(*) FROM active) - $5::bigint, 0)
                  LIMIT 1)
            "#,
        )
        .bind(email)
        .bind(window)
        .bind(LOGIN_EVENT_LOCKOUT_RESET)
        .bind(LOGIN_EVENT_LOCKOUT_ADMIN_CLEAR)
        .bind(max_attempts)
        .fetch_one(pool)
        .await?;

        let locked = !config.disable_account_lockout && fail_count >= max_attempts;
        // 未鎖定時不回報推算的解鎖時刻（`disable_account_lockout` 開著時 SQL 仍會算出值）
        let unlock_at = if locked { next_unlock_at } else { None };

        Ok(AccountLockoutStatus {
            email: email.to_string(),
            user_exists,
            locked,
            fail_count,
            max_attempts,
            unlock_at,
            cleared_at,
        })
    }

    /// 管理員手動解除帳號鎖定：寫一筆 `lockout_admin_clear` 標記，回傳被解鎖的 user id。
    ///
    /// email 沒有對應帳號時回 404——`INSERT ... SELECT` 找不到 user 就不會插入任何列，
    /// `RETURNING` 因此無列可回。不存在的帳號本來就登不進去，沒有東西可解
    ///（帳號枚舉嘗試同樣會產生 brute_force 警報，那種警報按解鎖是無效操作）。
    pub async fn clear_account_lockout(pool: &PgPool, email: &str) -> Result<Uuid> {
        let user_id: Option<Uuid> = sqlx::query_scalar(
            r#"
            INSERT INTO login_events (id, user_id, email, event_type, created_at)
            SELECT $1, u.id, u.email, $3, NOW() FROM users u WHERE u.email = $2
            RETURNING user_id
            "#,
        )
        .bind(Uuid::new_v4())
        .bind(email)
        .bind(LOGIN_EVENT_LOCKOUT_ADMIN_CLEAR)
        .fetch_optional(pool)
        .await?;

        user_id.ok_or_else(|| AppError::NotFound(format!("找不到 email 為 {email} 的帳號")))
    }
}
