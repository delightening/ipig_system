//! R26 Service-driven Audit 整合測試
//!
//! 對應 docs/plans/R26_FullPlan.md DoD-3 / DoD-6 機械式驗證需求。
//! Critical review (PR #194 之前) 發現整合測試完全缺失，本檔補上。
//!
//! ## 測試範圍
//!
//! 1. **`tx_rollback_does_not_persist_audit`**
//!    - 驗證 SDD 核心保證：tx rollback 時 audit 也不會落地。
//!    - 對應 fullplan §7 模板的「失敗自動 rollback」。
//!
//! 2. **`tx_commit_persists_audit_with_chain`**
//!    - 驗證 tx commit 後 audit 寫入並形成 HMAC chain。
//!    - 對應 DoD-2 (UPDATE 含 before/after JSON) + SEC-34 (HMAC chain)。
//!
//! 3. **`hmac_chain_broken_detected_by_verify`**
//!    - 驗證 verify_chain_range 能偵測手動篡改 row 的斷鏈情況。
//!    - 對應 DoD-3 (HMAC chain 完整性 + audit_chain_verify cron)。
//!
//! 4. **`concurrent_audit_writes_no_chain_race`**
//!    - 10 並發 log_activity_tx 全部成功且每筆有 integrity_hash（advisory
//!      lock + HMAC chain 序列化）。對應 DoD-6 規劃強度。
//!    - **並發度**：10（R28-2 從原 3 升級）— TestApp::spawn 的 PgPool
//!      `max_connections=15`（R28-2 從 5 升級），10 < 15 仍有 5 條 conn 預留
//!      給 spawn 內部的 `init_hmac_key` 等開銷；advisory lock 序列化所有 audit
//!      writes，無 chain race。
//!
//! ## 測試環境
//!
//! 直接使用 `TestApp::spawn().db_pool` 取 connection pool。
//! 不需要 HTTP layer — 測試目標為 service 層原子性，不關 axum routing。
//!
//! ## HMAC key 初始化
//!
//! `TestApp::spawn` 於 startup 呼叫 `AuditService::init_hmac_key`，fallback
//! 順序：`AUDIT_HMAC_KEY` env → `config.audit_hmac_key` → hardcoded 測試值。
//! 因此 CI 即使沒設 env 也能跑 HMAC 相關測試。

mod common;

use common::TestApp;

use erp_backend::services::audit::{
    ActivityLogEntry, AuditEntity, AuditService, ChainVerificationReport,
};
use erp_backend::{ActorContext, SYSTEM_USER_ID};

use chrono::Utc;
use serde_json::json;
use serial_test::serial;
use sqlx::Row;
use std::time::Duration;

fn system_actor() -> ActorContext {
    ActorContext::System {
        reason: "r26_integration_test",
    }
}

fn make_entry<'a>(category: &'a str, event: &'a str, name: &'a str) -> ActivityLogEntry<'a> {
    ActivityLogEntry {
        event_category: category,
        event_type: event,
        entity: Some(AuditEntity::new("test_entity", uuid::Uuid::new_v4(), name)),
        data_diff: None,
        request_context: None,
    }
}

// ============================================================
// Test 1: tx rollback 不持久化 audit
// ============================================================

#[tokio::test]
async fn tx_rollback_does_not_persist_audit() {
    let app = TestApp::spawn().await;

    let unique_event = format!("R26_TEST_ROLLBACK_{}", uuid::Uuid::new_v4().simple());
    let actor = system_actor();

    // Phase 1: 開 tx → 寫 audit → rollback
    let mut tx = app.db_pool.begin().await.expect("begin tx");

    let entry = make_entry("TEST", &unique_event, "rollback test");
    let log_id = AuditService::log_activity_tx(&mut tx, &actor, entry)
        .await
        .expect("log_activity_tx should succeed inside tx");

    // 驗證在 tx 內可看到該 row
    let row: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM user_activity_logs WHERE event_type = $1 AND id = $2")
            .bind(&unique_event)
            .bind(log_id)
            .fetch_one(&mut *tx)
            .await
            .expect("count inside tx");
    assert_eq!(row.0, 1, "tx 內應看到剛寫入的 audit row");

    // Rollback（不 commit）
    tx.rollback().await.expect("rollback");

    // Phase 2: 從 pool 重新查 — audit row 應不存在
    let after: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM user_activity_logs WHERE event_type = $1")
            .bind(&unique_event)
            .fetch_one(&app.db_pool)
            .await
            .expect("count after rollback");
    assert_eq!(after.0, 0, "rollback 後 audit row 不應持久化");
}

