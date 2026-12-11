use axum::{
    extract::{Request, State},
    http::header,
    middleware::Next,
    response::Response,
};
use jsonwebtoken::{decode, Algorithm, Validation};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{AppError, AppState, Result};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Claims {
    pub sub: Uuid, // user_id
    pub email: String,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
    pub exp: i64,
    pub iat: i64,
    /// 簽發時間（Unix 微秒）。`iat` 只到秒，分不出與 `tokens_valid_after` 同一秒內
    /// 撤銷前後簽發的 token；缺此欄的舊 token 由 `issued_before_revocation` 保守處理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iat_us: Option<i64>,
    /// JWT 唯一識別碼，用於黑名單撤銷（SEC-23）
    #[serde(default)]
    pub jti: String,
    /// 模擬登入時記錄原始管理員 ID（SEC-11）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impersonated_by: Option<Uuid>,
    /// H3: JWT issuer（ipig-backend）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub iss: String,
    /// H3: JWT audience（ipig-system）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub aud: String,
}

impl Claims {
    /// 與 `CurrentUser::is_admin` 同義（共用判定規則：SYSTEM_ADMIN 或 LEGACY admin role）。
    /// JWT 解碼後即可判斷，不需建構完整 `CurrentUser`。
    pub fn is_admin(&self) -> bool {
        self.roles.iter().any(|r| {
            r == crate::constants::ROLE_SYSTEM_ADMIN || r == crate::constants::ROLE_ADMIN_LEGACY
        })
    }
}

/// SEC-33：敏感操作二級認證用 JWT claims（短期 reauth token）
#[derive(Debug, Serialize, Deserialize)]
pub struct ReauthClaims {
    pub sub: Uuid,
    pub exp: i64,
    pub iat: i64,
    /// 固定為 "reauth" 以區別一般 access token
    pub purpose: String,
}

#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub id: Uuid,
    pub email: String,
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
    /// 當前 JWT 的 jti，供登出時加入黑名單（SEC-23）
    pub jti: String,
    /// JWT 過期時間戳，供黑名單清理用（SEC-23）
    pub exp: i64,
    /// 若為模擬登入，記錄原始管理員 ID（SEC-11）
    pub impersonated_by: Option<Uuid>,
}

impl CurrentUser {
    pub fn is_admin(&self) -> bool {
        self.roles.iter().any(|r| {
            r == crate::constants::ROLE_SYSTEM_ADMIN || r == crate::constants::ROLE_ADMIN_LEGACY
        })
    }

    pub fn is_guest(&self) -> bool {
        self.roles.iter().any(|r| r == crate::constants::ROLE_GUEST)
    }

    pub fn has_permission(&self, permission: &str) -> bool {
        // Guest 無任何權限（前端以靜態 demo data 展示，後端 guest_guard 攔截讀取）
        if self.is_guest() {
            return false;
        }
        if self.permissions.iter().any(|p| p == permission) {
            return true;
        }
        if self.is_admin() {
            return true;
        }
        false
    }

    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}

pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response> {
    // 嘗試從多個來源取得 token（優先順序：Bearer Header > Cookie）。
    // Bearer 優先可避免 Cookie 殘留覆蓋正確的 Authorization header，
    // 同時降低 Cookie 注入攻擊風險。
    let token = extract_token_from_bearer(&request)
        .or_else(|| extract_token_from_cookie(&request))
        .ok_or(AppError::Unauthorized)?;

    // R27-3：拆 validate_jwt 與 load_permissions 兩段，控制 auth_middleware 行數。
    let claims = validate_jwt(&state, &token)?;
    // CSO-r3 #3/#4：撤銷舊 access token（改密碼/重設/角色變更前簽發者）。
    enforce_tokens_valid_after(&state, &claims).await?;
    let permissions = load_permissions(&state, &claims).await?;

    let current_user = CurrentUser {
        id: claims.sub,
        email: claims.email,
        roles: claims.roles,
        permissions,
        jti: claims.jti,
        exp: claims.exp,
        impersonated_by: claims.impersonated_by,
    };

    // 把已驗證的 user_id 填入 request tracing span（make_span 預宣告的 Empty 欄位），
    // 讓 ERROR / 5xx 日誌一行可看出「誰觸發」。模擬登入時記真實操作者（被模擬者）。
    tracing::Span::current().record("user_id", tracing::field::display(current_user.id));

    request.extensions_mut().insert(current_user);
    Ok(next.run(request).await)
}

