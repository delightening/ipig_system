// 啟動時 AUDIT_HMAC_KEY 必備檢查。
//
// 背景：config_check 的 warn_count fail-fast 只在 `is_production()` 生效，而
// `APP_ENV=staging` 屬非 production，缺 key 時會繞過檢查，之後 audit 照寫但 HMAC 靜默跳過。
// 本檢查把 staging 與 production 同列為「必須有 key」，缺 key 拒絕啟動。
// 只強制「有／無」；長度門檻（`AUDIT_HMAC_KEY_MIN_LEN`）仍由 `config::read_audit_hmac_key`
// 讀取時套用（長度不足視同無 key），本檔不另外新增長度檢查。

use crate::config::Config;

/// 純函式：該環境字串是否必須設定 AUDIT_HMAC_KEY（production 與 staging）。
fn requires_audit_hmac_key_from_env(env: &str) -> bool {
    super::is_production_from_env(env) || env.trim().eq_ignore_ascii_case("staging")
}

/// 純函式：依環境與是否有 key 判定是否可啟動。
fn check_audit_hmac_key(env: &str, has_key: bool) -> anyhow::Result<()> {
    if !has_key && requires_audit_hmac_key_from_env(env) {
        anyhow::bail!(
            "AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE）未設定或長度不足；\
             staging / production 必須設定，否則稽核日誌 HMAC chain 會靜默缺漏。拒絕啟動。"
        );
    }
    Ok(())
}

/// 啟動時呼叫：staging / production 缺 AUDIT_HMAC_KEY → Err（呼叫端應直接中止啟動）。
/// 其他環境（dev/test/ci/local）放行，但每次無 key 的 audit 寫入會記 `tracing::error`。
pub fn ensure_audit_hmac_key(config: &Config) -> anyhow::Result<()> {
    let env = std::env::var("APP_ENV")
        .or_else(|_| std::env::var("RUST_ENV"))
        .unwrap_or_default();
    let result = check_audit_hmac_key(&env, config.audit_hmac_key.is_some());
    if let Err(e) = &result {
        tracing::error!("{e}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::check_audit_hmac_key;

    #[test]
    fn staging_without_key_is_rejected() {
        for env in ["staging", "Staging", " STAGING "] {
            assert!(check_audit_hmac_key(env, false).is_err(), "{env:?}");
        }
    }

    #[test]
    fn production_without_key_is_rejected() {
        // 未設定 / production / 未知值一律視為 production（fail-safe）。
        for env in ["", "production", "prod", "unknown"] {
            assert!(check_audit_hmac_key(env, false).is_err(), "{env:?}");
        }
    }

    #[test]
    fn staging_and_production_with_key_are_ok() {
        for env in ["staging", "production", ""] {
            assert!(check_audit_hmac_key(env, true).is_ok(), "{env:?}");
        }
    }

    #[test]
    fn local_envs_without_key_still_allowed() {
        for env in [
            "development",
            "dev",
            "debug",
            "test",
            "testing",
            "ci",
            "local",
        ] {
            assert!(check_audit_hmac_key(env, false).is_ok(), "{env:?}");
        }
    }
}