// ============================================================
// Test 2: tx commit 持久化 audit + HMAC chain 連續
// ============================================================

#[tokio::test]
async fn tx_commit_persists_audit_with_chain() {
    let app = TestApp::spawn().await;

    let unique_prefix = format!("R26_TEST_COMMIT_{}", uuid::Uuid::new_v4().simple());
    let actor = system_actor();

    // Phase 1: 開 tx → 寫 3 筆 audit → commit
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    let mut written_ids: Vec<uuid::Uuid> = Vec::with_capacity(3);

    for i in 0..3 {
        let event = format!("{}_{}", unique_prefix, i);
        let display = format!("commit test {}", i);
        let entry = make_entry("TEST", &event, &display);
        let id = AuditService::log_activity_tx(&mut tx, &actor, entry)
            .await
            .expect("log_activity_tx in batch");
        written_ids.push(id);
    }

    tx.commit().await.expect("commit");

    // Phase 2: 從 pool 查 3 筆都已持久化
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM user_activity_logs WHERE event_type LIKE $1 AND actor_user_id = $2",
    )
    .bind(format!("{}%", unique_prefix))
    .bind(SYSTEM_USER_ID)
    .fetch_one(&app.db_pool)
    .await
    .expect("count after commit");
    assert_eq!(count.0, 3, "commit 後 3 筆 audit row 全部持久化");

    // Phase 3: 驗證 HMAC chain — 每筆都有 integrity_hash
    for id in &written_ids {
        let row = sqlx::query("SELECT integrity_hash FROM user_activity_logs WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db_pool)
            .await
            .expect("fetch row");
        let hash: Option<String> = row.try_get("integrity_hash").expect("get integrity_hash");
        assert!(
            hash.is_some() && !hash.as_deref().unwrap_or("").is_empty(),
            "audit row {id} 應有 non-empty integrity_hash（TestApp::spawn 已 init_hmac_key）"
        );
    }
}

// ============================================================
// Test 2b (migration 095 回歸): 單一 tx 寫多筆 audit → created_at 唯一 + 鏈接正確
//
// 修復前：created_at 預設 now()（tx 內固定）→ 同 tx 多筆 row created_at 相同；HMAC chain
// 以 (created_at, id) 排序、id 為隨機 UUID → 寫入序 ≠ 排序序 → previous_hash 與排序後的
// 前一筆對不上 → 斷鏈（prod 觀察到 16 筆此類）。migration 095 改 clock_timestamp() 後，
// 同 tx 內 created_at 嚴格遞增且唯一，(created_at, id) 排序 == 寫入序 == 鏈接序。
//
// 本測試只檢查「自己寫入的 row」，不依賴時間窗，避免與其他測試（如 Test 3 故意篡改）互相污染。
// ============================================================

