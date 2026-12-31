//! 把舊系統（ipig.pigmodel.asia）匯出的紀錄送進暫存表，供 `legacy_import_approve` 核准寫入。
//!
//! 預設 dry-run（只讀、不寫）；加 `--apply` 才建立批次並寫入暫存。**不會**寫正式紀錄表。
//! 走與 `POST /legacy-import/batches/{id}/records` 相同的 service，所以動物配對、去重與稽核都一致；
//! 做成命令列是因為每週同步時不必再用管理員密碼登入 API。
//!
//! 冪等：同一筆舊系統紀錄（來源＋類別＋編號）只會有一列暫存。每隻動物各自一個 transaction，
//! 中途失敗時修正後直接重跑即可，還沒核准的紀錄會移到新批次。
//!
//! 用法：
//!   legacy_import_stage --file <staging-requests.json> --actor-email <email> [--description ..] [--apply]
//!
//! 檔案內容是 `IngestPigRecordsRequest` 的 JSON 陣列（一隻動物一個元素，每個最多 500 筆）。
//! `--apply` 前一定先整份預檢：只要有一隻配對不到，就整份不寫。
//!
//! 報告含耳號（營運資料）：只印到 stdout，請勿存進 repo。

use std::collections::BTreeMap;

use clap::Parser;
use erp_backend::config::{read_audit_hmac_key_strict, read_secret_strict};
use erp_backend::middleware::ActorContext;
use erp_backend::models::{
    CreateImportBatchRequest, IngestPigRecordsRequest, IngestPigRecordsResultItem,
};
use erp_backend::services::legacy_import::LegacyImportService;
use erp_backend::services::sacrifice_backfill::load_actor;
use erp_backend::services::AuditService;
use sqlx::PgPool;
use uuid::Uuid;

#[derive(Parser, Debug)]
#[command(
    name = "legacy_import_stage",
    about = "Stage legacy records for approval by legacy_import_approve. Dry-run by default."
)]
struct Args {
    /// `IngestPigRecordsRequest` 的 JSON 陣列
    #[arg(long)]
    file: std::path::PathBuf,
    /// 稽核用的操作者 email（必須是啟用中的系統管理員）
    #[arg(long)]
    actor_email: String,
    /// 批次說明
    #[arg(long, default_value = "舊系統同步")]
    description: String,
    /// 真的寫入暫存；不帶就是 dry-run
    #[arg(long, default_value_t = false)]
    apply: bool,
}

/// 「類別／狀態」→ 筆數
type Tally = BTreeMap<String, usize>;

fn tally(into: &mut Tally, results: &[IngestPigRecordsResultItem]) {
    for r in results {
        *into.entry(format!("{}/{}", r.kind, r.status)).or_default() += 1;
    }
}

/// dry-run 會把不合格式的麻醉時間寫在 message；核准時這種紀錄會變成 conflict，要先修檔案。
fn invalid_time_ids(results: &[IngestPigRecordsResultItem]) -> Vec<String> {
    results
        .iter()
        .filter(|r| {
            r.message
                .as_deref()
                .is_some_and(|m| m.contains("WARN_INVALID_TIME"))
        })
        .map(|r| format!("{} {}", r.kind, r.legacy_record_id))
        .collect()
}

/// 整份送一次；回傳統計與有問題的清單。
async fn ingest_all(
    pool: &PgPool,
    actor: &ActorContext,
    batch_id: Uuid,
    requests: &[IngestPigRecordsRequest],
    dry_run: bool,
) -> (Tally, Vec<String>) {
    let mut counts = Tally::new();
    let mut problems = Vec::new();
    for request in requests {
        let request = IngestPigRecordsRequest {
            dry_run,
            ..request.clone()
        };
        let ear = request.pig.ear_tag.as_deref().unwrap_or("?");
        match LegacyImportService::ingest_pig_records(pool, actor, batch_id, &request).await {
            Ok(response) => {
                tally(&mut counts, &response.results);
                problems.extend(
                    invalid_time_ids(&response.results)
                        .into_iter()
                        .map(|id| format!("耳號 {ear}：{id} 麻醉時間格式不對")),
                );
            }
            Err(e) => problems.push(format!("耳號 {ear}：{e}")),
        }
    }
    (counts, problems)
}

