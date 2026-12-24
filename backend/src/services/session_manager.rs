// Session Manager Service
// 管理使用者 Sessions

use sqlx::PgPool;
use uuid::Uuid;

use crate::constants::{ABSOLUTE_SESSION_TIMEOUT_MINUTES, REFRESH_TOKEN_REVOKED_SESSION_LIMIT};
use crate::services::AuthService;
use crate::Result;

pub struct SessionManager;

impl SessionManager {
    /// 建立新 Session
    pub async fn create_session(
        pool: &PgPool,
        user_id: Uuid,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<Uuid> {
        let session_id = Uuid::new_v4();

        sqlx::query(
            r#"
            INSERT INTO user_sessions (
                id, user_id, started_at, last_activity_at,
                ip_address, user_agent, is_active
            ) VALUES ($1, $2, NOW(), NOW(), $3::INET, $4, true)
            "#,
        )
        .bind(session_id)
        .bind(user_id)
        .bind(ip)
        .bind(user_agent)
        .execute(pool)
        .await?;

        Ok(session_id)
    }

    /// 把剛建立的 session 連到這次登入發出的 refresh token。
    ///
    /// 連上之後，heartbeat 才分得出「是哪一個裝置在活動」。連不上（查不到 token、
    /// DB 錯誤）只記 warn：這是活動紀錄，不該讓登入因此失敗。
    pub async fn link_login_token(pool: &PgPool, session_id: Uuid, refresh_token: &str) {
        let token_hash = AuthService::hash_token(refresh_token);
        let linked = sqlx::query(
            r#"
            UPDATE user_sessions s
            SET refresh_token_id = t.id
            FROM refresh_tokens t
            WHERE s.id = $1
              AND t.token_hash = $2
              AND t.user_id = s.user_id
            "#,
        )
        .bind(session_id)
        .bind(&token_hash)
        .execute(pool)
        .await;

        match linked {
            Ok(result) if result.rows_affected() == 0 => {
                tracing::warn!(%session_id, "session 未能連到登入的 refresh token（查無對應 token）");
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(%session_id, "session 連到登入的 refresh token 失敗: {e}");
            }
        }
    }

    /// 記錄一次 heartbeat：更新「發出這次請求的那個 session」。
    ///
    /// 有 refresh token 時，用它所屬的 token family 找出對應的 session。refresh token
    /// 每次輪替都會換新的一顆，但 family 不變，所以 session 只需連到登入當下那顆。
    ///
    /// 找不到時退回舊行為，更新該使用者最近開始的 session。會走到退回的情況：
    /// 本功能上線前就建立的 session（沒有連結）、不帶 cookie 的 API 用戶端。
    pub async fn record_heartbeat(
        pool: &PgPool,
        user_id: Uuid,
        refresh_token: Option<&str>,
        ip: Option<&str>,
    ) -> Result<()> {
        if let Some(token) = refresh_token {
            let token_hash = AuthService::hash_token(token);
            if Self::update_activity_by_token_hash(pool, user_id, &token_hash, ip).await? {
                return Ok(());
            }
        }
        Self::update_activity_by_user(pool, user_id, ip).await
    }

    /// 更新 refresh token 所屬 family 對應的 active session。回傳是否有更新到。
    async fn update_activity_by_token_hash(
        pool: &PgPool,
        user_id: Uuid,
        token_hash: &str,
        ip: Option<&str>,
    ) -> Result<bool> {
        let result = sqlx::query(
            r#"
            UPDATE user_sessions
            SET last_activity_at = NOW(),
                page_view_count = page_view_count + 1,
                ip_address = COALESCE($3::INET, ip_address)
            WHERE user_id = $1
              AND is_active = true
              AND refresh_token_id IN (
                  SELECT family.id
                  FROM refresh_tokens current
                  JOIN refresh_tokens family ON family.family_id = current.family_id
                  WHERE current.token_hash = $2
                    AND current.user_id = $1
              )
            "#,
        )
        .bind(user_id)
        .bind(token_hash)
        .bind(ip)
        .execute(pool)
        .await?;

        Ok(result.rows_affected() > 0)
    }

    /// 透過 user_id 更新最近的 active session 活動時間與 IP
    pub async fn update_activity_by_user(
        pool: &PgPool,
        user_id: Uuid,
        ip: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE user_sessions
            SET last_activity_at = NOW(),
                page_view_count = page_view_count + 1,
                ip_address = COALESCE($2::INET, ip_address)
            WHERE id = (
                SELECT id FROM user_sessions
                WHERE user_id = $1 AND is_active = true
                ORDER BY started_at DESC
                LIMIT 1
            )
            "#,
        )
        .bind(user_id)
        .bind(ip)
        .execute(pool)
        .await?;

        Ok(())
    }