#[tokio::test]
async fn multi_audit_single_tx_keeps_chain_linked() {
    let app = TestApp::spawn().await;

    let unique_prefix = format!("R26_TEST_MULTITX_{}", uuid::Uuid::new_v4().simple());
    let actor = system_actor();

    // 單一 tx 內寫 6 筆 audit（模擬「核准+簽章」「單據+明細」「匯入+簽章」等多事件工作流）
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    for i in 0..6 {
        let event = format!("{}_{}", unique_prefix, i);
        let display = format!("multi-tx audit {}", i);
        let entry = make_entry("TEST", &event, &display);
        AuditService::log_activity_tx(&mut tx, &actor, entry)
            .await
            .expect("log_activity_tx in single-tx batch");
    }
    tx.commit().await.expect("commit");

    // 取回這 6 筆，依 (created_at, id) 排序（= verifier 的鏈接順序）
    let rows = sqlx::query(
        "SELECT created_at, integrity_hash, previous_hash FROM user_activity_logs \
         WHERE event_type LIKE $1 ORDER BY created_at ASC, id ASC",
    )
    .bind(format!("{}%", unique_prefix))
    .fetch_all(&app.db_pool)
    .await
    .expect("fetch multi-tx rows");
    assert_eq!(rows.len(), 6, "應寫入 6 筆");

    // (a) 6 筆 created_at 必須各不相同（證明 clock_timestamp 預設生效；=1 代表仍是 now() → 會斷鏈）
    let mut timestamps: Vec<chrono::DateTime<Utc>> =
        rows.iter().map(|r| r.get("created_at")).collect();
    timestamps.dedup();
    assert_eq!(
        timestamps.len(),
        6,
        "migration 095：同一 tx 的 6 筆 audit created_at 應各不相同（clock_timestamp），\
         去重後剩 {}（若為 1 代表仍用 now()，會造成排序歧義斷鏈）",
        timestamps.len()
    );

    // (b) 鏈接正確：依排序順序，第 i 筆的 previous_hash == 第 i-1 筆的 integrity_hash
    //     （這正是 now() 排序歧義會破壞、clock_timestamp 修復的不變量）
    for i in 1..rows.len() {
        let prev_ih: Option<String> = rows[i - 1].get("integrity_hash");
        let cur_prev: Option<String> = rows[i].get("previous_hash");
        assert!(
            prev_ih.is_some() && cur_prev == prev_ih,
            "第 {i} 筆的 previous_hash 應指向第 {} 筆的 integrity_hash（鏈接斷裂代表排序歧義 bug 未修）",
            i - 1
        );
    }
}

// ============================================================
// Test 3: HMAC chain 斷鏈被 verify_chain_range 偵測
// ============================================================

#[tokio::test]
#[serial]
async fn hmac_chain_broken_detected_by_verify() {
    let app = TestApp::spawn().await;

    let unique_prefix = format!("R26_TEST_BROKEN_{}", uuid::Uuid::new_v4().simple());
    let actor = system_actor();
    let from = Utc::now() - chrono::Duration::seconds(5);

    // Phase 1: 寫 3 筆形成 chain
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    let mut ids: Vec<uuid::Uuid> = Vec::with_capacity(3);
    for i in 0..3 {
        let event = format!("{}_{}", unique_prefix, i);
        let display = format!("chain test {}", i);
        let entry = make_entry("TEST", &event, &display);
        let id = AuditService::log_activity_tx(&mut tx, &actor, entry)
            .await
            .expect("log_activity_tx");
        ids.push(id);
    }
    tx.commit().await.expect("commit");

    // Phase 2: 篡改中間那筆的 after_data（導致重算 HMAC ≠ 儲存的 integrity_hash）
    //
    // 需先 DISABLE `trg_user_activity_logs_immutable` trigger 才能 UPDATE。
    // 該 trigger 是 GLP §11.10 immutability 保護（RAISE EXCEPTION on any
    // payload modification）。測試模擬的是「攻擊者取得 superuser 後繞過
    // trigger 直接改 DB」的威脅模型，正是 verify_chain_range 該偵測的場景。
    sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&app.db_pool)
        .await
        .expect("disable immutability trigger for tamper simulation");

    sqlx::query("UPDATE user_activity_logs SET after_data = $1 WHERE id = $2")
        .bind(json!({ "tampered": true }))
        .bind(ids[1])
        .execute(&app.db_pool)
        .await
        .expect("tamper row");

    sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&app.db_pool)
        .await
        .expect("re-enable immutability trigger");

    // Phase 3: 驗證 chain — 應偵測到至少 1 個 broken_link
    let to = Utc::now() + chrono::Duration::seconds(5);
    let report: ChainVerificationReport = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");

    assert!(
        !report.broken_links.is_empty(),
        "篡改 row 後應偵測到 broken_links（實際得到 {} 筆）",
        report.broken_links.len()
    );

    // 篡改的 row 必在 broken_links 中
    let tampered_in_report = report.broken_links.iter().any(|b| b.id == ids[1]);
    assert!(
        tampered_in_report,
        "broken_links 應含被篡改的 id={}",
        ids[1]
    );

    // 清理（避免影響後續執行的其他測試）
    sqlx::query("DELETE FROM user_activity_logs WHERE event_type LIKE $1")
        .bind(format!("{}%", unique_prefix))
        .execute(&app.db_pool)
        .await
        .ok();
}

