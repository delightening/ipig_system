//! P0-1 回歸測試：`user_activity_logs` immutable trigger 對 HMAC 封印欄與其餘欄位的保護。
//!
//! ## 對應 migration
//!
//! `backend/migrations/029_audit_trigger_seal_cols.sql`。測試庫由 `sqlx::migrate!` 套用到 029，
//! **測試內刻意不自己 CREATE 函式**——否則測的是測試自己建的函式，不是 migration。
//!
//! ## 驗證的不變量
//!
//! 封印欄（integrity_hash, previous_hash, hmac_version, extra_input）：
//! - (b) 由 NULL 設成有值一次成功（模擬合法寫入：INSERT 後同交易 UPDATE）；
//! - (a) 有值之後改成另一個值一律被擋；
//! - (c) 有值之後改回 NULL 一律被擋。
//!
//! 其餘欄位：
//! - (d) `impersonated_by_user_id`（原本漏列）被擋；
//! - (e) `after_data`（原本就有）仍被擋，既有行為不退化；
//! - (f) 臨時 ALTER TABLE 新增一欄後改它被擋（fail-closed，新欄位自動受保護）。
//!
//! jsonb 欄位的 SQL NULL ↔ JSON `null` 互換（CodeRabbit PRRT_kwDOUAo7ss7FrPlR，Major）：
//! - (g1) SQL NULL → `'null'::jsonb` 被擋；
//! - (g2) 反向 `'null'::jsonb` → SQL NULL 被擋；
//!   兩者各涵蓋 `actor_roles` / `before_data` / `after_data` 三欄。
//!   整列 `to_jsonb(OLD)` 會把這兩種狀態壓成同一個 JSON null（本檔實測：
//!   `to_jsonb(ROW(NULL::jsonb)) -> 'f1'` 與 `to_jsonb(ROW('null'::jsonb)) -> 'f1'`
//!   `IS NOT DISTINCT FROM`），所以單靠整列比對兩個方向都會放行；而 HMAC encoder
//!   對兩者編碼不同（`services/audit.rs::canonical_bytes`：`None` → 空字串、
//!   `Some(Value::Null)` → `"null"`），放行等於讓驗鏈輸入被改。
//! - (h) 守衛：`user_activity_logs` 的 jsonb 欄位集合必須與 029 第 1b 步明列的欄位一致。
//!
//! ## 測試隔離
//!
//! 全部 `#[serial]`：(f) 會對共用的 `user_activity_logs` 做 ALTER TABLE。
//! 本檔不使用 `with_audit_immutable_trigger_disabled`，也不切換任何 trigger——
//! 被測對象就是 trigger 本身，必須保持啟用。
//! 稽核表禁止 DELETE，測試列無法清理；皆為唯一 `event_type`、封印欄為 NULL 的測試列
//! （與 `audit_chain_no_truncate.rs` 的 `seed_activity_log` 同性質）。

use serial_test::serial;
use sqlx::PgPool;
use uuid::Uuid;

#[path = "common/test_db.rs"]
mod test_db;

/// 初始封印值：一次 UPDATE 同時設四欄，與 `compute_and_store_hmac_tx` 的合法流程相同。
const SEAL_ONCE_SQL: &str = "UPDATE user_activity_logs SET integrity_hash = 'seal-test-hash', \
     previous_hash = 'seal-test-prev', hmac_version = 2, extra_input = 'seal-test-extra' \
     WHERE id = $1";

/// (欄位名, 改成另一個值的 UPDATE, 改回 NULL 的 UPDATE)。每欄一條靜態 SQL，不拼接。
const SEAL_COLUMN_UPDATES: [(&str, &str, &str); 4] = [
    (
        "integrity_hash",
        "UPDATE user_activity_logs SET integrity_hash = 'seal-test-hash-CHANGED' WHERE id = $1",
        "UPDATE user_activity_logs SET integrity_hash = NULL WHERE id = $1",
    ),
    (
        "previous_hash",
        "UPDATE user_activity_logs SET previous_hash = 'seal-test-prev-CHANGED' WHERE id = $1",
        "UPDATE user_activity_logs SET previous_hash = NULL WHERE id = $1",
    ),
    (
        "hmac_version",
        "UPDATE user_activity_logs SET hmac_version = 3 WHERE id = $1",
        "UPDATE user_activity_logs SET hmac_version = NULL WHERE id = $1",
    ),
    (
        "extra_input",
        "UPDATE user_activity_logs SET extra_input = 'seal-test-extra-CHANGED' WHERE id = $1",
        "UPDATE user_activity_logs SET extra_input = NULL WHERE id = $1",
    ),
];