fn print_report(title: &str, counts: &Tally, problems: &[String]) {
    println!("== {title} ==");
    for (key, n) in counts {
        println!("{key}: {n}");
    }
    println!(
        "合計 {} 筆，問題 {} 項",
        counts.values().sum::<usize>(),
        problems.len()
    );
    for p in problems {
        println!("問題：{p}");
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let args = Args::parse();

    let text = std::fs::read_to_string(&args.file)
        .map_err(|e| anyhow::anyhow!("無法讀取 {}: {e}", args.file.display()))?;
    let requests: Vec<IngestPigRecordsRequest> =
        serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("檔案格式不對：{e}"))?;

    let pool = PgPool::connect(&read_secret_strict("DATABASE_URL")?).await?;
    let actor = load_actor(&pool, &args.actor_email)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    // service 本身不檢查權限（API 由 handler 檢查），所以這裡只放行系統管理員
    if !actor
        .require_user()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .is_admin()
    {
        anyhow::bail!("actor 必須是系統管理員");
    }

    // dry-run 不會用到 batch_id
    let (counts, problems) = ingest_all(&pool, &actor, Uuid::nil(), &requests, true).await;
    print_report("預檢（未寫入）", &counts, &problems);
    if !problems.is_empty() {
        anyhow::bail!("預檢有 {} 項問題，未寫入任何資料", problems.len());
    }
    if !args.apply {
        return Ok(());
    }

    let hmac_key = read_audit_hmac_key_strict()?.ok_or_else(|| {
        anyhow::anyhow!(
            "--apply 需要 AUDIT_HMAC_KEY（或 AUDIT_HMAC_KEY_FILE，≥44 字元）；\
             未設定會寫出沒有雜湊的稽核紀錄，已中止、未寫入任何資料"
        )
    })?;
    AuditService::init_hmac_key(Some(hmac_key));

    let batch = LegacyImportService::create_batch(
        &pool,
        &actor,
        &CreateImportBatchRequest {
            source: None,
            description: Some(args.description),
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("建立批次失敗：{e}"))?;
    println!("batch_id: {}", batch.id);

    let (counts, problems) = ingest_all(&pool, &actor, batch.id, &requests, false).await;
    print_report("已寫入暫存", &counts, &problems);
    if !problems.is_empty() {
        anyhow::bail!("{} 隻失敗，修正後可直接重跑", problems.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{invalid_time_ids, tally, Tally};
    use erp_backend::models::IngestPigRecordsResultItem;

    fn item(id: &str, status: &str, message: &str) -> IngestPigRecordsResultItem {
        IngestPigRecordsResultItem {
            legacy_record_id: id.to_string(),
            kind: "observation".to_string(),
            status: status.to_string(),
            error_code: None,
            message: Some(message.to_string()),
        }
    }

    #[test]
    fn tally_groups_by_kind_and_status() {
        let mut counts = Tally::new();
        tally(
            &mut counts,
            &[
                item("1", "pending", ""),
                item("2", "pending", ""),
                item("3", "skipped_duplicate", ""),
            ],
        );
        assert_eq!(counts.get("observation/pending"), Some(&2));
        assert_eq!(counts.get("observation/skipped_duplicate"), Some(&1));
    }

    #[test]
    fn invalid_anesthesia_time_is_reported() {
        let ids = invalid_time_ids(&[
            item("1", "pending", "recorder_map=unmatched"),
            item(
                "2",
                "pending",
                "x; WARN_INVALID_TIME anesthesia_start_time='9點'",
            ),
        ]);
        assert_eq!(ids, vec!["observation 2".to_string()]);
    }
}