// ============================================================
// Test 3b (migration 097 回歸): audit_chain_known_breaks 白名單分流
//   已登記的歷史斷鏈 → acknowledged（不計入觸發告警的 broken_links）；
//   未登記的真斷鏈 → 仍在 broken_links。
// ============================================================

#[tokio::test]
#[serial]
async fn known_break_acknowledged_real_break_still_flagged() {
    let app = TestApp::spawn().await;

    let unique_prefix = format!("R26_TEST_KNOWN_{}", uuid::Uuid::new_v4().simple());
    let actor = system_actor();
    let from = Utc::now() - chrono::Duration::seconds(5);

    // 寫 2 筆
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    let mut ids: Vec<uuid::Uuid> = Vec::with_capacity(2);
    for i in 0..2 {
        let event = format!("{}_{}", unique_prefix, i);
        let entry = make_entry("TEST", &event, "known break test");
        ids.push(
            AuditService::log_activity_tx(&mut tx, &actor, entry)
                .await
                .expect("log_activity_tx"),
        );
    }
    tx.commit().await.expect("commit");

    // 篡改兩筆（繞過 immutable trigger，模擬 superuser 直改 DB）
    sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&app.db_pool)
        .await
        .expect("disable trigger");
    for id in &ids {
        sqlx::query("UPDATE user_activity_logs SET after_data = $1 WHERE id = $2")
            .bind(json!({ "tampered": true }))
            .bind(id)
            .execute(&app.db_pool)
            .await
            .expect("tamper");
    }
    sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&app.db_pool)
        .await
        .expect("enable trigger");

    // 只把 ids[0] 登記為「已知斷鏈」白名單
    sqlx::query(
        "INSERT INTO audit_chain_known_breaks (log_id, reason, recorded_by) \
         VALUES ($1, 'r26 test known break', 'test') ON CONFLICT (log_id) DO NOTHING",
    )
    .bind(ids[0])
    .execute(&app.db_pool)
    .await
    .expect("insert known break");

    let to = Utc::now() + chrono::Duration::seconds(5);
    let report = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");

    // ids[0] 已登記 → 不在 broken_links；ids[1] 未登記 → 仍在 broken_links
    assert!(
        !report.broken_links.iter().any(|b| b.id == ids[0]),
        "已登記白名單的 id={} 不應出現在 broken_links",
        ids[0]
    );
    assert!(
        report.broken_links.iter().any(|b| b.id == ids[1]),
        "未登記的篡改 id={} 應仍在 broken_links（白名單不得掩蓋真斷鏈）",
        ids[1]
    );
    assert!(
        report.acknowledged_breaks >= 1,
        "acknowledged_breaks 應 >= 1（含白名單 ids[0]），實得 {}",
        report.acknowledged_breaks
    );

    // 清理
    sqlx::query("DELETE FROM audit_chain_known_breaks WHERE log_id = $1")
        .bind(ids[0])
        .execute(&app.db_pool)
        .await
        .ok();
    sqlx::query("DELETE FROM user_activity_logs WHERE event_type LIKE $1")
        .bind(format!("{}%", unique_prefix))
        .execute(&app.db_pool)
        .await
        .ok();
}

