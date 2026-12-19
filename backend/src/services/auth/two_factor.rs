use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, Algorithm, Header, Validation};
use sqlx::{PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    config::Config,
    constants::{
        TWO_FA_ATTEMPT_LOCK_PREFIX, TWO_FA_LOCKOUT_MAX_FAILURES, TWO_FA_LOCKOUT_WINDOW_MINS,
        TWO_FA_TEMP_EXPIRES_SECS,
    },
    middleware::ActorContext,
    models::{audit_diff::DataDiff, User},
    services::{
        audit::{ActivityLogEntry, AuditEntity},
        AuditService,
    },
    AppError, Result,
};

use super::AuthService;

impl AuthService {
    /// R66-B2：把 TOTP secret（base32）以 AEAD 加密成信封字串存 DB（AAD = user_id）。
    fn encrypt_totp_secret(config: &Config, user_id: Uuid, secret_b32: &str) -> Result<String> {
        let key = config.encryption_key.as_ref().ok_or_else(|| {
            AppError::Internal(
                "ENCRYPTION_KEY 未設定，無法加密 TOTP secret（請設定金鑰後再啟用 2FA）".into(),
            )
        })?;
        key.encrypt(secret_b32.as_bytes(), user_id.as_bytes())
    }

    /// R66-B2：解出 DB 中的 TOTP secret（base32）。過渡期相容 legacy 明文（無 `:` 前綴）。
    fn decrypt_totp_secret(
        config: &Config,
        user_id: Uuid,
        stored: &str,
    ) -> Result<Zeroizing<String>> {
        if !crate::utils::crypto::is_encrypted_envelope(stored) {
            // backfill 前的 legacy 明文 base32：直接回傳（backfill 完成後可移除此分支）。
            return Ok(Zeroizing::new(stored.to_string()));
        }
        let key = config.encryption_key.as_ref().ok_or_else(|| {
            AppError::Internal("ENCRYPTION_KEY 未設定，無法解密 TOTP secret".into())
        })?;
        let plaintext = key.decrypt(stored, user_id.as_bytes())?;
        // 借用驗證 UTF-8、立即把唯一複本包進 Zeroizing<String>：不留未清除的明文 secret 複本
        // （plaintext 為 Zeroizing<Vec<u8>>，drop 時自動清零）。
        let s = std::str::from_utf8(&plaintext)
            .map_err(|_| AppError::Internal("TOTP secret 解密結果非 UTF-8".into()))?;
        Ok(Zeroizing::new(s.to_string()))
    }

    /// 產生 TOTP secret 並存入 DB（尚未啟用，等待 confirm）
    pub async fn generate_totp_setup(
        pool: &PgPool,
        config: &Config,
        user_id: Uuid,
        email: &str,
    ) -> Result<(String, Vec<String>)> {
        use totp_rs::{Algorithm, Secret, TOTP};

        let secret = Secret::generate_secret();
        let totp = TOTP::new(
            Algorithm::SHA1,
            6,
            1,
            30,
            secret
                .to_bytes()
                .map_err(|e| AppError::Internal(format!("TOTP secret error: {e}")))?,
            Some("iPig System".to_string()),
            email.to_string(),
        )
        .map_err(|e| AppError::Internal(format!("TOTP init error: {e}")))?;

        let otpauth_uri = totp.get_url();

        // 明文 base32 secret 以 Zeroizing 持有 → drop 時清零，不殘留 heap。
        let secret_b32 = Zeroizing::new(secret.to_encoded().to_string());

        // 產生 10 組備用碼
        let backup_codes: Vec<String> = (0..10)
            .map(|_| {
                use rand::RngExt;
                let mut rng = rand::rng();
                format!("{:08}", rng.random_range(10_000_000u32..99_999_999u32))
            })
            .collect();

        // hash 備用碼存入 DB
        let hashed_codes: Vec<String> = backup_codes
            .iter()
            .map(|c| Self::hash_backup_code(c))
            .collect::<Result<_>>()?;

        // R66-B2：AEAD 加密後存入（取代原明文 base32），AAD 綁 user_id。
        let stored_secret = Self::encrypt_totp_secret(config, user_id, &secret_b32)?;

        // 存入 DB（totp_enabled 仍為 false）
        sqlx::query(
            r#"UPDATE users SET totp_secret_encrypted = $1, totp_backup_codes = $2, updated_at = NOW() WHERE id = $3"#,
        )
        .bind(&stored_secret)
        .bind(&hashed_codes)
        .bind(user_id)
        .execute(pool)
        .await?;

        Ok((otpauth_uri, backup_codes))
    }

