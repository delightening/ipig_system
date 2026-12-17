use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    config::Config,
    constants::{GUEST_DEMO_EMAIL, LOGIN_EVENT_LOCKOUT_RESET, SEC_EVENT_ACCOUNT_LOCKOUT},
    models::{LoginRequest, LoginResponse, User, UserResponse},
    services::AuditService,
    AppError, Result,
};

use super::AuthService;

/// SEC-AUDIT-002：「使用者不存在」分支用的虛擬雜湊，讓該分支與「密碼錯誤」耗時一致。
/// 參數須與 `Argon2::default()` 產生的真實雜湊一致（auth/tests.rs 有鎖定測試）。
/// 抽成常數是為了讓測試引用同一份字串，不再維護副本。
pub(super) const LOGIN_DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$dGhpc2lzYWR1bW15c2FsdA$ZKhM8GZ8MJD3E5VNrp0MWuVIL+rCBjKNHdXMaGW4+A8";

impl AuthService {
    /// 驗證 email + 密碼（不產生 token，供 handler 決定是否走 2FA）
    ///
    /// CRIT-01 + MED-02: 失敗事件在 advisory lock 事務內原子性寫入，
    /// 防止並發請求繞過帳號鎖定計數。tx.commit() 移至密碼驗證之後，
    /// 確保 advisory lock 在整個驗證過程中持續保持。
    pub async fn validate_credentials(
        pool: &PgPool,
        config: &Config,
        req: &LoginRequest,
        ip: Option<&str>,
    ) -> Result<User> {
        // H4: 使用 pg_advisory_xact_lock 串行化相同帳號的並發登入嘗試，防止 TOCTOU 繞過帳號鎖定
        let mut tx = pool.begin().await?;

        // SEC-20: 帳號鎖定檢查（在 advisory lock 保護下執行，確保 count 原子性）
        // Guest demo 帳號豁免：公開試用帳號難免錯密嘗試，鎖定後其他訪客也無法試用
        //
        // 計數只算最後一筆解鎖標記之後的失敗（見 [`Self::count_active_failures`]）：
        // `lockout_reset` 由密碼變更寫入（密碼一換，先前針對舊密碼的猜測值即失效），
        // `lockout_admin_clear` 由管理員在安全警報頁手動解鎖寫入。
        // 兩者都只推移計數起點，標記之後的新失敗照常累積並重新鎖定。
        let is_guest_demo = req.email == GUEST_DEMO_EMAIL;
        if !config.disable_account_lockout && !is_guest_demo {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
                .bind(&req.email)
                .execute(&mut *tx)
                .await?;

            let fail_count = Self::count_active_failures(
                &mut *tx,
                &req.email,
                config.account_lockout_duration_minutes,
            )
            .await?;

            if fail_count >= config.account_lockout_max_attempts {
                // H8 (CodeRabbit Medium)：原 R22-4 的鎖定事件用 tokio::spawn 火忘式
                // 寫入，進程崩潰時遺失稽核紀錄。改為同 tx 內 sync insert 保證稽核
                // 與 fail_count 觀測一致。失敗時 tracing::error 留追蹤線索（依
                // Gemini review #211 建議；不擋使用者鎖定回應）。
                if let Err(e) = AuditService::log_security_event_tx(
                    &mut tx,
                    SEC_EVENT_ACCOUNT_LOCKOUT,
                    None,
                    ip,
                    None,
                    None,
                    None,
                    serde_json::json!({
                        "email": &req.email,
                        "fail_count": fail_count,
                        "lockout_duration_minutes": config.account_lockout_duration_minutes,
                    }),
                )
                .await
                {
                    tracing::error!(
                        "[Auth] 紀錄帳號鎖定稽核事件失敗 email={} err={}",
                        req.email,
                        e
                    );
                }

                if let Err(e) = tx.commit().await {
                    tracing::error!(
                        "[Auth] 鎖定稽核 tx commit 失敗 email={} err={}",
                        req.email,
                        e
                    );
                }

                tracing::warn!(
                    "[Auth] 帳號 {} 因連續失敗 {} 次被暫時鎖定",
                    req.email,
                    fail_count
                );

                return Err(AppError::Validation(format!(
                    "帳號已暫時鎖定，請 {} 分鐘後再試",
                    config.account_lockout_duration_minutes
                )));
            }
        }

        let user_opt =
            sqlx::query_as::<_, User>("SELECT * FROM users WHERE email = $1 AND is_active = true")
                .bind(&req.email)
                .fetch_optional(&mut *tx)
                .await?;

        let user = match user_opt {
            Some(u) => u,
            None => {
                // SEC-AUDIT-002: 執行虛擬 Argon2 驗證，確保「使用者不存在」與「密碼錯誤」
                // 的回應時間一致，防止透過 timing side-channel 枚舉有效 email
                use argon2::{
                    password_hash::{phc::PasswordHash, PasswordVerifier},
                    Argon2,
                };
                match PasswordHash::new(LOGIN_DUMMY_HASH) {
                    Ok(parsed) => {
                        let _ = Argon2::default().verify_password(req.password.as_bytes(), &parsed);
                    }
                    // 解析失敗會讓「使用者不存在」與「密碼錯誤」的耗時差異回來（使用者列舉），
                    // 不改變回應，但必須留下紀錄。
                    Err(e) => tracing::error!(
                        "[SEC-AUDIT-002] login 虛擬雜湊無法解析，常數時間防護失效: {e}"
                    ),
                }

                // CRIT-01: 原子性記錄失敗（使用者不存在），確保與 fail_count 讀取在同一事務
                Self::insert_failure_event_in_tx(&mut tx, None, &req.email, ip)
                    .await
                    .ok();
                tx.commit().await.ok();
                return Err(AppError::InvalidCredentials(
                    "Invalid email or password".to_string(),
                ));
            }
        };

        use argon2::{
            password_hash::{phc::PasswordHash, PasswordVerifier},
            Argon2,
        };

        let parsed_hash = PasswordHash::new(&user.password_hash)
            .map_err(|_| AppError::Internal("Invalid password hash".to_string()))?;

        // MED-02: 密碼驗證完成前 advisory lock 持續保持（tx 尚未 commit）
        let verify_result =
            Argon2::default().verify_password(req.password.as_bytes(), &parsed_hash);

        if verify_result.is_err() {
            // CRIT-01: 原子性記錄失敗（密碼錯誤），與 fail_count 讀取在同一 advisory lock 範圍內
            Self::insert_failure_event_in_tx(&mut tx, Some(user.id), &req.email, ip)
                .await
                .ok();
            tx.commit().await?;
            return Err(AppError::InvalidCredentials(
                "Invalid email or password".to_string(),
            ));
        }

        tx.commit().await?;

        // 帳號到期日檢查
        if let Some(expires_at) = user.expires_at {
            if expires_at < chrono::Utc::now() {
                return Err(AppError::Validation(
                    "帳號已過期，請聯繫系統管理員".to_string(),
                ));
            }
        }

        Ok(user)
    }