// ============================================================
// Test 3c (migration 028): 白名單綁定重算封印
//   登記並綁定之後內容又被改 → 重算封印變了 → 必須轉為真正斷鏈，不能被白名單吞掉。
//   只靠 log_id 放行（未綁定）的列，維持舊行為但單獨計數。
// ============================================================

/// 繞過 immutable trigger 改寫某筆審計列（模擬取得資料庫寫入權的攻擊者）。
///
/// 關閉 trigger、改動、重開 trigger 放在**同一個交易**：改動失敗時整段回滾，
/// trigger 不會停在關閉狀態而影響後面的測試（CodeRabbit #278）。
/// `sql` 以 `$1` 取列 id；有 `extra` 時以 `$2` 取一個 jsonb 值。
async fn update_bypassing_immutable_trigger(
    pool: &sqlx::PgPool,
    sql: &'static str,
    id: uuid::Uuid,
    extra: Option<serde_json::Value>,
) {
    let mut tx = pool.begin().await.expect("begin tx");
    sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("disable trigger");
    let mut q = sqlx::query(sql).bind(id);
    if let Some(v) = extra {
        q = q.bind(v);
    }
    q.execute(&mut *tx).await.expect("mutate row");
    sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
        .execute(&mut *tx)
        .await
        .expect("enable trigger");
    tx.commit().await.expect("commit tamper tx");
}

/// 改寫某筆審計的 after_data。
async fn tamper_after_data(pool: &sqlx::PgPool, id: uuid::Uuid, marker: &str) {
    update_bypassing_immutable_trigger(
        pool,
        "UPDATE user_activity_logs SET after_data = $2 WHERE id = $1",
        id,
        Some(json!({ "tampered": marker })),
    )
    .await;
}

async fn write_two_audit_rows(app: &TestApp, prefix: &str) -> Vec<uuid::Uuid> {
    let actor = system_actor();
    let mut tx = app.db_pool.begin().await.expect("begin tx");
    let mut ids = Vec::with_capacity(2);
    for i in 0..2 {
        let event = format!("{}_{}", prefix, i);
        let entry = make_entry("TEST", &event, "bound known break test");
        ids.push(
            AuditService::log_activity_tx(&mut tx, &actor, entry)
                .await
                .expect("log_activity_tx"),
        );
    }
    tx.commit().await.expect("commit");
    ids
}

async fn cleanup_known_break_rows(app: &TestApp, id: uuid::Uuid, prefix: &str) {
    sqlx::query("DELETE FROM audit_chain_known_breaks WHERE log_id = $1")
        .bind(id)
        .execute(&app.db_pool)
        .await
        .ok();
    sqlx::query("DELETE FROM user_activity_logs WHERE event_type LIKE $1")
        .bind(format!("{}%", prefix))
        .execute(&app.db_pool)
        .await
        .ok();
}

