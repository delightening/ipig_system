use std::str::FromStr;

use clap::Parser;
use erp_backend::config::read_audit_hmac_key_strict;
use erp_backend::services::AuditService;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(
    name = "legacy_import_approve",
    about = "Approve legacy import batch: write staged records into formal tables. Dry-run prints report only."
)]
struct Args {
    /// Database URL (e.g. postgres://user:pass@localhost:5432/db)
    #[arg(env = "DATABASE_URL")]
    database_url: String,
    /// Batch ID to approve
    batch_id: String,
    /// Import user email whose id will be used as created_by when recorder is unmatched/ambiguous (required)
    #[arg(long)]
    import_user_email: String,
    /// Optional CSV mapping file: columns legacy_recorder_name,user_email
    /// When present, created_by is resolved by mapping name → email → user_id (disabled allowed).
    /// Unmapped names fallback to import_user_email.
    #[arg(long)]
    recorder_map: Option<std::path::PathBuf>,
    /// Actor email for audit trail and permission gate; defaults to ADMIN_EMAIL env or admin@ipigsystem.asia
    #[arg(long)]
    actor_email: Option<String>,
    /// Dry-run: do not write formal tables; prints summary JSON
    #[arg(long, default_value_t = false)]
    dry_run: bool,
}

/// 取得本次執行要用的稽核 HMAC 金鑰。
///
/// - dry-run：不寫稽核列，**完全不載入金鑰**（`load` 不會被呼叫）。金鑰檔不存在或讀不到
///   也不能讓預覽失敗，否則原本能出報告的預覽會因為一個用不到的祕密檔而中止。
/// - 真正寫入：金鑰必須取得，取不到就回錯誤。`read_audit_hmac_key_strict` 在金鑰沒設、
///   或短於 44 字元時回 `None`，單純 `init_hmac_key(None)` 不會報錯，只是之後寫的稽核列
///   都沒有雜湊——驗鏈時這種列會被報成斷鏈，所以這裡把「沒有金鑰」變成明確的失敗。
fn resolve_audit_key(
    dry_run: bool,
    load: impl FnOnce() -> anyhow::Result<Option<String>>,
) -> anyhow::Result<Option<String>> {
    if dry_run {
        return Ok(None);
    }
    match load()? {
        Some(key) => Ok(Some(key)),
        None => Err(anyhow::anyhow!(
            "AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE）未設定或長度不足 44 字元：\
             沒有金鑰就會寫出沒有雜湊的稽核列，拒絕執行。若只想預覽請加 --dry-run"
        )),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse();

    let batch_id = Uuid::from_str(&args.batch_id)
        .map_err(|_| anyhow::anyhow!("Invalid batch_id; expect UUID"))?;

    // 稽核雜湊鏈需要 AUDIT_HMAC_KEY。沒初始化時 AuditService 會悄悄略過雜湊，核准後寫出的
    // BATCH_APPROVE 稽核列就沒有 integrity_hash / previous_hash / hmac_version，驗鏈會報斷鏈。
    // 所以真正寫入時一定要取得金鑰、取不到就在動資料庫之前退出；dry-run 不寫稽核，連載入都不做。
    let audit_key = resolve_audit_key(args.dry_run, read_audit_hmac_key_strict)?;
    AuditService::init_hmac_key(audit_key);

    let pool = PgPool::connect(&args.database_url).await?;

    // Resolve actor (for audit); permission gate is ensured by requiring admin or explicit permission
    let actor_email = args
        .actor_email
        .or_else(|| std::env::var("ADMIN_EMAIL").ok())
        .unwrap_or_else(|| "admin@ipigsystem.asia".to_string());
    let actor_user: Option<(Uuid,)> = sqlx::query_as(
        r#"SELECT id FROM users WHERE lower(email) = lower($1) AND is_active = true LIMIT 1"#,
    )
    .bind(&actor_email)
    .fetch_optional(&pool)
    .await?;
    let (actor_id,) = actor_user
        .ok_or_else(|| anyhow::anyhow!(format!("Actor user not found: {}", actor_email)))?;

    // Permission check: admin short-circuit or explicit permission
    // Determine admin via roles membership (SYSTEM_ADMIN or legacy 'admin')
    let is_admin: bool = sqlx::query_scalar(
        r#"
        SELECT EXISTS (
          SELECT 1 FROM user_roles ur
          JOIN roles r ON r.id = ur.role_id
          WHERE ur.user_id = $1 AND r.is_active = true
            AND r.code IN ($2, $3)
        )
        "#,
    )
    .bind(actor_id)
    .bind(erp_backend::constants::ROLE_SYSTEM_ADMIN)
    .bind(erp_backend::constants::ROLE_ADMIN_LEGACY)
    .fetch_one(&pool)
    .await
    .unwrap_or(false);
    if !is_admin {
        let has_perm: Option<bool> = sqlx::query_scalar(
            r#"
            SELECT EXISTS (
              SELECT 1 FROM role_permissions rp
              JOIN user_roles ur ON ur.role_id = rp.role_id
              JOIN permissions p ON p.id = rp.permission_id
              WHERE ur.user_id = $1 AND p.code = 'animal.legacy_import.approve'
            )"#,
        )
        .bind(actor_id)
        .fetch_one(&pool)
        .await?;
        if !has_perm.unwrap_or(false) {
            return Err(anyhow::anyhow!("actor lacks animal.legacy_import.approve"));
        }
    }

    // Resolve import user id (accept disabled accounts)
    let import_user_id: Option<Uuid> = {
        let uid: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = lower($1) LIMIT 1")
                .bind(&args.import_user_email)
                .fetch_optional(&pool)
                .await?;
        if uid.is_none() {
            return Err(anyhow::anyhow!(format!(
                "import user not found: {}",
                args.import_user_email
            )));
        }
        uid
    };

    // Run approval
    let actor = erp_backend::middleware::ActorContext::User(erp_backend::middleware::CurrentUser {
        id: actor_id,
        email: actor_email.clone(),
        roles: vec![],
        permissions: vec![],
        jti: String::new(),
        exp: 0,
        impersonated_by: None,
    });

    // Build recorder mapping (legacy name → user_id), if a CSV file is provided
    let mut name_to_user: std::collections::HashMap<String, uuid::Uuid> =
        std::collections::HashMap::new();
    if let Some(path) = args.recorder_map.as_ref() {
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(true)
            .from_path(path)
            .map_err(|e| anyhow::anyhow!(format!("read recorder_map CSV: {}", e)))?;
        let headers = rdr
            .headers()
            .map_err(|e| anyhow::anyhow!(format!("read CSV headers: {}", e)))?
            .clone();
        let name_idx = headers
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case("legacy_recorder_name"))
            .ok_or_else(|| {
                anyhow::anyhow!("recorder_map CSV missing 'legacy_recorder_name' header")
            })?;
        let email_idx = headers
            .iter()
            .position(|h| h.trim().eq_ignore_ascii_case("user_email"))
            .ok_or_else(|| anyhow::anyhow!("recorder_map CSV missing 'user_email' header"))?;
        for rec in rdr.records() {
            let rec = rec.map_err(|e| anyhow::anyhow!(format!("parse CSV row: {}", e)))?;
            let name = rec.get(name_idx).unwrap_or_default().trim().to_string();
            let email = rec.get(email_idx).unwrap_or_default().trim().to_string();
            if name.is_empty() || email.is_empty() {
                continue;
            }
            if let Some((uid,)) = sqlx::query_as::<_, (uuid::Uuid,)>(
                "SELECT id FROM users WHERE lower(email) = lower($1) LIMIT 1",
            )
            .bind(&email)
            .fetch_optional(&pool)
            .await?
            {
                name_to_user.insert(name, uid);
            } else {
                eprintln!(
                    "recorder_map: email not found, name='{}' email='{}' (falls back to import_user)",
                    name, email
                );
            }
        }
    }

    let (approved, skipped, error_count) =
        erp_backend::services::legacy_import::LegacyImportService::approve_batch(
            &pool,
            &actor,
            batch_id,
            import_user_id,
            args.dry_run,
            if name_to_user.is_empty() {
                None
            } else {
                Some(&name_to_user)
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!(format!("approve failed: {}", e)))?;

    println!(
        "{}",
        serde_json::json!({
            "batch_id": batch_id,
            "dry_run": args.dry_run,
            "approved": approved,
            "skipped": skipped,
            "error": error_count
        })
    );

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_audit_key;
    use std::cell::Cell;

    #[test]
    fn write_run_without_key_is_rejected() {
        assert!(resolve_audit_key(false, || Ok(None)).is_err());
    }

    #[test]
    fn write_run_with_key_passes_the_key_through() {
        let key = "k".repeat(44);
        let got = resolve_audit_key(false, || Ok(Some(key.clone())))
            .ok()
            .flatten();
        assert_eq!(got, Some(key));
    }

    #[test]
    fn write_run_propagates_a_load_error() {
        let got = resolve_audit_key(false, || Err(anyhow::anyhow!("key file unreadable")));
        assert!(got.is_err());
    }

    #[test]
    fn dry_run_never_loads_the_key() {
        let called = Cell::new(false);
        let got = resolve_audit_key(true, || {
            called.set(true);
            Ok(Some("k".repeat(44)))
        });
        assert!(matches!(got, Ok(None)));
        assert!(!called.get(), "dry-run 不該載入金鑰");
    }

    #[test]
    fn dry_run_ignores_an_unreadable_key_file() {
        let got = resolve_audit_key(true, || Err(anyhow::anyhow!("key file unreadable")));
        assert!(matches!(got, Ok(None)));
    }
}
