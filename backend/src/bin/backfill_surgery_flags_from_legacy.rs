//! 一次性：補正舊系統匯入的手術紀錄中，被一律存成「否」的兩個勾選欄位。
//!
//! 預設 dry-run（只讀、不寫）；加 `--apply` 才寫入。規則見
//! `services/animal/surgery_flag_backfill.rs`。冪等：補正後的紀錄不會再列出。
//!
//! 用法：
//!   DATABASE_URL_FILE=... AUDIT_HMAC_KEY_FILE=... \
//!     backfill_surgery_flags_from_legacy --actor-email <系統管理員 email> [--apply]
//!
//! 報告含耳號（營運資料）：只印到 stdout，請勿存進 repo。

use clap::Parser;
use erp_backend::config::{read_audit_hmac_key_strict, read_secret_strict};
use erp_backend::services::sacrifice_backfill::load_actor;
use erp_backend::services::surgery_flag_backfill::{apply_one, evaluate};
use erp_backend::services::AuditService;
use sqlx::PgPool;

#[derive(Parser, Debug)]
#[command(
    name = "backfill_surgery_flags_from_legacy",
    about = "Restore two surgery flags dropped by the legacy import. Dry-run by default."
)]
struct Args {
    /// 稽核用的操作者 email（必須是啟用中的使用者，且有動物寫入權限）
    #[arg(long)]
    actor_email: String,
    /// 真的寫入；不帶就是 dry-run
    #[arg(long, default_value_t = false)]
    apply: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse();

    let pool = PgPool::connect(&read_secret_strict("DATABASE_URL")?).await?;
    let actor = load_actor(&pool, &args.actor_email)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let (manual, fixes): (Vec<_>, Vec<_>) = evaluate(&pool)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .into_iter()
        .partition(|f| f.edited);

    if args.apply {
        let hmac_key = read_audit_hmac_key_strict()?.ok_or_else(|| {
            anyhow::anyhow!(
                "--apply 需要 AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE，≥44 字元）；\
                 已中止、未寫入任何資料"
            )
        })?;
        AuditService::init_hmac_key(Some(hmac_key));
    }

    let mut failed = 0;
    println!("耳號 | 手術日期 | 第一次實驗 | 不需用藥 | 結果");
    for f in &fixes {
        let result = if !args.apply {
            "可補正（未寫入）".to_string()
        } else {
            match apply_one(&pool, &actor, f).await {
                Ok(()) => "已補正".to_string(),
                Err(e) => {
                    failed += 1;
                    format!("失敗：{e}")
                }
            }
        };
        println!(
            "{} | {} | {} | {} | {result}",
            f.ear_tag,
            f.surgery_date,
            if f.set_first_experiment {
                "否→是"
            } else {
                "不動"
            },
            if f.set_no_medication {
                "否→是"
            } else {
                "不動"
            },
        );
    }
    for f in &manual {
        println!(
            "{} | {} | 匯入後有人改過，待人工確認",
            f.ear_tag, f.surgery_date
        );
    }
    println!(
        "彙總：手術 {} 筆（第一次實驗 {}、不需用藥 {}）／待人工 {}／失敗 {failed}",
        fixes.len(),
        fixes.iter().filter(|f| f.set_first_experiment).count(),
        fixes.iter().filter(|f| f.set_no_medication).count(),
        manual.len(),
    );
    if failed > 0 {
        anyhow::bail!("{failed} 筆失敗，修正後可直接重跑");
    }
    Ok(())
}