#[tokio::test]
#[serial]
async fn bound_known_break_tampered_again_is_flagged() {
    let app = TestApp::spawn().await;
    let prefix = format!("R26_TEST_BOUND_{}", uuid::Uuid::new_v4().simple());
    let from = Utc::now() - chrono::Duration::seconds(5);
    let ids = write_two_audit_rows(&app, &prefix).await;

    // 第一次竄改，並登記為已知斷鏈（模擬歷史斷鏈）。
    tamper_after_data(&app.db_pool, ids[0], "first").await;
    sqlx::query(
        "INSERT INTO audit_chain_known_breaks (log_id, reason, recorded_by) \
         VALUES ($1, 'r26 bound test', 'test') ON CONFLICT (log_id) DO NOTHING",
    )
    .bind(ids[0])
    .execute(&app.db_pool)
    .await
    .expect("insert known break");

    // 綁定：把當下重算出的封印記下來。
    let bind = AuditService::bind_known_breaks(&app.db_pool, false)
        .await
        .expect("bind_known_breaks");
    assert!(
        bind.bound.contains(&ids[0]),
        "白名單的 id={} 應被綁定，實得 bound={:?}",
        ids[0],
        bind.bound
    );

    // 綁定後內容未變 → 仍為 acknowledged、不在 broken_links。
    let to = Utc::now() + chrono::Duration::seconds(5);
    let report = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");
    assert!(
        !report.broken_links.iter().any(|b| b.id == ids[0]),
        "綁定後內容未再改動，id={} 不應出現在 broken_links",
        ids[0]
    );

    // 登記並綁定之後又被改動 → 必須轉為真正斷鏈。
    tamper_after_data(&app.db_pool, ids[0], "second").await;
    let to = Utc::now() + chrono::Duration::seconds(5);
    let report = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");
    assert!(
        report.broken_links.iter().any(|b| b.id == ids[0]),
        "已綁定的白名單列在登記後再次被竄改，必須出現在 broken_links（白名單不得掩蓋）"
    );

    cleanup_known_break_rows(&app, ids[0], &prefix).await;
}

#[tokio::test]
#[serial]
async fn bind_known_breaks_dry_run_writes_nothing_and_apply_is_idempotent() {
    let app = TestApp::spawn().await;
    let prefix = format!("R26_TEST_BINDDRY_{}", uuid::Uuid::new_v4().simple());
    let ids = write_two_audit_rows(&app, &prefix).await;

    tamper_after_data(&app.db_pool, ids[0], "first").await;
    sqlx::query(
        "INSERT INTO audit_chain_known_breaks (log_id, reason, recorded_by) \
         VALUES ($1, 'r26 bind dry-run test', 'test') ON CONFLICT (log_id) DO NOTHING",
    )
    .bind(ids[0])
    .execute(&app.db_pool)
    .await
    .expect("insert known break");

    let bound_of = |pool: sqlx::PgPool, id: uuid::Uuid| async move {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT bound_expected_hash FROM audit_chain_known_breaks WHERE log_id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("read bound hash")
    };

    // dry-run：回報「將會綁定」但不寫入。
    let dry = AuditService::bind_known_breaks(&app.db_pool, true)
        .await
        .expect("dry-run");
    assert!(
        dry.bound.contains(&ids[0]),
        "dry-run 應回報將綁定 id={}",
        ids[0]
    );
    assert_eq!(
        bound_of(app.db_pool.clone(), ids[0]).await,
        None,
        "dry-run 不得寫入"
    );

    // apply：寫入；再跑一次不得覆寫已綁定的值。
    AuditService::bind_known_breaks(&app.db_pool, false)
        .await
        .expect("apply");
    let first = bound_of(app.db_pool.clone(), ids[0]).await;
    assert!(first.is_some(), "apply 後應已綁定");
    let again = AuditService::bind_known_breaks(&app.db_pool, false)
        .await
        .expect("apply again");
    assert!(
        !again.bound.contains(&ids[0]) && again.already_bound >= 1,
        "第二次執行應略過已綁定列"
    );
    assert_eq!(
        bound_of(app.db_pool.clone(), ids[0]).await,
        first,
        "已綁定的值不得被覆寫"
    );

    cleanup_known_break_rows(&app, ids[0], &prefix).await;
}

