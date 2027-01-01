//! 一次性：替已匯入的計畫補建聯絡人帳號，並掛上該計畫。
//!
//! 預設只預覽，加 `--apply` 才寫入。**不寄信**：帳號在 admin 核准開通信之前不能登入。
//! 名單有任何一列不能處理就整份不寫；重跑時已是計畫成員的會略過。
//!
//! 名單是 JSON 陣列（含個人資料，請勿放進 repo），每列：
//! `{"iacuc_no", "name", "email", "phone"?, "organization"?}`
//!
//! `--apply` 需要 `AUDIT_HMAC_KEY`（或 `_FILE`），缺金鑰直接中止。
//!
//! 用法：`add_contact_accounts --file <contacts.json> [--apply]`

use anyhow::{Context, Result};
use clap::Parser;
use erp_backend::config::{read_audit_hmac_key_strict, read_secret_strict};
use erp_backend::services::{
    protocol::contact_accounts::{ContactEntry, ContactOutcome},
    AuditService, ProtocolService,
};
use erp_backend::ActorContext;
use sqlx::PgPool;

#[derive(Parser, Debug)]
#[command(name = "add_contact_accounts")]
struct Args {
    /// 聯絡人名單 JSON
    #[arg(long)]
    file: std::path::PathBuf,
    /// 真的寫入；不帶就是預覽
    #[arg(long, default_value_t = false)]
    apply: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse();
    let text = std::fs::read_to_string(&args.file)
        .with_context(|| format!("無法讀取 {}", args.file.display()))?;
    let entries: Vec<ContactEntry> = serde_json::from_str(&text).context("名單格式不正確")?;
    let labels: Vec<String> = entries
        .iter()
        .map(|e| format!("{} {} <{}>", e.iacuc_no, e.name, e.email))
        .collect();

    let pool = PgPool::connect(&read_secret_strict("DATABASE_URL")?).await?;
    let outcomes = if args.apply {
        let key = read_audit_hmac_key_strict()?.context(
            "--apply 需要 AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE，≥44 字元）；已中止、未寫入任何資料",
        )?;
        AuditService::init_hmac_key(Some(key));
        let actor = ActorContext::System {
            reason: "add_contact_accounts",
        };
        ProtocolService::add_contact_accounts(&pool, &actor, entries).await?
    } else {
        ProtocolService::preview_contact_accounts(&pool, entries).await?
    };

    for (label, outcome) in labels.iter().zip(&outcomes) {
        let what = match outcome {
            ContactOutcome::Created => "新建帳號",
            ContactOutcome::Linked => "沿用帳號",
            ContactOutcome::AlreadyMember => "已是成員，略過",
        };
        println!("{what}\t{label}");
    }
    let count = |o| outcomes.iter().filter(|x| **x == o).count();
    println!(
        "{}：新建 {}、沿用 {}、略過 {}。沒有寄出任何信。",
        if args.apply {
            "已寫入"
        } else {
            "預覽，未寫入"
        },
        count(ContactOutcome::Created),
        count(ContactOutcome::Linked),
        count(ContactOutcome::AlreadyMember)
    );
    Ok(())
}