type SealedValues = (Option<String>, Option<String>, Option<i16>, Option<String>);

/// 一個 jsonb 欄位的 SQL NULL ↔ JSON `null` 互換情境。每欄四條靜態 SQL，不拼接。
///
/// 欄位數不多但每欄要四條 SQL，用具名欄位而非四元組，讓呼叫端看得出哪條是哪條。
struct JsonbNullSwap {
    col: &'static str,
    /// INSERT 時就把該欄填成 JSON `null`（trigger 只掛 BEFORE UPDATE，INSERT 不受擋）。
    insert_json_null: &'static str,
    /// SQL NULL → `'null'::jsonb`。
    set_json_null: &'static str,
    /// `'null'::jsonb` → SQL NULL。
    set_sql_null: &'static str,
    /// `jsonb_typeof(col)`：SQL NULL 回 `None`、JSON `null` 回 `Some("null")`，
    /// 正好把這兩種狀態分開（整列 to_jsonb 分不開的就是它們）。
    select_typeof: &'static str,
}

/// `user_activity_logs` 全部三個 jsonb 欄位；(h) 會對照 catalog 確認沒有遺漏。
const JSONB_NULL_SWAPS: [JsonbNullSwap; 3] = [
    JsonbNullSwap {
        col: "actor_roles",
        insert_json_null:
            "INSERT INTO user_activity_logs (id, event_category, event_type, actor_roles) \
             VALUES ($1, 'security', $2, 'null'::jsonb)",
        set_json_null: "UPDATE user_activity_logs SET actor_roles = 'null'::jsonb WHERE id = $1",
        set_sql_null: "UPDATE user_activity_logs SET actor_roles = NULL WHERE id = $1",
        select_typeof: "SELECT jsonb_typeof(actor_roles) FROM user_activity_logs WHERE id = $1",
    },
    JsonbNullSwap {
        col: "before_data",
        insert_json_null:
            "INSERT INTO user_activity_logs (id, event_category, event_type, before_data) \
             VALUES ($1, 'security', $2, 'null'::jsonb)",
        set_json_null: "UPDATE user_activity_logs SET before_data = 'null'::jsonb WHERE id = $1",
        set_sql_null: "UPDATE user_activity_logs SET before_data = NULL WHERE id = $1",
        select_typeof: "SELECT jsonb_typeof(before_data) FROM user_activity_logs WHERE id = $1",
    },
    JsonbNullSwap {
        col: "after_data",
        insert_json_null:
            "INSERT INTO user_activity_logs (id, event_category, event_type, after_data) \
             VALUES ($1, 'security', $2, 'null'::jsonb)",
        set_json_null: "UPDATE user_activity_logs SET after_data = 'null'::jsonb WHERE id = $1",
        set_sql_null: "UPDATE user_activity_logs SET after_data = NULL WHERE id = $1",
        select_typeof: "SELECT jsonb_typeof(after_data) FROM user_activity_logs WHERE id = $1",
    },
];

async fn setup_pool() -> PgPool {
    let pool = test_db::connect_disposable(5).await;
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("run migrations on test db");
    pool
}

/// 造一筆封印欄皆為 NULL 的稽核列（INSERT 當下的狀態）。`tag` 讓 event_type 唯一。
async fn seed_unsealed_row(pool: &PgPool, tag: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_activity_logs (id, event_category, event_type) \
         VALUES ($1, 'security', $2)",
    )
    .bind(id)
    .bind(format!("SEAL_COLS_{tag}_{}", id.simple()))
    .execute(pool)
    .await
    .expect("seed unsealed activity log");
    id
}