/// CodeRabbit（#278）：`hmac_version = NULL` 的歷史列，若 canonical 與 legacy 兩種編碼都對不上，
/// 驗鏈曾回傳 legacy 重算值；綁定它之後，legacy 不涵蓋的 `changed_fields` 再被改，重算值不變、
/// 驗鏈看不出來。兩種都對不上時必須回傳 canonical。
#[tokio::test]
#[serial]
async fn bound_null_version_break_detects_change_outside_legacy_coverage() {
    let app = TestApp::spawn().await;
    let prefix = format!("R26_TEST_NULLVER_{}", uuid::Uuid::new_v4().simple());
    let from = Utc::now() - chrono::Duration::seconds(5);
    let ids = write_two_audit_rows(&app, &prefix).await;

    // 歷史列：版本欄為 NULL，且內容被改成兩種編碼都對不上。
    update_bypassing_immutable_trigger(
        &app.db_pool,
        "UPDATE user_activity_logs SET hmac_version = NULL, after_data = $2 WHERE id = $1",
        ids[0],
        Some(json!({ "tampered": "null-version" })),
    )
    .await;
    sqlx::query(
        "INSERT INTO audit_chain_known_breaks (log_id, reason, recorded_by) \
         VALUES ($1, 'r26 null-version test', 'test') ON CONFLICT (log_id) DO NOTHING",
    )
    .bind(ids[0])
    .execute(&app.db_pool)
    .await
    .expect("insert known break");

    let bind = AuditService::bind_known_breaks(&app.db_pool, false)
        .await
        .expect("bind_known_breaks");
    assert!(
        bind.bound.contains(&ids[0]),
        "應綁定 id={}，實得 bound={:?}",
        ids[0],
        bind.bound
    );

    // 綁定後內容未變 → 不在 broken_links。
    let to = Utc::now() + chrono::Duration::seconds(5);
    let report = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");
    assert!(
        !report.broken_links.iter().any(|b| b.id == ids[0]),
        "綁定後內容未再改動，不應出現在 broken_links"
    );

    // 只改 canonical 涵蓋、legacy 不涵蓋的欄位 → 必須被看出來。
    update_bypassing_immutable_trigger(
        &app.db_pool,
        "UPDATE user_activity_logs SET changed_fields = ARRAY['tampered_field']::text[] WHERE id = $1",
        ids[0],
        None,
    )
    .await;
    let to = Utc::now() + chrono::Duration::seconds(5);
    let report = AuditService::verify_chain_range(&app.db_pool, from, to)
        .await
        .expect("verify_chain_range");
    assert!(
        report.broken_links.iter().any(|b| b.id == ids[0]),
        "綁定後 changed_fields 被改，必須出現在 broken_links"
    );

    cleanup_known_break_rows(&app, ids[0], &prefix).await;
}

/// CodeRabbit（#278）：本來就沒有 integrity_hash 的白名單列，驗鏈給的 expected_hash 是固定的
/// 診斷字串，不隨內容改變；綁它會回報「已綁定」卻沒有任何內容保護。工具必須拒絕綁定並明列。
#[tokio::test]
#[serial]
async fn bind_known_breaks_refuses_rows_without_integrity_hash() {
    let app = TestApp::spawn().await;
    let prefix = format!("R26_TEST_NOHASH_{}", uuid::Uuid::new_v4().simple());
    let ids = write_two_audit_rows(&app, &prefix).await;

    // 模擬「無金鑰寫入」：非 SECURITY 列的 integrity_hash 為 NULL。
    update_bypassing_immutable_trigger(
        &app.db_pool,
        "UPDATE user_activity_logs SET integrity_hash = NULL WHERE id = $1",
        ids[0],
        None,
    )
    .await;
    sqlx::query(
        "INSERT INTO audit_chain_known_breaks (log_id, reason, recorded_by) \
         VALUES ($1, 'r26 no-hash test', 'test') ON CONFLICT (log_id) DO NOTHING",
    )
    .bind(ids[0])
    .execute(&app.db_pool)
    .await
    .expect("insert known break");

    let report = AuditService::bind_known_breaks(&app.db_pool, false)
        .await
        .expect("bind_known_breaks");
    assert!(
        report.unbindable.contains(&ids[0]),
        "沒有 integrity_hash 的白名單列應列為無法綁定，實得 unbindable={:?}",
        report.unbindable
    );
    assert!(
        !report.bound.contains(&ids[0]),
        "沒有 integrity_hash 的列不得被綁定（綁固定診斷字串等於沒有保護）"
    );
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT bound_expected_hash FROM audit_chain_known_breaks WHERE log_id = $1",
    )
    .bind(ids[0])
    .fetch_one(&app.db_pool)
    .await
    .expect("read bound hash");
    assert_eq!(
        stored, None,
        "拒絕綁定的列 bound_expected_hash 必須維持 NULL"
    );

    cleanup_known_break_rows(&app, ids[0], &prefix).await;
}

