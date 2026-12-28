//! 中文填滿程式允許的字數上限時，資料庫必須存得下（migration 044）。
//!
//! SQL_ASCII 資料庫（正式環境；CI 的 `--locale=C` 亦同）的 `varchar(n)` 以位元組計，
//! 而程式的長度檢查以字元計，兩者若用同一個數字，中文會通過檢查、寫入時才失敗。

mod common;

use common::TestApp;
use erp_backend::middleware::CurrentUser;
use erp_backend::models::CreateAmendmentRequest;
use erp_backend::services::{access, AmendmentService};
use serial_test::serial;
use uuid::Uuid;

/// （資料表, 欄位, 程式允許的字數）
const LIMITS: &[(&str, &str, i32)] = &[
    ("amendments", "title", 200),
    ("animal_blood_test_items", "item_name", 200),
    ("animal_sources", "name", 100),
    ("animal_transfers", "to_institution", 200),
    ("partners", "name", 200),
    ("product_categories", "name", 100),
    ("products", "name", 200),
    ("protocols", "title", 500),
    ("roles", "name", 100),
    ("sku_categories", "name", 50),
    ("sku_subcategories", "name", 50),
    ("storage_locations", "name", 200),
    ("warehouses", "name", 200),
    // 由其他欄位組成或複製而來，至少要裝得下來源
    ("notifications", "title", 200),
    ("expiry_monthly_snapshots", "product_name", 200),
];

#[tokio::test]
#[serial]
async fn columns_hold_the_allowed_number_of_chinese_characters() {
    let app = TestApp::spawn().await;
    for (table, column, chars) in LIMITS {
        let max: i32 = sqlx::query_scalar(
            "SELECT character_maximum_length::int4 FROM information_schema.columns \
             WHERE table_schema = 'public' AND table_name = $1 AND column_name = $2",
        )
        .bind(table)
        .bind(column)
        .fetch_one(&app.db_pool)
        .await
        .unwrap_or_else(|e| panic!("查不到 {table}.{column}：{e}"));
        assert!(
            max >= chars * 4,
            "{table}.{column} 上限 {max} 位元組，裝不下 {chars} 個 UTF-8 字元"
        );
    }
}

#[tokio::test]
#[serial]
async fn amendment_accepts_a_full_length_chinese_title() {
    let app = TestApp::spawn().await;
    let user_id = Uuid::new_v4();
    let protocol_id = Uuid::new_v4();
    let unique = &user_id.to_string()[..8];
    sqlx::query(
        "INSERT INTO users (id, email, password_hash, display_name, is_active, must_change_password) \
         VALUES ($1, $2, 'fake', 'capacity test', true, false)",
    )
    .bind(user_id)
    .bind(format!("capacity-{unique}@test.local"))
    .execute(&app.db_pool)
    .await
    .expect("insert user");
    sqlx::query(
        "INSERT INTO protocols (id, protocol_no, iacuc_no, title, status, pi_user_id, created_by) \
         VALUES ($1, $2, $3, $4, 'APPROVED'::protocol_status, $5, $5)",
    )
    .bind(protocol_id)
    .bind(format!("P-CAP-{unique}"))
    .bind(format!("IACUC-CAP-{unique}"))
    .bind("畫".repeat(500))
    .bind(user_id)
    .execute(&app.db_pool)
    .await
    .expect("500 字的中文計畫標題應可存入");

    let admin = CurrentUser {
        id: user_id,
        email: "capacity@test.local".to_string(),
        roles: vec!["SYSTEM_ADMIN".to_string()],
        permissions: vec![],
        jti: "test".to_string(),
        exp: 0,
        impersonated_by: None,
    };
    let scope =
        access::Scoped::<access::AmendmentWrite>::authorize(&app.db_pool, &admin, protocol_id)
            .await
            .expect("authorize");
    let title = "修".repeat(200);
    let amendment = AmendmentService::create(
        &app.db_pool,
        scope,
        &CreateAmendmentRequest {
            protocol_id,
            title: title.clone(),
            description: None,
            change_items: None,
            changes_content: None,
        },
        user_id,
        None,
    )
    .await
    .expect("200 字的中文修正案標題應可存入");
    assert_eq!(amendment.title, title);
}
