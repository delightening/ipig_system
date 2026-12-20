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
//! - (f) 臨時 ALTER TABLE 新增欄位（text 與 jsonb 各一）後改它被擋
//!   （fail-closed，新欄位自動受保護，jsonb 的 SQL NULL ↔ JSON `null` 也含在內）。
//!
//! `to_jsonb(整列)` 會壓掉的兩類差異——029 改成逐欄以原始型別比較之後，兩類都由
//! 同一個機制擋下：
//! - (g1/g2) jsonb 欄位的 SQL NULL ↔ JSON `null` 互換，兩個方向
//!   （CodeRabbit PRRT_kwDOUAo7ss7FrPlR，Major），各涵蓋 `actor_roles` /
//!   `before_data` / `after_data` 三欄。整列 `to_jsonb(OLD)` 把這兩種狀態壓成同一個
//!   JSON null（本檔實測：`to_jsonb(ROW(NULL::jsonb)) -> 'f1'` 與
//!   `to_jsonb(ROW('null'::jsonb)) -> 'f1'` `IS NOT DISTINCT FROM`）；而 HMAC encoder
//!   對兩者編碼不同（`services/audit.rs::canonical_bytes`：`None` → 空字串、
//!   `Some(Value::Null)` → `"null"`），放行等於讓驗鏈輸入被改。
//! - (i1/i2) `changed_fields`（`text[]`）只改陣列下界，兩個方向
//!   （CodeRabbit 第二輪 Major）。`ARRAY['x']::text[]` 與 `'[0:0]={x}'::text[]` 在 SQL
//!   上是不同的值，`to_jsonb` 後都是 `["x"]`（本檔實測 `to_jsonb(ROW(...)) -> 'f1'`
//!   兩者 `IS NOT DISTINCT FROM`）。後果不抽象：SQLx 0.9.1 解碼 `Vec<String>` 拒絕
//!   下界 ≠ 1（`models/audit.rs` 的 `changed_fields: Option<Vec<String>>`），被改過的列
//!   在活動列表與驗鏈載入時整列讀取失敗。
//!
//! 分區路徑：
//! - (j) 直接對分區（而非 parent）下 UPDATE 行為一致。029 的欄位清單取自 `TG_RELID`，
//!   而 row trigger 由 parent 複製到各分區後 `TG_RELID` 是**分區**的 OID。
//!
//! ## 為什麼沒有「jsonb 欄位清單守衛」
//!
//! 上一輪的 `jsonb_columns_are_all_covered_by_sql_level_checks` 守的是 029 第 1b 步那份
//! 逐欄明列的 jsonb 清單。029 改成從 `pg_attribute` 取實際欄位、逐欄以原始型別比較之後
//! 那份清單不存在了，守衛也就沒有守的對象。取代它的是 (f)：新增的 jsonb 欄位（連同
//! SQL NULL ↔ JSON `null` 互換）當場就被擋，直接證明「新欄位自動受保護」。
//!
//! ## 測試隔離
//!
//! 全部 `#[serial]`：(f) 會對共用的 `user_activity_logs` 做 ALTER TABLE。
//! 本檔不使用 `with_audit_immutable_trigger_disabled`，也不切換任何 trigger——
//! 被測對象就是 trigger 本身，必須保持啟用。
//! 稽核表禁止 DELETE，測試列無法清理；皆為唯一 `event_type`、封印欄為 NULL 的測試列
//! （與 `audit_chain_no_truncate.rs` 的 `seed_activity_log` 同性質）。
//!
//! 唯一的例外是 (i1/i2)：它在交易內造列、驗完就 rollback。下界為 0 的列若留在庫裡，
//! 之後任何讀 `changed_fields` 的測試都會死在 SQLx 的
//! `encountered an array with a lower bound of 0`——本檔第一版就這樣弄垮了
//! `api_audit_chain_lock::verify_active_acquires_runs_and_releases_lock`。
//! 那次失敗順便證明了這個破口在產品端的後果不是理論。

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

/// `user_activity_logs` 在 029 當下的全部三個 jsonb 欄位。
///
/// 這份清單只是取樣，不是涵蓋性保證：涵蓋性由 (f) 證明（新增的 jsonb 欄位一樣被擋），
/// 所以日後新增 jsonb 欄位時這裡不補也不會留下破口。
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

/// 一個「只改 `changed_fields` 陣列下界、元素內容不變」的情境。每個方向一組靜態 SQL。
struct ArrayLowerBoundSwap {
    /// 讓 `event_type` 唯一的標籤，同時標示方向。
    tag: &'static str,
    /// INSERT 時就指定下界（trigger 只掛 BEFORE UPDATE，INSERT 不受擋）。
    insert: &'static str,
    /// 只把下界換成另一個值的 UPDATE。
    update: &'static str,
    /// INSERT 之後的 `array_lower(changed_fields, 1)`。
    lower_before: i32,
}