// ============================================================
// Test 4: 3 並發 log_activity_tx 無 chain race
// ============================================================

#[tokio::test]
async fn concurrent_audit_writes_no_chain_race() {
    let app = TestApp::spawn().await;

    let unique_prefix = format!("R26_TEST_CONCURRENT_{}", uuid::Uuid::new_v4().simple());
    let pool = app.db_pool.clone();

    // Spawn 10 並發 task 各自開獨立 tx 寫一筆 audit（R28-2 從原 3 升級）。
    // pool max_connections=15 (R28-2 升級) → 10 並發 + 5 預留 conn 給 spawn
    // 內部開銷；advisory lock 序列化所有 audit writes，無 chain race。
    const CONCURRENT: usize = 10;
    let mut handles = Vec::with_capacity(CONCURRENT);
    for i in 0..CONCURRENT {
        let pool_c = pool.clone();
        let event = format!("{}_{}", unique_prefix, i);
        let display = format!("concurrent test {}", i);
        let handle = tokio::spawn(async move {
            let actor = system_actor();
            let mut tx = pool_c.begin().await.expect("begin tx");
            let entry = ActivityLogEntry {
                event_category: "TEST",
                event_type: &event,
                entity: Some(AuditEntity::new(
                    "test_entity",
                    uuid::Uuid::new_v4(),
                    &display,
                )),
                data_diff: None,
                request_context: None,
            };
            let id = AuditService::log_activity_tx(&mut tx, &actor, entry)
                .await
                .expect("log_activity_tx in spawn");
            tx.commit().await.expect("commit in spawn");
            id
        });
        handles.push(handle);
    }

    // 以 10 秒 timeout 包裹，避免 CI 環境若有 race 或 deadlock 時無限等。
    let join_all = async {
        let mut ids = Vec::with_capacity(CONCURRENT);
        for handle in handles {
            let id = handle.await.expect("task join");
            ids.push(id);
        }
        ids
    };
    // 10 並發 + advisory lock 序列化 + 每 audit ~100ms ≈ 1s + 緩衝；20s timeout 寬鬆
    let written_ids = tokio::time::timeout(Duration::from_secs(20), join_all)
        .await
        .expect("10 並發任務應於 20 秒內完成（advisory lock 序列化 + 每 audit ~100ms）");
    assert_eq!(
        written_ids.len(),
        CONCURRENT,
        "{CONCURRENT} 並發任務全部成功"
    );

    // 驗證 N 筆都已持久化
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM user_activity_logs WHERE event_type LIKE $1")
            .bind(format!("{}%", unique_prefix))
            .fetch_one(&pool)
            .await
            .expect("count concurrent rows");
    assert_eq!(
        count.0, CONCURRENT as i64,
        "{CONCURRENT} 筆 audit row 全部持久化"
    );

    // 驗證每筆都有 integrity_hash（未因併發而漏算）
    let no_hash_count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM user_activity_logs \
         WHERE event_type LIKE $1 AND integrity_hash IS NULL",
    )
    .bind(format!("{}%", unique_prefix))
    .fetch_one(&pool)
    .await
    .expect("count rows without hash");
    assert_eq!(
        no_hash_count.0, 0,
        "advisory lock + init_hmac_key 起效時所有 row 應有 integrity_hash"
    );
}