    /// 記錄操作
    pub async fn record_action(pool: &PgPool, session_id: Uuid) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE user_sessions
            SET last_activity_at = NOW(),
                action_count = action_count + 1
            WHERE id = $1 AND is_active = true
            "#,
        )
        .bind(session_id)
        .execute(pool)
        .await?;

        Ok(())
    }

    /// 結束 Session（正常登出）
    pub async fn end_session(pool: &PgPool, session_id: Uuid) -> Result<()> {
        sqlx::query(
            r#"
            UPDATE user_sessions
            SET is_active = false,
                ended_at = NOW(),
                ended_reason = 'logout'
            WHERE id = $1
            "#,
        )
        .bind(session_id)
        .execute(pool)
        .await?;

        Ok(())
    }

    /// 結束使用者的所有 Sessions（強制登出）
    pub async fn end_all_sessions(pool: &PgPool, user_id: Uuid, reason: &str) -> Result<i64> {
        let result = sqlx::query(
            r#"
            UPDATE user_sessions
            SET is_active = false,
                ended_at = NOW(),
                ended_reason = $2
            WHERE user_id = $1 AND is_active = true
            "#,
        )
        .bind(user_id)
        .bind(reason)
        .execute(pool)
        .await?;

        Ok(result.rows_affected() as i64)
    }

    /// 清理過期 Sessions
    pub async fn cleanup_expired(pool: &PgPool, inactive_minutes: i32) -> Result<i64> {
        let result = sqlx::query(
            r#"
            UPDATE user_sessions
            SET is_active = false,
                ended_at = NOW(),
                ended_reason = 'timeout'
            WHERE is_active = true
              AND last_activity_at < NOW() - INTERVAL '1 minute' * $1
            "#,
        )
        .bind(inactive_minutes)
        .execute(pool)
        .await?;

        Ok(result.rows_affected() as i64)
    }

    /// SEC-AUDIT-009：結束超過絕對上限的 Sessions（排程呼叫）。
    ///
    /// 真正擋住續用的是 refresh 流程（`AuthService::reject_if_absolute_timeout`）。
    /// 這裡只讓 `user_sessions` 這份活動紀錄跟上：登入滿
    /// `ABSOLUTE_SESSION_TIMEOUT_MINUTES` 的 session 標為結束，原因 `absolute_timeout`，
    /// 管理頁才不會把早已不能續用的 session 顯示為進行中。
    pub async fn end_absolute_timeout(pool: &PgPool) -> Result<i64> {
        let result = sqlx::query(
            r#"
            UPDATE user_sessions
            SET is_active = false,
                ended_at = NOW(),
                ended_reason = 'absolute_timeout'
            WHERE is_active = true
              AND started_at < NOW() - INTERVAL '1 minute' * $1
            "#,
        )
        .bind(ABSOLUTE_SESSION_TIMEOUT_MINUTES as i32)
        .execute(pool)
        .await?;

        Ok(result.rows_affected() as i64)
    }

    /// 取得使用者活躍 Session 數量
    pub async fn get_active_session_count(pool: &PgPool, user_id: Uuid) -> Result<i64> {
        let (count,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM user_sessions WHERE user_id = $1 AND is_active = true",
        )
        .bind(user_id)
        .fetch_one(pool)
        .await?;

        Ok(count)
    }

    /// 結束超過上限的最不活躍 Sessions（SEC-28: Session 併發限制）
    ///
    /// SEC-AUDIT-004: 使用單一 SQL 語句原子性執行 count + cleanup，
    /// 消除先前 check-then-act 的 TOCTOU 競爭條件。
    ///
    /// 2026-05-18: 排序由 `started_at DESC` 改為 `last_activity_at DESC NULLS LAST`。
    /// 原本砍「最舊」session — 若使用者開著舊 tab 持續操作，新分頁 login 會把
    /// 那個正在用的 tab 殺掉。改為砍「最不活躍」(LRU) 後，從未動過的 tab 才會
    /// 被砍，正在使用的 tab 即使較舊也保留。`NULLS LAST` 在 DESC 排序時把
    /// last_activity_at IS NULL 的 row 排到最後（即 ROW_NUMBER 最大），確保
    /// 從未發 heartbeat 的 session **最先被砍** (WHERE rn > $2)。
    ///
    /// 2026-12-25: 一併撤銷該裝置的 refresh token。`user_sessions` 只是活動紀錄，
    /// 光把它標成結束擋不住任何人；撤銷後，那台裝置手上的 access token 到期
    /// （預設 15 分鐘）就無法續用，必須重新登入。session 只連到登入當下那顆 token，
    /// 輪替後的 token 要透過 `family_id` 找。沒有連結的 session（連結功能上線前
    /// 建立的）只會標成結束。
    pub async fn end_excess_sessions(
        pool: &PgPool,
        user_id: Uuid,
        max_sessions: i64,
    ) -> Result<()> {
        // 單一 SQL：挑出超額 session、標記結束、撤銷它們的 refresh token 一次完成。
        // 分開做的話，中途失敗會留下「標成已結束卻還能續用」的裝置。
        sqlx::query(
            r#"
            WITH ended AS (
                UPDATE user_sessions
                SET is_active = false,
                    ended_at = NOW(),
                    ended_reason = 'session_limit'
                WHERE id IN (
                    SELECT id FROM (
                        SELECT id, ROW_NUMBER() OVER (
                            PARTITION BY user_id
                            ORDER BY last_activity_at DESC NULLS LAST
                        ) AS rn
                        FROM user_sessions
                        WHERE user_id = $1 AND is_active = true
                    ) ranked
                    WHERE rn > $2
                )
                RETURNING refresh_token_id
            )
            UPDATE refresh_tokens
            SET revoked_at = NOW(),
                revoked_reason = $3
            WHERE user_id = $1
              AND revoked_at IS NULL
              AND family_id IN (
                  SELECT login_token.family_id
                  FROM ended
                  JOIN refresh_tokens login_token ON login_token.id = ended.refresh_token_id
              )
            "#,
        )
        .bind(user_id)
        .bind(max_sessions)
        .bind(REFRESH_TOKEN_REVOKED_SESSION_LIMIT)
        .execute(pool)
        .await?;
        Ok(())
    }

    /// 檢查 Session 是否有效
    pub async fn is_session_valid(pool: &PgPool, session_id: Uuid) -> Result<bool> {
        let (is_active,): (bool,) =
            sqlx::query_as("SELECT is_active FROM user_sessions WHERE id = $1")
                .bind(session_id)
                .fetch_optional(pool)
                .await?
                .unwrap_or((false,));

        Ok(is_active)
    }
}