/// 造一筆指定 jsonb 欄位為 JSON `null`（而非 SQL NULL）的稽核列。
async fn seed_json_null_row(pool: &PgPool, insert_sql: &'static str, tag: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(insert_sql)
        .bind(id)
        .bind(format!("SEAL_COLS_{tag}_{}", id.simple()))
        .execute(pool)
        .await
        .expect("seed activity log with jsonb 'null'");
    id
}

/// `jsonb_typeof(col)`：SQL NULL → `None`、JSON `null` → `Some("null")`。
async fn jsonb_typeof_of(pool: &PgPool, select_sql: &'static str, id: Uuid) -> Option<String> {
    sqlx::query_scalar(select_sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("read jsonb_typeof of column")
}

async fn read_sealed(pool: &PgPool, id: Uuid) -> SealedValues {
    sqlx::query_as(
        "SELECT integrity_hash, previous_hash, hmac_version, extra_input \
         FROM user_activity_logs WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("read sealed columns")
}

fn sealed_once_values() -> SealedValues {
    (
        Some("seal-test-hash".to_string()),
        Some("seal-test-prev".to_string()),
        Some(2),
        Some("seal-test-extra".to_string()),
    )
}

/// 斷言 `err` 是 immutable trigger 丟出的 P0001，且訊息點名每一個 `expected_cols`。
fn assert_blocked(err: &sqlx::Error, expected_cols: &[&str], ctx: &str) {
    let Some(db_err) = err.as_database_error() else {
        panic!("{ctx}：應為資料庫錯誤，實際：{err}");
    };
    assert_eq!(
        db_err.code().as_deref(),
        Some("P0001"),
        "{ctx}：應為 trigger 擋下的 P0001，實際 code={:?} msg={}",
        db_err.code(),
        db_err.message()
    );
    let msg = db_err.message();
    assert!(
        msg.contains("user_activity_logs") && msg.contains("integrity enforcement"),
        "{ctx}：應由 user_activity_logs immutable trigger 擋下，實際訊息：{msg}"
    );
    for col in expected_cols {
        assert!(
            msg.contains(col),
            "{ctx}：錯誤訊息應列出被改的欄位 {col}，實際訊息：{msg}"
        );
    }
}

/// (b) 合法流程：INSERT 後（封印欄皆 NULL）同時設四欄成功；同值再 UPDATE 視為未改動，放行。
#[tokio::test]
#[serial]
async fn seal_cols_allow_null_to_value_once() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "ONCE").await;

    sqlx::query(SEAL_ONCE_SQL)
        .bind(id)
        .execute(&pool)
        .await
        .expect("NULL -> value 應成功（合法 HMAC 寫入流程）");
    assert_eq!(read_sealed(&pool, id).await, sealed_once_values());

    // 同值 UPDATE：OLD 已有值、NEW 相同 → 不算改動
    sqlx::query(SEAL_ONCE_SQL)
        .bind(id)
        .execute(&pool)
        .await
        .expect("封印後以相同值再 UPDATE 不應被擋");
    assert_eq!(read_sealed(&pool, id).await, sealed_once_values());
}

/// (b) 補充：只設其中一欄（模擬 backfill_hmac_version 只補 hmac_version）也成功，
/// 其餘封印欄仍為 NULL；之後該欄即封印。
#[tokio::test]
#[serial]
async fn seal_cols_allow_single_column_backfill_once() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "BACKFILL").await;

    sqlx::query("UPDATE user_activity_logs SET hmac_version = 2 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect("hmac_version NULL -> 2 應成功（backfill 流程）");
    assert_eq!(read_sealed(&pool, id).await, (None, None, Some(2), None));

    let err = sqlx::query("UPDATE user_activity_logs SET hmac_version = 3 WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .expect_err("補寫一次後再改 hmac_version 應被擋");
    assert_blocked(&err, &["hmac_version"], "backfill 後再改 hmac_version");
}

/// (a) 有值之後改成另一個值：四欄各自被擋，且值未被改動。
#[tokio::test]
#[serial]
async fn seal_cols_reject_changing_existing_value() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "CHANGE").await;
    sqlx::query(SEAL_ONCE_SQL)
        .bind(id)
        .execute(&pool)
        .await
        .expect("seal once");

    for (col, change_sql, _) in SEAL_COLUMN_UPDATES {
        let err = sqlx::query(change_sql)
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("封印欄有值後改成另一個值應被擋");
        assert_blocked(&err, &[col], &format!("改 {col}"));
        assert_eq!(
            read_sealed(&pool, id).await,
            sealed_once_values(),
            "被擋之後 {col} 不得有任何變動"
        );
    }
}

