//! 動物基本資料 CSV 匯入：成功與部分失敗都要回報結果，並記下批次狀態。
//!
//! 回歸：批次狀態的 UPDATE 曾用到不存在的欄位，動物已建立卻回 500，使用者會重複匯入。

mod common;

use common::TestApp;
use serde_json::{json, Value};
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
    let (status, body) = upload(&app, &token, "basic", csv).await;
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

/// 已轉出的耳號可以再匯入新動物；已死亡的仍擋。之後匯入體重要記在在場的那一隻。
#[tokio::test]
#[serial]
async fn import_reuses_the_ear_tag_of_a_transferred_animal() {
    let app = TestApp::spawn().await;
    let token = app.login_as_admin().await;

    for (status, reusable) in [("transferred", true), ("euthanized", false)] {
        let created = common::create_animal_with_free_ear_tag(&app, &token, |tag| {
            json!({
                "ear_tag": tag, "breed": "white", "gender": "female",
                "entry_date": "2026-01-15", "entry_weight": 25.5,
                "pen_location": "A01", "force_create": true
            })
        })
        .await;
        let old = Uuid::parse_str(created["id"].as_str().expect("id")).expect("uuid");
        let tag = created["ear_tag"].as_str().expect("ear_tag").to_string();
        sqlx::query("UPDATE animals SET status = $2::animal_status WHERE id = $1")
            .bind(old)
            .bind(status)
            .execute(&app.db_pool)
            .await
            .expect("set status");

        let csv = format!(
            "耳號,品種,性別,出生日期,進場日期,進場體重,欄位編號\n\
             {tag},white,female,2026-08-01,2026-12-03,59,A01\n"
        );
        let (code, body) = upload(&app, &token, "basic", csv).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(
            body["success_count"],
            i32::from(reusable),
            "{status}：{body}"
        );
        if !reusable {
            continue;
        }

        let csv = format!("耳號,測量日期,體重\n{tag},2026-12-10,61\n");
        let (code, body) = upload(&app, &token, "weights", csv).await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["success_count"], 1, "{body}");
        let on_new: bool = sqlx::query_scalar(
            "SELECT w.animal_id <> $1 FROM animal_weights w JOIN animals a ON a.id = w.animal_id \
             WHERE a.ear_tag = $2 AND w.measure_date = '2026-12-10'",
        )
        .bind(old)
        .bind(&tag)
        .fetch_one(&app.db_pool)
        .await
        .expect("weight");
        assert!(on_new, "體重應記在在場的動物");
    }
}

async fn upload(app: &TestApp, token: &str, kind: &str, csv: String) -> (u16, Value) {
    let part = reqwest::multipart::Part::bytes(csv.into_bytes())
        .file_name("animals.csv")
        .mime_str("text/csv")
        .expect("mime");
    let res = app
        .client
        .post(format!("{}/api/v1/animals/import/{kind}", app.address))
        .bearer_auth(token)
        .multipart(reqwest::multipart::Form::new().part("file", part))
        .send()
        .await
        .expect("import request");
    let status = res.status().as_u16();
    (status, res.json().await.expect("json"))
}
