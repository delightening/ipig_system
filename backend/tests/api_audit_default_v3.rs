//! 一般稽核事件預設走 v3 hash 的回歸測試。
//!
//! 守的規則：新寫入的一般稽核列（非簽章事件），其 HMAC 封印必須包住
//! `entity_type` 與 `entity_id`；事後改「這筆稽核屬於哪個實體」，驗鏈要看得出來。
//!
//! 舊行為：一般事件走 v2，v2 的 hash 不含 entity_type / entity_id，
//! 改這兩欄不會讓封印不符，驗鏈無從發現。簽章事件早就走 v3，只有一般事件有這個縮口。
//!
//! 走真實寫入路徑（`log_activity_tx` → `log_activity` 預存程序 → HMAC），
//! 不直接呼叫 hash 函式：驗證「寫入時算的值」與「驗鏈從資料庫讀回重算的值」一致，
//! 這是改預設版本最大的誤報風險（欄位型別轉換、預存程序是否改值）。
//! 竄改需先停用 immutable trigger，模擬取得資料庫寫入權的攻擊者。

mod common;

use chrono::Utc;
use common::TestApp;
use serial_test::serial;

use erp_backend::services::audit::{ActivityLogEntry, AuditEntity, AuditService};
use erp_backend::ActorContext;

fn system_actor() -> ActorContext {
    ActorContext::System {
        reason: "audit_default_v3_test",
    }
}

async fn write_event(app: &TestApp, event: &str, entity: Option<AuditEntity<'_>>) -> uuid::Uuid {
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    let entry = ActivityLogEntry {
        event_category: "TEST",
        event_type: event,
        entity,
        data_diff: None,
        request_context: None,
    };
    let id = AuditService::log_activity_tx(&mut tx, &system_actor(), entry)
        .await
        .expect("log_activity_tx");
    tx.commit().await.expect("commit");
    id
}

async fn hmac_version_of(app: &TestApp, id: uuid::Uuid) -> Option<i16> {
    sqlx::query_scalar("SELECT hmac_version FROM user_activity_logs WHERE id = $1")
        .bind(id)
        .fetch_one(&app.db_pool)
        .await
        .expect("read hmac_version")
}

/// 繞過 immutable trigger 執行一段竄改 SQL（模擬取得資料庫寫入權的攻擊者）。
///
/// 關閉 trigger、竄改、重開 trigger 放在**同一個交易**：竄改失敗時整段回滾，
/// trigger 不會停在關閉狀態而影響共用測試資料庫的後續測試（CodeRabbit #291）。
async fn tamper_with(app: &TestApp, sql: &'static str, id: uuid::Uuid, bind: Tamper) {
    let mut tx = app.db_pool.begin().await.expect("begin tamper tx");
    sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("disable trigger");
    let query = sqlx::query(sql);
    let query = match bind {
        Tamper::EntityId(v) => query.bind(v),
        Tamper::EntityType(t) => query.bind(t),
    };
    query.bind(id).execute(&mut *tx).await.expect("tamper");
    sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("enable trigger");
    tx.commit().await.expect("commit tamper tx");
}

enum Tamper {
    EntityId(uuid::Uuid),
    EntityType(&'static str),
}

async fn broken_ids(app: &TestApp, from: chrono::DateTime<Utc>) -> Vec<uuid::Uuid> {
    let to = Utc::now() + chrono::Duration::seconds(5);
    AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range")
        .broken_links
        .into_iter()
        .map(|b| b.id)
        .collect()
}

async fn cleanup(app: &TestApp, event_prefix: &str) {
    sqlx::query("DELETE FROM user_activity_logs WHERE event_type LIKE $1")
        .bind(format!("{event_prefix}%"))
        .execute(&app.db_pool)
        .await
        .ok();
}

#[tokio::test]
#[serial]
async fn ordinary_events_are_written_as_v3_and_verify_intact() {
    let app = TestApp::spawn().await;
    let prefix = format!("V3DEF_OK_{}", uuid::Uuid::new_v4().simple());
    let from = Utc::now() - chrono::Duration::seconds(5);

    let with_entity = write_event(
        &app,
        &format!("{prefix}_E"),
        Some(AuditEntity::new(
            "test_entity",
            uuid::Uuid::new_v4(),
            "v3 default",
        )),
    )
    .await;
    let without_entity = write_event(&app, &format!("{prefix}_N"), None).await;

    assert_eq!(
        hmac_version_of(&app, with_entity).await,
        Some(3),
        "一般事件（含實體）應以 v3 寫入"
    );
    assert_eq!(
        hmac_version_of(&app, without_entity).await,
        Some(3),
        "一般事件（無實體）也應以 v3 寫入"
    );

    // 寫入時算的封印必須與驗鏈從資料庫讀回重算的一致，否則每日排程會誤報。
    let broken = broken_ids(&app, from).await;
    assert!(
        !broken.contains(&with_entity) && !broken.contains(&without_entity),
        "新寫入的 v3 一般事件不得被判斷鏈（誤報）：{broken:?}"
    );

    cleanup(&app, &prefix).await;
}

#[tokio::test]
#[serial]
async fn changing_entity_id_of_new_ordinary_event_is_detected() {
    let app = TestApp::spawn().await;
    let prefix = format!("V3DEF_EID_{}", uuid::Uuid::new_v4().simple());
    let from = Utc::now() - chrono::Duration::seconds(5);
    let id = write_event(
        &app,
        &format!("{prefix}_E"),
        Some(AuditEntity::new(
            "test_entity",
            uuid::Uuid::new_v4(),
            "v3 default",
        )),
    )
    .await;

    tamper_with(
        &app,
        "UPDATE user_activity_logs SET entity_id = $1 WHERE id = $2",
        id,
        Tamper::EntityId(uuid::Uuid::new_v4()),
    )
    .await;

    assert!(
        broken_ids(&app, from).await.contains(&id),
        "改一般事件的 entity_id 後，驗鏈必須判斷鏈"
    );

    cleanup(&app, &prefix).await;
}

#[tokio::test]
#[serial]
async fn changing_entity_type_of_new_ordinary_event_is_detected() {
    let app = TestApp::spawn().await;
    let prefix = format!("V3DEF_ETY_{}", uuid::Uuid::new_v4().simple());
    let from = Utc::now() - chrono::Duration::seconds(5);
    let id = write_event(
        &app,
        &format!("{prefix}_E"),
        Some(AuditEntity::new(
            "test_entity",
            uuid::Uuid::new_v4(),
            "v3 default",
        )),
    )
    .await;

    tamper_with(
        &app,
        "UPDATE user_activity_logs SET entity_type = $1 WHERE id = $2",
        id,
        Tamper::EntityType("forged_type"),
    )
    .await;

    assert!(
        broken_ids(&app, from).await.contains(&id),
        "改一般事件的 entity_type 後，驗鏈必須判斷鏈"
    );

    cleanup(&app, &prefix).await;
}