/// (c) 有值之後改回 NULL：四欄各自被擋，且值未被改動。
#[tokio::test]
#[serial]
async fn seal_cols_reject_reset_to_null() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "RESET").await;
    sqlx::query(SEAL_ONCE_SQL)
        .bind(id)
        .execute(&pool)
        .await
        .expect("seal once");

    for (col, _, null_sql) in SEAL_COLUMN_UPDATES {
        let err = sqlx::query(null_sql)
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("封印欄有值後改回 NULL 應被擋");
        assert_blocked(&err, &[col], &format!("{col} 改回 NULL"));
        assert_eq!(
            read_sealed(&pool, id).await,
            sealed_once_values(),
            "被擋之後 {col} 不得有任何變動"
        );
    }
}

/// (d) `impersonated_by_user_id` 原本漏列：現在任何改動都應被擋（含 NULL -> 有值）。
/// BEFORE trigger 先於 FK 檢查觸發，故用任意 UUID 即可，不需要真實使用者。
#[tokio::test]
#[serial]
async fn impersonated_by_user_id_change_is_blocked() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "IMPERSONATE").await;

    let err =
        sqlx::query("UPDATE user_activity_logs SET impersonated_by_user_id = $2 WHERE id = $1")
            .bind(id)
            .bind(Uuid::new_v4())
            .execute(&pool)
            .await
            .expect_err("改 impersonated_by_user_id 應被擋");
    assert_blocked(
        &err,
        &["impersonated_by_user_id"],
        "改 impersonated_by_user_id",
    );

    let still_null: Option<Uuid> =
        sqlx::query_scalar("SELECT impersonated_by_user_id FROM user_activity_logs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("read impersonated_by_user_id");
    assert_eq!(
        still_null, None,
        "被擋之後 impersonated_by_user_id 仍應為 NULL"
    );
}