/// 兩個方向：下界 1 → 0 與 0 → 1。
const CHANGED_FIELDS_LOWER_BOUND_SWAPS: [ArrayLowerBoundSwap; 2] = [
    ArrayLowerBoundSwap {
        tag: "LBFWD",
        insert: "INSERT INTO user_activity_logs \
                 (id, event_category, event_type, changed_fields) \
                 VALUES ($1, 'security', $2, ARRAY['x']::text[])",
        update: "UPDATE user_activity_logs SET changed_fields = '[0:0]={x}'::text[] WHERE id = $1",
        lower_before: 1,
    },
    ArrayLowerBoundSwap {
        tag: "LBREV",
        insert: "INSERT INTO user_activity_logs \
                 (id, event_category, event_type, changed_fields) \
                 VALUES ($1, 'security', $2, '[0:0]={x}'::text[])",
        update: "UPDATE user_activity_logs SET changed_fields = ARRAY['x']::text[] WHERE id = $1",
        lower_before: 0,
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

/// 造一筆稽核列，欄位初值由呼叫端給的 INSERT 決定（綁定順序固定為 id、event_type）。
///
/// trigger 只掛 BEFORE UPDATE，所以「UPDATE 擋得住的初始狀態」只能在 INSERT 時造出來。
async fn seed_row_with(pool: &PgPool, insert_sql: &'static str, tag: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(insert_sql)
        .bind(id)
        .bind(format!("SEAL_COLS_{tag}_{}", id.simple()))
        .execute(pool)
        .await
        .expect("seed activity log with explicit initial column value");
    id
}

/// `array_lower(changed_fields, 1)`：下界本身就是被測的觀測值。
///
/// 刻意不直接讀 `changed_fields`——SQLx 解碼 `Vec<String>` 會因為下界 ≠ 1 失敗，
/// 那正是這個破口的後果，不該拿它當讀取手段。
const LOWER_BOUND_SQL: &str =
    "SELECT array_lower(changed_fields, 1) FROM user_activity_logs WHERE id = $1";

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

/// (f) fail-closed：臨時 ALTER TABLE 新增欄位後，改它應被擋（逐欄列舉寫法在此會放行）。
///
/// 新增兩欄：`text` 一欄證明一般欄位自動納入；`jsonb` 一欄證明連 `to_jsonb` 壓得掉的
/// 「SQL NULL → JSON `null`」互換也自動納入——這正是上一輪那份逐欄 jsonb 清單守不住、
/// 而這一輪改成逐欄原始型別比較之後不必再維護清單的理由。
/// 開頭與結尾都 `DROP COLUMN IF EXISTS`，上一次中途 panic 殘留的欄位不會影響下一次。
#[tokio::test]
#[serial]
async fn newly_added_column_is_protected() {
    const DROP_PROBES: &str = "ALTER TABLE user_activity_logs \
         DROP COLUMN IF EXISTS seal_probe_col, DROP COLUMN IF EXISTS seal_probe_jsonb";

    let pool = setup_pool().await;
    sqlx::query(DROP_PROBES)
        .execute(&pool)
        .await
        .expect("pre-clean probe columns");
    sqlx::query(
        "ALTER TABLE user_activity_logs \
         ADD COLUMN seal_probe_col text, ADD COLUMN seal_probe_jsonb jsonb",
    )
    .execute(&pool)
    .await
    .expect("add probe columns");

    let id = seed_unsealed_row(&pool, "PROBE").await;
    let text_result =
        sqlx::query("UPDATE user_activity_logs SET seal_probe_col = 'x' WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await;
    let jsonb_result =
        sqlx::query("UPDATE user_activity_logs SET seal_probe_jsonb = 'null'::jsonb WHERE id = $1")
            .bind(id)
            .execute(&pool)
            .await;

    // 無論斷言結果如何，先還原 schema，再判定
    sqlx::query(DROP_PROBES)
        .execute(&pool)
        .await
        .expect("drop probe columns");

    let err = text_result.expect_err("新增 text 欄位後改它應被擋（fail-closed）");
    assert_blocked(&err, &["seal_probe_col"], "改新增的 text 欄位");
    let err = jsonb_result
        .expect_err("新增 jsonb 欄位後把它從 SQL NULL 改成 JSON null 應被擋（fail-closed）");
    assert_blocked(
        &err,
        &["seal_probe_jsonb"],
        "新增 jsonb 欄位 SQL NULL → 'null'::jsonb",
    );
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
        let id = seed_row_with(&pool, case.insert_json_null, "JNULLREV").await;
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

/// (i1/i2) `changed_fields`（`text[]`）只改陣列下界：兩個方向都必須被擋。
///
/// `to_jsonb` 不保留下界，所以整列比對看不出這一手；逐欄以 `text[]` 原始型別比較才看得出。
/// 被擋之後下界與元素內容都不得有任何變動。
#[tokio::test]
#[serial]
async fn changed_fields_array_lower_bound_change_is_blocked() {
    let pool = setup_pool().await;

    for case in CHANGED_FIELDS_LOWER_BOUND_SWAPS {
        // 整段在交易內跑、最後 rollback：下界為 0 的測試列**不可以留在庫裡**。
        // 稽核表禁止 DELETE，留下來就是永久的，而之後任何讀 changed_fields 的測試
        // 都會死在 SQLx 的 `encountered an array with a lower bound of 0`——
        // 本檔第一版就這樣弄垮了 `api_audit_chain_lock::verify_active_...`
        // （那正是這個破口在產品端的樣子，見檔頭）。
        let mut tx = pool.begin().await.expect("begin tx");
        let id = Uuid::new_v4();
        sqlx::query(case.insert)
            .bind(id)
            .bind(format!("SEAL_COLS_{}_{}", case.tag, id.simple()))
            .execute(&mut *tx)
            .await
            .expect("seed row with explicit changed_fields lower bound");

        let before: Option<i32> = sqlx::query_scalar(LOWER_BOUND_SQL)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .expect("read array_lower before");
        assert_eq!(
            before,
            Some(case.lower_before),
            "{}：INSERT 後的 changed_fields 下界應為 {}",
            case.tag,
            case.lower_before
        );

        // 被擋下的 UPDATE 會讓交易進入 aborted 狀態，之後連 SELECT 都不能跑；
        // 先立 savepoint，擋下來後退回去才能繼續驗「值沒被改動」。
        sqlx::query("SAVEPOINT before_tamper")
            .execute(&mut *tx)
            .await
            .expect("set savepoint");
        let err = sqlx::query(case.update)
            .bind(id)
            .execute(&mut *tx)
            .await
            .expect_err("只改 changed_fields 陣列下界應被擋");
        assert_blocked(&err, &["changed_fields"], case.tag);
        sqlx::query("ROLLBACK TO SAVEPOINT before_tamper")
            .execute(&mut *tx)
            .await
            .expect("rollback to savepoint");

        let after: Option<i32> = sqlx::query_scalar(LOWER_BOUND_SQL)
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .expect("read array_lower after");
        assert_eq!(
            after,
            Some(case.lower_before),
            "{}：被擋之後 changed_fields 下界不得有任何變動",
            case.tag
        );
        let elements: Option<String> = sqlx::query_scalar(
            "SELECT array_to_string(changed_fields, ',') FROM user_activity_logs WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await
        .expect("read changed_fields elements");
        assert_eq!(
            elements.as_deref(),
            Some("x"),
            "{}：元素內容本來就沒變，被擋之後也不得變",
            case.tag
        );

        tx.rollback().await.expect("rollback tx");
    }
}

/// (j) 直接對分區（而非 parent）下 UPDATE：行為必須與走 parent 時一致。
///
/// row trigger 由 parent 複製到各分區，觸發時 `TG_RELID` 是**分區**的 OID
/// （走 parent 的 UPDATE 也一樣）。029 的欄位清單取自 `TG_RELID`，所以這條路徑是
/// 「分區欄位與 parent 一致、函式在分區上行為正確」的直接驗證。
/// 分區名由 `tableoid` 查出而非寫死：分區集合每季由 `PartitionMaintenanceJob` 增加。
#[tokio::test]
#[serial]
async fn partition_level_update_is_checked_the_same_way() {
    let pool = setup_pool().await;
    let id = seed_unsealed_row(&pool, "PARTITION").await;

    let partition: String =
        sqlx::query_scalar("SELECT tableoid::regclass::text FROM user_activity_logs WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .expect("resolve the partition holding the seeded row");
    assert_ne!(
        partition, "user_activity_logs",
        "tableoid 應指向分區而非 parent，實際：{partition}"
    );

    let tamper_sql = format!(
        "UPDATE {partition} SET after_data = '{{\"tampered\": true}}'::jsonb WHERE id = $1"
    );
    let err = sqlx::query(sqlx::AssertSqlSafe(tamper_sql))
        .bind(id)
        .execute(&pool)
        .await
        .expect_err("直接對分區改 after_data 應被擋");
    assert_blocked(
        &err,
        &["after_data"],
        &format!("分區 {partition} 改 after_data"),
    );

    // 合法流程走分區同樣要放行：封印欄 NULL → 值一次。
    let seal_sql =
        format!("UPDATE {partition} SET integrity_hash = 'seal-test-hash' WHERE id = $1");
    sqlx::query(sqlx::AssertSqlSafe(seal_sql))
        .bind(id)
        .execute(&pool)
        .await
        .expect("直接對分區做封印欄 NULL -> 值 應成功");
    assert_eq!(
        read_sealed(&pool, id).await,
        (Some("seal-test-hash".to_string()), None, None, None),
        "分區路徑的封印寫入結果應與走 parent 時相同"
    );
}