/// 解碼並驗證 JWT — H3 演算法 / audience / issuer + SEC-23 黑名單。
fn validate_jwt(state: &AppState, token: &str) -> Result<Claims> {
    // H3: 明確指定演算法並驗證 audience/issuer，防止跨環境 token 重放。
    // SEC-UPG: 使用 ES256（ECDSA P-256）取代 HS256，防止對稱金鑰暴力破解。
    let mut validation = Validation::new(Algorithm::ES256);
    validation.set_audience(&["ipig-system"]);
    validation.set_issuer(&["ipig-backend"]);
    let token_data = decode::<Claims>(token, &state.config.jwt_keys.decoding, &validation)
        .map_err(|_| AppError::Unauthorized)?;

    // SEC-23: JWT 黑名單撤銷檢查。
    if !token_data.claims.jti.is_empty() && state.jwt_blacklist.is_revoked(&token_data.claims.jti) {
        tracing::warn!(
            "[Auth] JWT jti={} 已被撤銷，拒絕存取",
            token_data.claims.jti
        );
        return Err(AppError::Unauthorized);
    }
    Ok(token_data.claims)
}

/// CSO-r3 #3/#4：撤銷未過期 access token。
///
/// 改密碼 / 重設 / 角色變更時，service 層將 `users.tokens_valid_after` 設為 `NOW()`。
/// 此處比對 token 簽發時間 < `tokens_valid_after` → 拒絕（401），使該時間點前
/// 簽發的所有 access token（含其過時 roles 快照）即時失效。補足 SEC-23 jwt_blacklist
/// 僅能撤銷「當前 jti」（logout）涵蓋不到的「撤銷使用者全部既發 token」場景。
///
/// 成本：每請求一次 users PK 查詢（NULL 時 fast-pass）。本系統低 QPS，可接受；
/// 未來如需省此查詢，可將 `tokens_valid_after` 併入 permission_cache 值一起快取。
async fn enforce_tokens_valid_after(state: &AppState, claims: &Claims) -> Result<()> {
    let tva = crate::repositories::user::find_tokens_valid_after(&state.db, claims.sub).await?;
    if let Some(tva) = tva {
        if issued_before_revocation(claims, tva) {
            tracing::warn!(
                "[Auth] user={} token iat={} 早於 tokens_valid_after={}，拒絕（憑證已變更）",
                claims.sub,
                claims.iat,
                tva
            );
            return Err(AppError::Unauthorized);
        }
    }
    Ok(())
}

/// token 是否簽發於 `tokens_valid_after` 之前（是 → 應拒絕）。
///
/// `tokens_valid_after` 由 DB `NOW()` 寫入，帶微秒；`iat` 只到秒。改密碼會在撤銷後
/// 同一請求內重簽 token，新舊 token 常落在同一秒，所以以微秒級 `iat_us` 比較。
/// 兩個時間分別取自 DB 與 app 的時鐘，假設兩者同步（同主機部署成立）。
///
/// 缺 `iat_us` 的 token（本欄位上線前簽發）只能以秒判斷：撤銷時間向上取整到下一秒，
/// 同一秒內簽發的一律視為撤銷前。這類 token 都早於上線、壽命僅數十分鐘，不會誤殺新 token。
fn issued_before_revocation(claims: &Claims, tva: chrono::DateTime<chrono::Utc>) -> bool {
    match claims.iat_us {
        Some(iat_us) => iat_us < tva.timestamp_micros(),
        None => {
            let tva_ceil_secs = tva.timestamp() + i64::from(tva.timestamp_subsec_nanos() > 0);
            claims.iat < tva_ceil_secs
        }
    }
}

