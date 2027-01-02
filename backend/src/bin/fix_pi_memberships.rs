//! 一次性：把匯入者殘留的 PI 成員身分換成計畫真正的主持人。
//!
//! 預設只預覽，加 `--apply` 才寫入。任何一件找不到就整份不寫；沒有殘留的計畫會略過。
//! 不改主持人、負責人或審查資料，也不寄信。
//!
//! `--apply` 需要 `AUDIT_HMAC_KEY`（或 `_FILE`），缺金鑰直接中止。
//!
//! 用法：`fix_pi_memberships --plans PIG-000001,PIG-000002 [--apply]`

use anyhow::{Context, Result};
use clap::Parser;
use erp_backend::config::{read_audit_hmac_key_strict, read_secret_strict};
use erp_backend::services::{AuditService, ProtocolService};
use erp_backend::ActorContext;
use sqlx::PgPool;

#[derive(Parser, Debug)]
#[command(name = "fix_pi_memberships")]
struct Args {
    /// IACUC 編號，以逗號分隔
    #[arg(long, value_delimiter = ',', required = true)]
    plans: Vec<String>,
    /// 真的寫入；不帶就是預覽
    #[arg(long, default_value_t = false)]
    apply: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse();
    let pool = PgPool::connect(&read_secret_strict("DATABASE_URL")?).await?;
    if args.apply {
        let key = read_audit_hmac_key_strict()?.context(
            "--apply 需要 AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE，≥44 字元）；已中止、未寫入任何資料",
        )?;
        AuditService::init_hmac_key(Some(key));
    }
    let actor = ActorContext::System {
        reason: "fix_pi_memberships",
    };
    let fixes = ProtocolService::fix_pi_memberships(&pool, &actor, &args.plans, args.apply).await?;
    for f in &fixes {
        if f.stale {
            println!(
                "更正\t{}：移除 {}，主持人 {}",
                f.iacuc_no, f.importer_name, f.pi_name
            );
        } else {
            println!("沒有殘留，略過\t{}：主持人 {}", f.iacuc_no, f.pi_name);
        }
    }
    let stale = fixes.iter().filter(|f| f.stale).count();
    println!(
        "{}：更正 {stale}、略過 {}。",
        if args.apply {
            "已寫入"
        } else {
            "預覽，未寫入"
        },
        fixes.len() - stale
    );
    Ok(())
}