    /// 驗證 TOTP code 並正式啟用 2FA — Service-driven audit (SECURITY)
    pub async fn confirm_totp_setup(
        pool: &PgPool,
        config: &Config,
        actor: &ActorContext,
        user_id: Uuid,
        code: &str,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<()> {
        actor.require_user()?;
        let mut tx = pool.begin().await?;

        let before = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 FOR UPDATE")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

        let stored = before
            .totp_secret_encrypted
            .as_deref()
            .ok_or_else(|| AppError::BusinessRule("尚未產生 2FA secret，請先呼叫 setup".into()))?;
        let secret = Self::decrypt_totp_secret(config, user_id, stored)?;

        // 啟用流程：驗證即可（step 防重放僅登入端需要）
        let _ = Self::verify_totp_code(&secret, code)?;

        let after = sqlx::query_as::<_, User>(
            "UPDATE users SET totp_enabled = true, updated_at = NOW() WHERE id = $1 RETURNING *",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;

        // SECURITY audit：2FA 啟用（User 的 AuditRedact 已遮蔽 totp_secret / backup_codes）
        let display = format!("{} <{}>", after.display_name, after.email);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "SECURITY",
                event_type: "TWO_FACTOR_ENABLED",
                entity: Some(AuditEntity::new("user", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: Some(crate::services::audit::RequestContext {
                    ip_address: ip,
                    user_agent,
                }),
            },
        )
        .await?;

        tx.commit().await?;
        tracing::info!("[2FA] User {} enabled TOTP", user_id);
        Ok(())
    }

    /// 停用 2FA — Service-driven audit (SECURITY)
    pub async fn disable_totp(
        pool: &PgPool,
        config: &Config,
        actor: &ActorContext,
        user_id: Uuid,
        code: &str,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<()> {
        actor.require_user()?;
        let mut tx = pool.begin().await?;
        // 與 2FA 登入共用失敗上限；嘗試鎖必須先於下方的 users 列鎖取得（見 begin_2fa_attempt）。
        Self::begin_2fa_attempt(&mut tx, user_id).await?;

        let before = sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 FOR UPDATE")
            .bind(user_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| AppError::NotFound("User not found".to_string()))?;

        if !before.totp_enabled {
            return Err(AppError::BusinessRule("2FA 未啟用".into()));
        }

        let stored = before
            .totp_secret_encrypted
            .as_deref()
            .ok_or_else(|| AppError::Internal("2FA enabled but no secret".into()))?;

        // 驗證 TOTP 或備用碼。
        //
        // disable 流程下方 UPDATE 即將把 `totp_backup_codes` 設為 NULL，無需消耗單一備用碼，
        // 故用純 in-memory 比對（Gemini PR #168）。
        //
        // TOTP 需解密（解密失敗不致命）；備用碼不需解密 → 金鑰壞時仍可用備用碼停用 2FA。
        let totp_ok = match Self::decrypt_totp_secret(config, user_id, stored) {
            Ok(secret) => Self::verify_totp_code(&secret, code).is_ok(),
            Err(_) => false,
        };
        if !totp_ok && Self::find_matching_backup_code(&before.totp_backup_codes, code).is_none() {
            Self::record_2fa_failure(tx, user_id, &before.email, ip).await?;
            return Err(AppError::Validation("驗證碼錯誤".into()));
        }

        let after = sqlx::query_as::<_, User>(
            "UPDATE users SET totp_enabled = false, totp_secret_encrypted = NULL, totp_backup_codes = NULL, updated_at = NOW() WHERE id = $1 RETURNING *",
        )
        .bind(user_id)
        .fetch_one(&mut *tx)
        .await?;

        let display = format!("{} <{}>", after.display_name, after.email);
        AuditService::log_activity_tx(
            &mut tx,
            actor,
            ActivityLogEntry {
                event_category: "SECURITY",
                event_type: "TWO_FACTOR_DISABLED",
                entity: Some(AuditEntity::new("user", after.id, &display)),
                data_diff: Some(DataDiff::compute(Some(&before), Some(&after))),
                request_context: Some(crate::services::audit::RequestContext {
                    ip_address: ip,
                    user_agent,
                }),
            },
        )
        .await?;

        tx.commit().await?;
        tracing::info!("[2FA] User {} disabled TOTP", user_id);
        Ok(())
    }

    /// 產生 2FA pending temp JWT（密碼已驗證，但 2FA 未完成）
    pub fn generate_2fa_temp_token(config: &Config, user_id: Uuid) -> Result<String> {
        let now = Utc::now();
        let exp = (now + Duration::seconds(TWO_FA_TEMP_EXPIRES_SECS)).timestamp() as usize;

        let claims = serde_json::json!({
            "sub": user_id.to_string(),
            "purpose": "2fa_pending",
            "exp": exp,
            "iat": now.timestamp(),
        });

        encode(
            &Header::new(Algorithm::ES256),
            &claims,
            &config.jwt_keys.encoding,
        )
        .map_err(|e| AppError::Internal(format!("JWT encode error: {e}")))
    }

    /// 解析 2FA temp token 取得 user_id
    fn decode_2fa_temp_token(config: &Config, token: &str) -> Result<Uuid> {
        // SEC-AUDIT-003: 明確指定 ES256 演算法，防止 algorithm substitution 攻擊
        // SEC-UPG: 升級至 ES256（ECDSA P-256）非對稱簽章
        let mut validation = Validation::new(Algorithm::ES256);
        validation.validate_exp = true;
        // 2FA temp token 不含標準 aud/iss，跳過這些驗證
        validation.validate_aud = false;
        validation.set_required_spec_claims(&["exp"]);

        let data = decode::<serde_json::Value>(token, &config.jwt_keys.decoding, &validation)
            .map_err(|_| AppError::Validation("2FA 驗證碼已過期或無效".into()))?;

        let purpose = data.claims.get("purpose").and_then(|v| v.as_str());
        if purpose != Some("2fa_pending") {
            return Err(AppError::Validation("無效的 2FA token".into()));
        }

        let sub = data
            .claims
            .get("sub")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::Validation("Token 缺少 sub".into()))?;

        Uuid::parse_str(sub).map_err(|_| AppError::Validation("Token sub 無效".into()))
    }

    /// 驗證 2FA 登入（temp token + TOTP/backup code + 防重放消耗），回傳已驗證的 `User`。
    ///
    /// High-3 (#207)：本函式**不**簽發 token。token 簽發改由 handler 在
    /// `create_session` / `end_excess_sessions`（SEC-28 併發上限）之後執行
    /// （session-before-token），與密碼登入路徑一致，避免 session 建立失敗時留孤兒 token。
    pub async fn verify_2fa_and_load_user(
        pool: &PgPool,
        config: &Config,
        temp_token: &str,
        code: &str,
        ip: Option<&str>,
    ) -> Result<User> {
        let user_id = Self::decode_2fa_temp_token(config, temp_token)?;

        // 失敗計數、驗證、寫失敗紀錄與消耗備用碼／TOTP step 全在同一交易與嘗試鎖內，
        // 使用者列也在取鎖後才讀，並發請求看到的是前一個請求提交後的狀態。
        let mut tx = pool.begin().await?;
        Self::begin_2fa_attempt(&mut tx, user_id).await?;

        let user =
            sqlx::query_as::<_, User>("SELECT * FROM users WHERE id = $1 AND is_active = true")
                .bind(user_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or_else(|| AppError::Validation("使用者不存在或已停用".into()))?;

        let stored = user
            .totp_secret_encrypted
            .as_deref()
            .ok_or_else(|| AppError::Internal("2FA enabled but no secret".into()))?;

        // 嘗試 TOTP code；失敗（**含解密失敗**）則嘗試 backup code。backup code 僅需 hash 列、
        // 不需解密 → 金鑰壞 / 信封損毀時仍可用 backup code 救援登入（不被解密失敗的 `?` 擋住）。
        // CSO #3 防重放：TOTP 成功時取得匹配的 time-step，拒絕 step <= 上次已用者
        // （同一 code 在 ±1 窗 ≈90s 內不可重複使用）。backup code 為一次性、走原消耗邏輯。
        let totp_step: Option<u64> = match Self::decrypt_totp_secret(config, user.id, stored) {
            Ok(secret) => Self::verify_totp_code(&secret, code).ok(),
            Err(_) => None,
        };
        let mut consumed_totp_step: Option<i64> = None;
        let mut consumed_backup_code_remaining: Option<usize> = None;
        let verified = match totp_step {
            Some(step) => {
                let step = step as i64;
                // 已用過的 step → 視為重放，拒絕（不消耗、不更新）
                let replayed = user.last_totp_step.is_some_and(|last| step <= last);
                if !replayed {
                    consumed_totp_step = Some(step);
                }
                !replayed
            }
            None => {
                consumed_backup_code_remaining =
                    Self::consume_backup_code(&mut tx, user_id, &user.totp_backup_codes, code)
                        .await?;
                consumed_backup_code_remaining.is_some()
            }
        };

        if !verified {
            Self::record_2fa_failure(tx, user.id, &user.email, ip).await?;
            return Err(AppError::Validation("驗證碼錯誤或已過期".into()));
        }

        // 更新最後登入時間；TOTP 登入時一併記錄已用 step（防重放，CSO #3）。
        // CSO #3b（Gemini PR #524）：單調遞增條件放在 UPDATE 的 WHERE（last_totp_step < $2），
        // 由 DB 保證單一 step 只成功一次；嘗試鎖之外的保底。
        // - consumed_totp_step = Some(step)（TOTP 登入）：WHERE 需 step 嚴格大於現值；
        //   rows_affected == 0 代表 step 已被用過（重放）→ 驗證失敗。
        // - consumed_totp_step = None（backup-code 登入）：$2 IS NULL 分支照常更新 last_login_at，
        //   不動 last_totp_step。
        //
        // `last_login_at` 用 `statement_timestamp()`（本語句開始的時刻），**不是 `NOW()`**
        // （= `transaction_timestamp()`，交易開始時刻）：這個交易一開始就在
        // [`Self::begin_2fa_attempt`] 等 `pg_advisory_xact_lock`，等鎖 N 秒就把最後登入時間
        // 回填 N 秒 —— 登入發生在放鎖之後，卻記成排隊前的時刻。與同交易內
        // [`Self::begin_2fa_attempt`] 的視窗基準、[`Self::record_2fa_failure`] 的
        // `created_at` 同一基準。
        let rows_affected = sqlx::query(
            "UPDATE users SET last_login_at = statement_timestamp(), \
                 last_totp_step = COALESCE($2, last_totp_step) \
             WHERE id = $1 \
               AND ($2::BIGINT IS NULL OR last_totp_step IS NULL OR last_totp_step < $2)",
        )
        .bind(user.id)
        .bind(consumed_totp_step)
        .execute(&mut *tx)
        .await?
        .rows_affected();

        if rows_affected == 0 {
            Self::record_2fa_failure(tx, user.id, &user.email, ip).await?;
            return Err(AppError::Validation("驗證碼錯誤或已過期".into()));
        }

        tx.commit().await?;

        // 備用碼「已使用」日誌只能寫在 commit 成功之後：消耗備用碼是這個交易內的一次
        // UPDATE，上面任何一步（last-login UPDATE、commit 本身）失敗都會回滾、把備用碼
        // 原封不動還原，先寫日誌就會留下一筆「已使用」卻其實還能用的碼。
        if let Some(remaining) = consumed_backup_code_remaining {
            tracing::info!(
                "[2FA] User {} used backup code (remaining: {})",
                user.id,
                remaining
            );
        }
        Ok(user)
    }

    /// 開始一次 2FA 驗證嘗試（2FA 登入與停用 2FA 共用）：在呼叫端交易內取得該使用者的
    /// 2FA 嘗試鎖，視窗內失敗次數已達上限就拒絕。
    ///
    /// 鎖持有到交易結束，所以「查計數 → 驗證 → [`Self::record_2fa_failure`]」對同一使用者
    /// 序列化，並發請求無法一起在計數未滿時通過（做法同 `verify_password_by_id`）。
    /// 必須是交易內第一個取得的鎖，早於任何 users 列鎖：兩個入口取鎖順序一致才不會互相死鎖。
    async fn begin_2fa_attempt(tx: &mut Transaction<'_, Postgres>, user_id: Uuid) -> Result<()> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1::text))")
            .bind(format!("{TWO_FA_ATTEMPT_LOCK_PREFIX}:{user_id}"))
            .execute(&mut **tx)
            .await?;

        // 視窗基準用 statement_timestamp()（本語句開始的時刻）而非 NOW()
        // （= transaction_timestamp()，交易開始時刻、**不含**上面等鎖的時間）：
        // 等鎖 N 秒時 NOW() 會讓視窗往前挪 N 秒，算進早該出窗的失敗，鎖定比設計的
        // TWO_FA_LOCKOUT_WINDOW_MINS 更久。與 record_2fa_failure 的寫入時間戳同一基準。
        // 這裡不用 clock_timestamp()（它 volatile、逐列求值，會讓同一次查詢的各列
        // 用到不同的截止點）；statement_timestamp() 在單一語句內固定。
        let failures: i64 = sqlx::query_scalar(
            r#"SELECT COUNT(*) FROM login_events
               WHERE user_id = $1
                 AND event_type = '2fa_failure'
                 AND created_at > statement_timestamp() - make_interval(mins => $2::integer)"#,
        )
        .bind(user_id)
        .bind(TWO_FA_LOCKOUT_WINDOW_MINS as i32)
        .fetch_one(&mut **tx)
        .await?;

        if failures >= TWO_FA_LOCKOUT_MAX_FAILURES {
            // 訊息講的解法必須真的能解開：鎖定看的是上面這個滑動視窗內的 `2fa_failure`
            // 事件數，重新登入不會刪掉那些事件，重登後的 2FA 步驟照樣撞上同一個上限、
            // 再回一次 429。能解開的只有等視窗過去，所以照 `verify_password_by_id`
            // 的 step-up 鎖定訊息，直接把視窗長度寫出來。
            return Err(AppError::TooManyRequests(format!(
                "2FA 驗證失敗次數過多，請 {TWO_FA_LOCKOUT_WINDOW_MINS} 分鐘後再試"
            )));
        }
        Ok(())
    }

    /// 寫一筆 `2fa_failure` 並提交交易（同時釋放嘗試鎖）。
    ///
    /// 這筆紀錄就是失敗上限的計數來源，寫不進去就回錯，不吞掉。
    ///
    /// `created_at` 用 `statement_timestamp()`，**不是 `NOW()`**（也不能靠欄位預設值，
    /// 它同樣是 `now()`）：`NOW()` = `transaction_timestamp()`，回傳交易開始時刻，
    /// 不含 [`Self::begin_2fa_attempt`] 等 `pg_advisory_xact_lock` 的時間。等鎖 N 秒就把
    /// 失敗時刻回填 N 秒，那筆紀錄提早 N 秒離開視窗，攻擊者提早拿回失敗額度 →
    /// 視窗內的實際失敗次數可超過 `TWO_FA_LOCKOUT_MAX_FAILURES`。
    async fn record_2fa_failure(
        mut tx: Transaction<'_, Postgres>,
        user_id: Uuid,
        email: &str,
        ip: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO login_events (id, user_id, email, event_type, ip_address, created_at)
               VALUES ($1, $2, $3, '2fa_failure', $4::INET, statement_timestamp())"#,
        )
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(email)
        .bind(ip)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// TOTP 時間步長（秒）。與 TOTP::new 第 4 參數一致。
    const TOTP_PERIOD_SECS: u64 = 30;

    /// 驗證 TOTP code（允許 ±1 時間步長），回傳「匹配的時間步」(unix_time / period)。
    ///
    /// 回傳 step 供呼叫端做防重放：登入端記錄最後成功 step，拒絕 step <= 已記錄者，
    /// 避免同一 code 在 ±1 窗（≈90s）內被重複使用（CSO #3）。
    fn verify_totp_code(secret_b32: &str, code: &str) -> Result<u64> {
        use std::time::{SystemTime, UNIX_EPOCH};
        use totp_rs::{Algorithm, Secret, TOTP};

        let secret = Secret::Encoded(secret_b32.to_string());
        let totp = TOTP::new(
            Algorithm::SHA1,
            6,
            1,
            Self::TOTP_PERIOD_SECS,
            secret
                .to_bytes()
                .map_err(|e| AppError::Internal(format!("TOTP secret decode: {e}")))?,
            None,
            String::new(),
        )
        .map_err(|e| AppError::Internal(format!("TOTP init: {e}")))?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| AppError::Internal(format!("TOTP time: {e}")))?
            .as_secs();
        let current_step = now / Self::TOTP_PERIOD_SECS;

        // 保留原 ±1 step 容忍（時鐘漂移），但用 generate 對「每個 step 精確比對」。
        // 不能用 totp.check(code, t)——它本身帶 ±1 skew，會讓 current code 在 current+1
        // 也誤判為真，回傳錯誤的較高 step。回傳精確匹配的 step。
        for step in [
            current_step.saturating_sub(1),
            current_step,
            current_step + 1,
        ] {
            if totp.generate(step * Self::TOTP_PERIOD_SECS) == code {
                return Ok(step);
            }
        }
        Err(AppError::Validation("驗證碼錯誤或已過期".into()))
    }

    /// 純 in-memory 驗證一次性備用碼，回傳匹配位置（若符合）。不寫 DB。
    fn find_matching_backup_code(stored_codes: &Option<Vec<String>>, code: &str) -> Option<usize> {
        let codes = stored_codes.as_ref()?;
        codes.iter().position(|stored| {
            if stored.starts_with("$argon2") {
                use argon2::{
                    password_hash::{phc::PasswordHash, PasswordVerifier},
                    Argon2,
                };
                PasswordHash::new(stored)
                    .ok()
                    .and_then(|h| Argon2::default().verify_password(code.as_bytes(), &h).ok())
                    .is_some()
            } else {
                use sha2::{Digest, Sha256};
                let mut hasher = Sha256::new();
                hasher.update(code.as_bytes());
                let legacy_hash = hex::encode(hasher.finalize());
                stored == &legacy_hash
            }
        })
    }

    /// 驗證並消耗一次性備用碼（2FA 登入用，在呼叫端交易內執行）。
    /// 回傳 `Some(剩餘碼數)` 表示比對成功且已消耗；`None` 表示不符或已被用掉。
    /// DB 錯誤照常回錯。
    ///
    /// **不在這裡寫「已使用」日誌**：消耗只是呼叫端交易內的一次 UPDATE，交易回滾時
    /// 備用碼會原封不動還原。日誌由呼叫端在 `tx.commit()` 成功之後才寫，剩餘碼數就是
    /// 這裡的回傳值。
    ///
    /// disable_totp 不走這裡：它用 `find_matching_backup_code` 純比對，再於同交易內把
    /// `totp_backup_codes` 整欄設為 NULL。
    async fn consume_backup_code(
        conn: &mut PgConnection,
        user_id: Uuid,
        stored_codes: &Option<Vec<String>>,
        code: &str,
    ) -> Result<Option<usize>> {
        let Some(codes) = stored_codes.as_ref() else {
            return Ok(None);
        };
        let Some(i) = Self::find_matching_backup_code(stored_codes, code) else {
            return Ok(None);
        };

        // 原子消耗：以「比對到的那筆儲存值」為鍵，單一 UPDATE 同時完成「確認還在」與「移除」，
        // 不整包寫回清單（舊寫法會讓後寫者把先寫者已移除的碼寫回，一次性碼變可重複使用）。
        // 備用碼是 argon2 加鹽雜湊，以儲存值比對是精確的。rows_affected == 0 ＝ 已被消耗。
        let result = sqlx::query(
            "UPDATE users SET totp_backup_codes = array_remove(totp_backup_codes, $1::text) \
             WHERE id = $2 AND $1::text = ANY(totp_backup_codes)",
        )
        .bind(&codes[i])
        .bind(user_id)
        .execute(conn)
        .await?;
        if result.rows_affected() == 0 {
            return Ok(None);
        }
        Ok(Some(codes.len().saturating_sub(1)))
    }

    /// M5: 使用 Argon2id 加鹽雜湊備用碼（防止預算彩虹表）
    ///
    /// 失敗就回錯、中止 2FA 設定，**不退回無鹽 SHA-256**：備援碼只有 8 位數，無鹽雜湊
    /// 拿到資料庫副本即可低成本還原。argon2 0.6 的 `hash_password` 在內部產生 salt，
    /// 亂數失敗（`Error::RngFailure`）也走這條錯誤路徑。驗證端對既有 SHA-256 舊格式
    /// 的支援（`find_matching_backup_code`）不受影響。
    fn hash_backup_code(code: &str) -> Result<String> {
        use argon2::{password_hash::PasswordHasher, Argon2};
        Argon2::default()
            .hash_password(code.as_bytes())
            .map(|h| h.to_string())
            .map_err(|e| AppError::Internal(format!("Failed to hash backup code: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use totp_rs::{Algorithm, Secret, TOTP};

    /// 產生一個與 verify_totp_code 同參數的 TOTP，回傳 (secret_b32, 當前 code, 當前 step)。
    fn make_totp_now() -> (String, String, u64) {
        let secret = Secret::generate_secret();
        let b32 = secret.to_encoded().to_string();
        let totp = TOTP::new(
            Algorithm::SHA1,
            6,
            1,
            AuthService::TOTP_PERIOD_SECS,
            secret.to_bytes().expect("secret bytes"),
            None,
            String::new(),
        )
        .expect("totp");
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_secs();
        let code = totp.generate(now);
        let step = now / AuthService::TOTP_PERIOD_SECS;
        (b32, code, step)
    }

    #[test]
    fn verify_totp_code_returns_matching_step() {
        let (secret, code, step) = make_totp_now();
        let got = AuthService::verify_totp_code(&secret, &code).expect("valid code");
        // 匹配 step 應為當前步（±1 容忍下，generate(now) 必落在 current）
        assert_eq!(got, step, "回傳 step 應等於當前 time-step");
    }

    #[test]
    fn verify_totp_code_rejects_wrong_code() {
        let (secret, _code, _step) = make_totp_now();
        assert!(
            AuthService::verify_totp_code(&secret, "000000").is_err()
                || AuthService::verify_totp_code(&secret, "999999").is_err(),
            "錯誤碼應被拒"
        );
    }

    /// CSO #3 防重放核心不變式：呼叫端用 step <= last_totp_step 判定重放。
    /// 此處驗證 step 單調性語意（同 code 取得同 step；故 step <= last 即可擋重放）。
    #[test]
    fn totp_step_is_stable_for_same_code_enabling_replay_guard() {
        let (secret, code, _step) = make_totp_now();
        let s1 = AuthService::verify_totp_code(&secret, &code).expect("first");
        let s2 = AuthService::verify_totp_code(&secret, &code).expect("second");
        assert_eq!(s1, s2, "同一 code 兩次驗證回傳相同 step");
        // 呼叫端邏輯：若 last_totp_step = s1，則第二次 s2 <= s1 → 判定重放拒絕
        let last_totp_step: Option<i64> = Some(s1 as i64);
        let replay_rejected = last_totp_step.is_some_and(|last| (s2 as i64) <= last);
        assert!(replay_rejected, "step <= last 應觸發重放拒絕");
    }

    // ==========================================
    // 備援碼 fixture：跨版本相容（R113-1）
    //
    // 備援碼在 DB 內有兩種並存的格式：Argon2id PHC 字串，以及舊版的 SHA-256 hex。
    // PHC 字串由 argon2 0.5.3 以 Argon2::default() 產生（測試專用字串，非真實資料）。
    // 升版時不得修改這些常數來求綠。
    // ==========================================

    const FIXTURE_BACKUP_CODE_PHC: &str = "48271936";
    const FIXTURE_BACKUP_HASH_PHC: &str = "$argon2id$v=19$m=19456,t=2,p=1$ZCQLtWZjx5x/kmh6jyfY+w$DnQYdaYr0acpALOyOhCkwPArfvvv+QqaGsLiMmDrZo8";

    const FIXTURE_BACKUP_CODE_LEGACY: &str = "73920415";
    const FIXTURE_BACKUP_HASH_LEGACY: &str =
        "d4a6418934daeb19250753906c1d43772b005bed46c7862bf9b0a286242f7261";

    #[test]
    fn backup_code_phc_fixture_matches_correct_code() {
        let stored = Some(vec![FIXTURE_BACKUP_HASH_PHC.to_string()]);
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, FIXTURE_BACKUP_CODE_PHC),
            Some(0),
            "舊版 PHC 備援碼雜湊必須能驗證通過"
        );
    }

    #[test]
    fn backup_code_phc_fixture_rejects_wrong_code() {
        let stored = Some(vec![FIXTURE_BACKUP_HASH_PHC.to_string()]);
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, "00000000"),
            None,
            "錯誤備援碼不得通過"
        );
    }

    #[test]
    fn backup_code_legacy_sha256_fixture_still_matches() {
        let stored = Some(vec![FIXTURE_BACKUP_HASH_LEGACY.to_string()]);
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, FIXTURE_BACKUP_CODE_LEGACY),
            Some(0),
            "舊版 SHA-256 備援碼必須仍可驗證"
        );
    }

