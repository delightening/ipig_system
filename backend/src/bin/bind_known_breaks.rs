//! 稽核鏈已知斷鏈白名單綁定工具（migration 028 的配套，一次性）。
//!
//! 用途：把 `audit_chain_known_breaks` 中尚未綁定（`bound_expected_hash IS NULL`）的列，
//! 綁上驗鏈程式依「目前內容 + 金鑰」重算出的 `expected_hash`。綁定之後，那些列在登記後
//! 若內容再被改動，驗鏈會把它轉為真正的斷鏈並告警。
//!
//! ⚠️ 綁定的是**執行當下**的內容：本工具不證明內容從未被改過。執行前請先確認白名單
//! 來源（2026-06-09 全史驗證調查）與目前狀態一致，並先看 dry-run 輸出。
//!
//! 預設為 dry-run（只列出會綁哪些、不寫入）；加 `--apply` 才寫入。可重複執行：
//! 已綁定的列一律略過、不覆寫。
//!
//! 執行（需與寫入端相同的 HMAC 金鑰）：
//! ```bash
//! DATABASE_URL=postgres://postgres:<pw>@127.0.0.1:5433/ipig_db \
//! AUDIT_HMAC_KEY_FILE=./secrets/audit_hmac_key.txt \
//! cargo run --release --bin bind_known_breaks            # dry-run
//! cargo run --release --bin bind_known_breaks -- --apply  # 實際寫入
//! ```
//! 也可改用 `AUDIT_HMAC_KEY=<key>` 直接提供金鑰。

use std::env;

use sqlx::postgres::PgPoolOptions;

use erp_backend::services::AuditService;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    let apply = env::args().any(|a| a == "--apply");

    let db_url = env::var("DATABASE_URL").map_err(|_| anyhow::anyhow!("DATABASE_URL 必須設定"))?;

    let key = match env::var("AUDIT_HMAC_KEY") {
        Ok(k) => k,
        Err(_) => {
            let path = env::var("AUDIT_HMAC_KEY_FILE")
                .map_err(|_| anyhow::anyhow!("需設定 AUDIT_HMAC_KEY 或 AUDIT_HMAC_KEY_FILE"))?;
            std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("讀取 AUDIT_HMAC_KEY_FILE={path} 失敗: {e}"))?
                .trim()
                .to_string()
        }
    };
    // 金鑰錯誤會讓全史驗鏈全面不符，綁進去的值就是錯的；與 verify_audit_chain 同一道防線。
    if key.len() < 44 {
        return Err(anyhow::anyhow!(
            "HMAC 金鑰長度 {} < 44，與寫入端不符，重算值會全面錯誤；中止",
            key.len()
        ));
    }
    AuditService::init_hmac_key(Some(key));

    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&db_url)
        .await?;

    let report = AuditService::bind_known_breaks(&pool, !apply).await?;

    println!(
        "=== 稽核白名單綁定（{}）===",
        if apply {
            "已寫入"
        } else {
            "dry-run，未寫入"
        }
    );
    println!("本次綁定        : {}", report.bound.len());
    // 逐筆列出，讓操作者在 --apply 之前能與調查清單核對。
    let bound_label = if apply { "bound" } else { "will_bind" };
    for id in &report.bound {
        println!("  {bound_label} log_id={id}");
    }
    println!("先前已綁定略過  : {}", report.already_bound);
    println!(
        "無法綁定        : {}（本來就沒有 integrity_hash，沒有隨內容變動的封印可綁；仍只靠 log_id 放行）",
        report.unbindable.len()
    );
    for id in &report.unbindable {
        println!("  unbindable log_id={id}");
    }
    println!(
        "目前並不斷鏈    : {}（白名單有、驗鏈不斷，未綁，請人工判斷）",
        report.not_currently_broken.len()
    );
    for id in &report.not_currently_broken {
        println!("  not_broken log_id={id}");
    }
    if !apply {
        println!("（dry-run）確認無誤後加 --apply 寫入。");
    }

    Ok(())
}