    /// 在現有事務中插入登入失敗事件（極簡版本）
    /// 供帳號鎖定計數的原子性記錄使用，完整的 GeoIP/異常偵測
    /// 由 LoginTracker::log_failure 在 handler 層非同步處理。
    ///
    /// `created_at` 用 `statement_timestamp()`，**不是 `NOW()`**（也不能靠欄位預設值，
    /// 它同樣是 `now()`）：`NOW()` = `transaction_timestamp()`，回傳交易開始時刻，
    /// 不含 [`Self::validate_credentials`] 等 `pg_advisory_xact_lock` 與跑 Argon2 的時間。
    /// 等鎖 N 秒就把失敗時刻回填 N 秒，那筆紀錄提早 N 秒離開
    /// `account_lockout_duration_minutes` 視窗，攻擊者提早拿回失敗額度 → 視窗內的實際
    /// 失敗次數可超過 `account_lockout_max_attempts`。與 [`Self::count_active_failures`]
    /// 的視窗基準同一個時間函式。
    async fn insert_failure_event_in_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        user_id: Option<Uuid>,
        email: &str,
        ip: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO login_events (id, user_id, email, event_type, ip_address, created_at)
               VALUES ($1, $2, $3, 'login_failure', $4::INET, statement_timestamp())"#,
        )
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(email)
        .bind(ip)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// 密碼變更後解除「失敗計數」型鎖定：寫入一筆 `lockout_reset` 標記事件。
    ///
    /// 帳號鎖定（[`Self::validate_credentials`]）與 step-up 密碼重驗鎖定
    /// （`verify_password_by_id`）都以「近期失敗事件筆數」判定。使用者回報
    /// （2026-07-29）連續打錯 5 次被鎖後，即使立刻重設密碼仍被鎖滿整個視窗——
    /// 鎖定檢查排在密碼驗證之前，新密碼是對的也照樣被擋。
    ///
    /// 用標記事件而非 `DELETE login_failure`：失敗紀錄是偵測暴力破解的稽核證據，
    /// 不可銷毀；標記本身也留下「何時因密碼變更解鎖」的軌跡。計數端只算最後一筆
    /// 標記之後的失敗，故重設後的新失敗仍會正常累積並重新鎖定。
    ///
    /// **不**重置 `2fa_failure`：TOTP secret 未隨密碼變更，重置等於削弱 2FA 暴力防護。
    ///
    /// email 取 `users` 表的正規值——與登入計數所用的送出值一致（登入本就以
    /// 精確比對查 `users`，大小寫不符者根本查無使用者）。
    ///
    /// `created_at` 用 `statement_timestamp()`，**不是 `NOW()`**：標記只有和失敗事件
    /// （[`Self::insert_failure_event_in_tx`]）用同一個時間函式，計數端
    /// （[`Self::count_active_failures`]）才排得出正確先後。`NOW()`
    /// （= `transaction_timestamp()`）回傳密碼變更交易的**開始**時刻，而本函式在
    /// 雜湊比對、`UPDATE users`、撤銷 refresh token 之後才執行，中間可能隔了數百毫秒
    /// 到數秒的鎖等待。時序（CodeRabbit CbfmH，2026-12-10）：登入交易先開始，密碼
    /// 重設交易隨後開始，登入的失敗事件在重設交易開始**之後**才 INSERT（它的
    /// `created_at` 是語句時刻）——標記若回填成交易開始時刻就**早於**那筆失敗，
    /// 計數端把它當成「標記之後」的失敗，使用者重設完密碼仍被白白扣掉一次額度。
    /// 密碼變更路徑不押 `pg_advisory_xact_lock`，擋不住這段與登入的重疊。
    pub(crate) async fn insert_lockout_reset_event_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        user_id: Uuid,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO login_events (id, user_id, email, event_type, created_at)
               SELECT $1, u.id, u.email, $3, statement_timestamp() FROM users u WHERE u.id = $2"#,
        )
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(LOGIN_EVENT_LOCKOUT_RESET)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    /// 密碼驗證通過後，產生完整的 LoginResponse
    pub async fn issue_login_tokens(
        pool: &PgPool,
        config: &Config,
        user: &User,
    ) -> Result<LoginResponse> {
        sqlx::query("UPDATE users SET last_login_at = NOW() WHERE id = $1")
            .bind(user.id)
            .execute(pool)
            .await?;

        let (roles, permissions) = Self::get_user_roles_permissions(pool, user.id).await?;
        let (access_token, expires_in) =
            Self::generate_access_token(config, user, &roles, &permissions, None)?;
        let refresh_token = Self::generate_refresh_token(pool, user.id, config).await?;

        Ok(LoginResponse {
            access_token,
            refresh_token,
            token_type: "Bearer".to_string(),
            expires_in,
            user: UserResponse::from_user(user, roles, permissions),
            must_change_password: user.must_change_password,
        })
    }

    /// 登入（向後相容：validate_credentials + issue_login_tokens + 2FA 檢查留給 handler）
    pub async fn login(
        pool: &PgPool,
        config: &Config,
        req: &LoginRequest,
    ) -> Result<LoginResponse> {
        let user = Self::validate_credentials(pool, config, req, None).await?;
        Self::issue_login_tokens(pool, config, &user).await
    }

    /// 登出（撤銷 refresh token）
    pub async fn logout(pool: &PgPool, user_id: uuid::Uuid) -> Result<()> {
        sqlx::query("UPDATE refresh_tokens SET revoked_at = NOW() WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(user_id)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// 獲取用戶的角色和權限
    pub async fn get_user_roles_permissions(
        pool: &PgPool,
        user_id: uuid::Uuid,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let roles: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT r.code FROM roles r
            INNER JOIN user_roles ur ON r.id = ur.role_id
            WHERE ur.user_id = $1 AND r.is_active = true
            "#,
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;

        let permissions: Vec<String> = sqlx::query_scalar(
            r#"
            SELECT DISTINCT p.code FROM permissions p
            INNER JOIN role_permissions rp ON p.id = rp.permission_id
            INNER JOIN user_roles ur ON rp.role_id = ur.role_id
            INNER JOIN roles r ON r.id = ur.role_id
            WHERE ur.user_id = $1 AND r.is_active = true
            "#,
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;

        Ok((roles, permissions))
    }
}