/// 載入使用者權限 + 驗證帳號狀態。
///
/// 行為（Gemini PR #218 High 採納）：
/// - **所有使用者**（包括 admin）皆走 `try_get_with` single-flight + 真實
///   載入 perms（4-table JOIN），確保 cache value 對所有 user_id 語意一致。
/// - 4-table JOIN 對 admin 是「無用 perms」但僅 cache miss 才跑（5min 一次），
///   微小 cost；換得「cache 內容真實」的防禦性深度（未來改 has_permission
///   行為時 cache 內容仍可信）。
/// - 角色變更時 cache 失效由 handlers/{user,role}.rs 的 invalidate 處理。
///
/// H2：moka try_get_with single-flight，cache miss 時並發請求共享同一個 loader
/// future，避免 4-table JOIN stampede。loader 失敗（status 拒絕 / DB 錯誤）
/// 不會被快取，下次請求重試。
///
/// R27-5（Gemini PR #219 採納）：cache.get() 先試命中，避免每請求 alloc
/// `Arc<AtomicBool>`；單一 counter + label `result="hit|miss"` 符合
/// Prometheus best practice。Race（兩並發 get 都 None → 都 try_get_with）
/// 不影響 single-flight 正確性，僅 metrics 微誤差，可接受。
async fn load_permissions(state: &AppState, claims: &Claims) -> Result<Vec<String>> {
    let user_id = claims.sub;
    // R28-7：admin / non-admin 分流量測。admin 走 always-load 4-table JOIN 路徑，
    // 一般用戶用 5min TTL cache；用 label 讓 Grafana 能 filter 出 admin 的
    // miss QPS + 平均延遲，驗證 admin 路徑成本合理。
    let is_admin_label = if claims.is_admin() { "true" } else { "false" };

    // Hit path：fast return，省 try_get_with 的 alloc
    if let Some(perms) = state.permission_cache.get(&user_id).await {
        metrics::counter!(
            "ipig_permission_cache_requests_total",
            "result" => "hit",
            "is_admin" => is_admin_label,
        )
        .increment(1);
        return Ok(perms);
    }

    // Miss path：走 try_get_with single-flight loader
    let db = state.db.clone();
    let result = state
        .permission_cache
        .try_get_with::<_, AppError>(user_id, async move {
            check_user_active_status(&db, user_id).await?;
            crate::repositories::user::list_permission_codes_by_user(&db, user_id).await
        })
        .await
        .map_err(map_cache_loader_error);

    metrics::counter!(
        "ipig_permission_cache_requests_total",
        "result" => "miss",
        "is_admin" => is_admin_label,
    )
    .increment(1);
    result
}

/// CodeRabbit review #210：保留 loader 原始 AppError variant，
/// 避免 Forbidden/NotFound 等被吞成 500。
///
/// **R28-M4 已知限制**：`AppError::Database(sqlx::Error)` 因 `sqlx::Error` 不實作
/// `Clone`，無法在 `Arc::try_unwrap` 失敗（race：>1 holder）時還原 variant，僅
/// fallback 為 `AppError::Internal` + 訊息保留。常見路徑（first-loader 取 Arc 唯一
/// 持有）走 `Ok(e)` 分支不受影響，僅多 holder race window 退化。完整修復需要
/// `moka` 提供 owned-error API 或自訂 cloneable Database wrapper（暫不值得引入）。
fn map_cache_loader_error(arc_err: std::sync::Arc<AppError>) -> AppError {
    match std::sync::Arc::try_unwrap(arc_err) {
        Ok(e) => e,
        Err(arc) => match &*arc {
            AppError::Unauthorized => AppError::Unauthorized,
            AppError::InvalidCredentials(m) => AppError::InvalidCredentials(m.clone()),
            AppError::Forbidden(m) => AppError::Forbidden(m.clone()),
            AppError::NotFound(m) => AppError::NotFound(m.clone()),
            AppError::Validation(m) => AppError::Validation(m.clone()),
            AppError::BadRequest(m) => AppError::BadRequest(m.clone()),
            AppError::Conflict(m) => AppError::Conflict(m.clone()),
            AppError::BusinessRule(m) => AppError::BusinessRule(m.clone()),
            AppError::TooManyRequests(m) => AppError::TooManyRequests(m.clone()),
            AppError::Internal(m) => AppError::Internal(m.clone()),
            // Database (sqlx::Error 不可 Clone) 走此分支，至少訊息保留供觀測
            e => AppError::Internal(format!("permission cache loader: {e}")),
        },
    }
}

/// BIZ-16 helper：檢查 user 是否仍 active 且未過期，否則回 Unauthorized。
///
/// R27-4：SQL 已下放至 `repositories::user::find_user_active_status_by_id`；
/// 本函式僅做業務判斷（拒停用 / 拒過期 / 拒不存在）。
async fn check_user_active_status(pool: &sqlx::PgPool, user_id: Uuid) -> Result<()> {
    // R28-M4：直接透傳 repository 的 AppError::Database，不再 wrap 成 Internal
    // 而失去錯誤 variant context（與 load_permissions 路徑的 error preservation
    // 邏輯一致；caller 需要 Database/Forbidden/etc 區分）。inspect_err 保留 log。
    let row = crate::repositories::user::find_user_active_status_by_id(pool, user_id)
        .await
        .inspect_err(|e| {
            tracing::error!("[Auth] 無法查詢使用者 {} 狀態: {}", user_id, e);
        })?;

    match row {
        Some((is_active, expires_at)) => {
            if !is_active {
                tracing::warn!("[Auth] 使用者 {} 帳號已停用，拒絕存取", user_id);
                return Err(AppError::Unauthorized);
            }
            if let Some(exp) = expires_at {
                if exp < chrono::Utc::now() {
                    tracing::warn!("[Auth] 使用者 {} 帳號已過期，拒絕存取", user_id);
                    return Err(AppError::Unauthorized);
                }
            }
            Ok(())
        }
        None => {
            tracing::warn!("[Auth] 使用者 {} 不存在，拒絕存取", user_id);
            Err(AppError::Unauthorized)
        }
    }
}