/// (e) 既有行為不退化：改 `after_data` 仍被擋；同一句夾帶合法的封印欄 NULL -> 值，
/// 整句仍被擋（封印欄不得被寫入），訊息只點名真正被改的 after_data。
#[tokio::test]
#[serial]
async fn after_data_change_still_blocked() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "AFTERDATA").await;

    let err = sqlx::query(
        "UPDATE user_activity_logs SET after_data = '{\"tampered\": true}'::jsonb WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .expect_err("改 after_data 應被擋");
    assert_blocked(&err, &["after_data"], "改 after_data");

    // 封印欄 NULL -> 值本來合法，但同一句夾帶 after_data 改動 → 整句被擋
    let err = sqlx::query(
        "UPDATE user_activity_logs SET integrity_hash = 'seal-test-hash', \
         after_data = '{\"tampered\": true}'::jsonb WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .expect_err("夾帶 after_data 改動的封印應被整句擋下");
    assert_blocked(&err, &["after_data"], "封印夾帶 after_data");
    assert_eq!(
        read_sealed(&pool, id).await,
        (None, None, None, None),
        "整句被擋後封印欄不得被寫入"
    );
}

/// (f) fail-closed：臨時 ALTER TABLE 新增一欄後，改它應被擋（逐欄列舉寫法在此會放行）。
/// 開頭與結尾都 `DROP COLUMN IF EXISTS`，上一次中途 panic 殘留的欄位不會影響下一次。
#[tokio::test]
#[serial]
async fn newly_added_column_is_protected() {
    let pool = setup_pool().await;
    sqlx::query("ALTER TABLE user_activity_logs DROP COLUMN IF EXISTS seal_probe_col")
        .execute(&pool)
        .await
        .expect("pre-clean probe column");
    sqlx::query("ALTER TABLE user_activity_logs ADD COLUMN seal_probe_col text")
        .execute(&pool)
        .await
        .expect("add probe column");

    let id = seed_unsealed_row(&pool, "PROBE").await;
    let result = sqlx::query("UPDATE user_activity_logs SET seal_probe_col = 'x' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await;

    // 無論斷言結果如何，先還原 schema，再判定
    sqlx::query("ALTER TABLE user_activity_logs DROP COLUMN IF EXISTS seal_probe_col")
        .execute(&pool)
        .await
        .expect("drop probe column");

    let err = result.expect_err("新增欄位後改它應被擋（fail-closed）");
    assert_blocked(&err, &["seal_probe_col"], "改新增欄位");
}

/// (g1) jsonb 欄位 SQL NULL → JSON `null`：整列 to_jsonb 比對看不出（兩者都是 JSON null），
/// 必須由 SQL 層 `IS DISTINCT FROM` 擋下。
#[tokio::test]
#[serial]
async fn jsonb_sql_null_to_json_null_is_blocked() {
    let pool = setup_pool().await;

    for case in JSONB_NULL_SWAPS {
        let id = seed_unsealed_row(&pool, "JNULLFWD").await;
        assert_eq!(
            jsonb_typeof_of(&pool, case.select_typeof, id).await,
            None,
            "{} 起始應為 SQL NULL",
            case.col
        );

        let err = sqlx::query(case.set_json_null)
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("jsonb 欄位 SQL NULL → 'null'::jsonb 應被擋");
        assert_blocked(
            &err,
            &[case.col],
            &format!("{} SQL NULL → 'null'::jsonb", case.col),
        );
        assert_eq!(
            jsonb_typeof_of(&pool, case.select_typeof, id).await,
            None,
            "被擋之後 {} 仍應為 SQL NULL",
            case.col
        );
    }
}

/// (g2) 反向：jsonb 欄位 JSON `null` → SQL NULL 同樣必須被擋。
#[tokio::test]
#[serial]
async fn jsonb_json_null_to_sql_null_is_blocked() {
    let pool = setup_pool().await;

    for case in JSONB_NULL_SWAPS {
        let id = seed_json_null_row(&pool, case.insert_json_null, "JNULLREV").await;
        assert_eq!(
            jsonb_typeof_of(&pool, case.select_typeof, id).await,
            Some("null".to_string()),
            "{} 起始應為 JSON null（不是 SQL NULL）",
            case.col
        );

        let err = sqlx::query(case.set_sql_null)
            .bind(id)
            .execute(&pool)
            .await
            .expect_err("jsonb 欄位 'null'::jsonb → SQL NULL 應被擋");
        assert_blocked(
            &err,
            &[case.col],
            &format!("{} 'null'::jsonb → SQL NULL", case.col),
        );
        assert_eq!(
            jsonb_typeof_of(&pool, case.select_typeof, id).await,
            Some("null".to_string()),
            "被擋之後 {} 仍應為 JSON null",
            case.col
        );
    }
}

/// (h) 守衛：029 第 1b 步的 SQL 層檢查是逐欄明列的，日後 `ALTER TABLE` 新增 jsonb 欄位
/// 不會自動納入——整列 to_jsonb 比對對新 jsonb 欄位同樣分不出 SQL NULL 與 JSON `null`。
/// 這支測試拿 catalog 的實際 jsonb 欄位集合對照 [`JSONB_NULL_SWAPS`]，新增欄位時當場紅，
/// 提醒同時改 migration 與本檔，而不是靜默留下一個與原 bug 相同的破口。
#[tokio::test]
#[serial]
async fn jsonb_columns_are_all_covered_by_sql_level_checks() {
    let pool = setup_pool().await;

    let actual: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'user_activity_logs' \
           AND data_type = 'jsonb' ORDER BY column_name",
    )
    .fetch_all(&pool)
    .await
    .expect("list jsonb columns of user_activity_logs");

    let mut covered: Vec<String> = JSONB_NULL_SWAPS.iter().map(|c| c.col.to_string()).collect();
    covered.sort();

    assert_eq!(
        actual, covered,
        "user_activity_logs 的 jsonb 欄位集合與本檔涵蓋的欄位不一致。\
         新增 jsonb 欄位時，請同時在 029_audit_trigger_seal_cols.sql 的第 1b 步加上 \
         `OLD.<col> IS DISTINCT FROM NEW.<col>`，並把該欄加進 JSONB_NULL_SWAPS。"
    );
}
