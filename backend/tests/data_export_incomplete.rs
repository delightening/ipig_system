//! 全庫匯出：任一張表讀不出來就必須整個失敗，不可交付缺表的檔案。
//!
//! 整合測試只能在獨立丟棄 DB 跑（`TEST_DATABASE_URL`），見 `common/test_db.rs`。

use erp_backend::services::{export_full_database, ExportFormat, ExportParams};
use erp_backend::AppError;
use serial_test::serial;
use sqlx::postgres::PgPoolOptions;

#[path = "common/test_db.rs"]
mod test_db;

fn params(format: ExportFormat) -> ExportParams {
    ExportParams {
        include_audit: false,
        format,
    }
}

#[tokio::test]
#[serial]
async fn export_fails_when_one_table_cannot_be_read() {
    let pool = test_db::connect_disposable(2).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    // 匯出端等不到鎖就放棄，用來模擬「這張表讀取失敗」，不必破壞測試庫的結構。
    let exporter = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::query("SET lock_timeout = '200ms'")
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("connect exporter");

    let mut blocker = pool.begin().await.expect("begin");
    sqlx::query("LOCK TABLE products IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await
        .expect("lock products");
    for format in [ExportFormat::Json, ExportFormat::Zip] {
        match export_full_database(&exporter, params(format)).await {
            Err(AppError::ExportIncomplete(msg)) => assert!(msg.contains("products"), "{msg}"),
            Err(e) => panic!("{format:?}: 錯誤類型不對: {e}"),
            Ok(_) => panic!("{format:?}: 缺表仍回報成功"),
        }
    }
    blocker.rollback().await.expect("rollback");

    for format in [ExportFormat::Json, ExportFormat::Zip] {
        export_full_database(&exporter, params(format))
            .await
            .expect("所有表都讀得到時應匯出成功");
    }
}
