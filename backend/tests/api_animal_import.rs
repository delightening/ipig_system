//! 動物基本資料 CSV 匯入：成功與部分失敗都要回報結果，並記下批次狀態。
//!
//! 回歸：批次狀態的 UPDATE 曾用到不存在的欄位，動物已建立卻回 500，使用者會重複匯入。

mod common;

use common::TestApp;
use serde_json::Value;
use serial_test::serial;
use uuid::Uuid;

#[tokio::test]
#[serial]
async fn import_reports_result_and_records_batch() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;
    // 已存在的耳號會被擋；挑兩個沒用過的
    let free: Vec<String> = sqlx::query_scalar(
        "SELECT lpad(n::text, 3, '0') FROM generate_series(100, 999) n \
         WHERE NOT EXISTS (SELECT 1 FROM animals WHERE ear_tag = lpad(n::text, 3, '0')) LIMIT 2",
    )
    .fetch_all(&app.db_pool)
    .await
    .expect("free ear tags");
    let csv = format!(
        "耳號,品種,性別,出生日期,進場日期,進場體重,欄位編號\n\
         {},white,female,2026-08-01,2026-12-03,59,A01\n\
         {},white,female,2026-08-01,2026-12-03,,A01\n",
        free[0], free[1]
    );
    let pen: Uuid = sqlx::query_scalar("SELECT id FROM pens WHERE code = 'A01' AND is_active")
        .fetch_one(&app.db_pool)
        .await
        .expect("pen A01");
    let shown_before = common::displayed_pen_count(&app.db_pool, pen).await;
    let part = reqwest::multipart::Part::bytes(csv.into_bytes())
        .file_name("animals.csv")
        .mime_str("text/csv")
        .expect("mime");
    let res = app
        .client
        .post(format!("{}/api/v1/animals/import/basic", app.address))
        .bearer_auth(&token)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .expect("import request");
    let status = res.status().as_u16();
    let body: Value = res.json().await.expect("json");
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["success_count"], 1, "{body}");
    assert_eq!(body["error_count"], 1, "{body}");
    assert_eq!(
        common::displayed_pen_count(&app.db_pool, pen).await,
        shown_before + 1,
        "匯入的動物應立即計入顯示的頭數"
    );

    let batch_id = Uuid::parse_str(body["batch_id"].as_str().expect("batch id")).expect("uuid");
    let (batch_status, finished, errors): (String, bool, Value) = sqlx::query_as(
        "SELECT status::text, completed_at IS NOT NULL, error_details \
         FROM animal_import_batches WHERE id = $1",
    )
    .bind(batch_id)
    .fetch_one(&app.db_pool)
    .await
    .expect("batch");
    assert_eq!((batch_status.as_str(), finished), ("completed", true));
    assert_eq!(errors[0]["ear_tag"], free[1].as_str());
}