/// 從 Cookie header 提取 access_token
fn extract_token_from_cookie(request: &Request) -> Option<String> {
    let cookie_header = request.headers().get(header::COOKIE)?.to_str().ok()?;
    cookie_header
        .split(';')
        .map(|s| s.trim())
        .find(|s| s.starts_with("access_token="))
        .map(|s| s.trim_start_matches("access_token=").to_string())
}

/// 從 Authorization: Bearer header 提取 token（向後相容）
fn extract_token_from_bearer(request: &Request) -> Option<String> {
    let auth_header = request
        .headers()
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    auth_header.strip_prefix("Bearer ").map(|s| s.to_string())
}

/// 權限檢查巨集
#[macro_export]
macro_rules! require_permission {
    ($user:expr, $permission:expr) => {
        if !$user.has_permission($permission) {
            return Err($crate::AppError::Forbidden(format!(
                "Permission denied: requires {}",
                $permission
            )));
        }
    };
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeZone, Utc};

    use super::{issued_before_revocation, Claims};

    /// 撤銷時間點：某一秒再過 400 ms（`NOW()` 寫入的 tokens_valid_after 帶亞秒）。
    const REVOKED_SEC: i64 = 1_800_000_000;
    const REVOKED_SUBSEC_NANOS: u32 = 400_000_000;

    fn revoked_at() -> DateTime<Utc> {
        Utc.timestamp_opt(REVOKED_SEC, REVOKED_SUBSEC_NANOS)
            .single()
            .expect("valid timestamp")
    }

    fn claims_with_iat(iat: i64) -> Claims {
        Claims {
            sub: uuid::Uuid::nil(),
            email: String::new(),
            roles: vec![],
            permissions: vec![],
            exp: iat + 900,
            iat,
            iat_us: None,
            jti: String::new(),
            impersonated_by: None,
            iss: String::new(),
            aud: String::new(),
        }
    }

    #[test]
    fn token_from_earlier_second_is_rejected() {
        assert!(issued_before_revocation(
            &claims_with_iat(REVOKED_SEC - 1),
            revoked_at()
        ));
    }

    #[test]
    fn token_from_later_second_is_accepted() {
        assert!(!issued_before_revocation(
            &claims_with_iat(REVOKED_SEC + 1),
            revoked_at()
        ));
    }

    /// 只有秒級 iat 的 token 落在撤銷那一秒：無法證明它簽發於撤銷之後，必須拒絕。
    #[test]
    fn second_precision_token_in_revocation_second_is_rejected() {
        assert!(issued_before_revocation(
            &claims_with_iat(REVOKED_SEC),
            revoked_at()
        ));
    }

    /// 撤銷時間剛好落在整秒：該秒簽發的秒級 token 不早於撤銷，應放行。
    #[test]
    fn second_precision_token_at_whole_second_revocation_is_accepted() {
        let tva = Utc
            .timestamp_opt(REVOKED_SEC, 0)
            .single()
            .expect("valid timestamp");
        assert!(!issued_before_revocation(
            &claims_with_iat(REVOKED_SEC),
            tva
        ));
    }

    fn claims_issued_at_micros(iat_us: i64) -> Claims {
        Claims {
            iat_us: Some(iat_us),
            ..claims_with_iat(iat_us.div_euclid(1_000_000))
        }
    }

    #[test]
    fn token_issued_just_before_revocation_in_same_second_is_rejected() {
        let tva = revoked_at();
        assert!(issued_before_revocation(
            &claims_issued_at_micros(tva.timestamp_micros() - 1),
            tva
        ));
    }

    /// 改密碼後同一請求重簽的 token：與撤銷同一秒但在其後，必須放行。
    #[test]
    fn token_issued_just_after_revocation_in_same_second_is_accepted() {
        let tva = revoked_at();
        assert!(!issued_before_revocation(
            &claims_issued_at_micros(tva.timestamp_micros() + 1),
            tva
        ));
    }
}