    #[test]
    fn backup_code_mixed_formats_return_correct_index() {
        let stored = Some(vec![
            FIXTURE_BACKUP_HASH_LEGACY.to_string(),
            FIXTURE_BACKUP_HASH_PHC.to_string(),
        ]);
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, FIXTURE_BACKUP_CODE_PHC),
            Some(1)
        );
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, FIXTURE_BACKUP_CODE_LEGACY),
            Some(0)
        );
    }

    #[test]
    fn hash_backup_code_produces_argon2_not_sha256_fallback() {
        // 鎖住「備援碼雜湊一定是 Argon2id」。hash_backup_code 失敗時回錯而非退回 SHA-256；
        // 這個斷言同時防止日後有人重新加回無聲降級（驗證端的 legacy 分支會讓它驗得過、
        // 其他測試都不會紅）。
        let hashed = AuthService::hash_backup_code("12345678").expect("備援碼雜湊應成功");
        assert!(
            hashed.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "備援碼未產生 Argon2id（可能退回 SHA-256 或預設參數改變）：{hashed}"
        );
        let stored = Some(vec![hashed]);
        assert_eq!(
            AuthService::find_matching_backup_code(&stored, "12345678"),
            Some(0),
            "新產生的備援碼雜湊必須能被自己驗證"
        );
    }
}
