//! 共用查詢（shared queries）：**≥2 處重複的 SQL 抽取點，不是資料層邊界**。
//!
//! ⚠️ 名字叫 `repositories` 容易讓人以為有一層可依賴的資料層抽象，實際沒有——
//! 本目錄只包了約 156 個查詢，而 `services/` 內另有約 **1,491 處 `sqlx` 呼叫**
//! （2026-08-11 實測），亦即**約九成的 SQL 不經過這裡**。service 直接寫 SQL 是本專案的常態，
//! 不是待修的違規；請勿因為「應該走 repository」而把既有查詢搬過來。
//!
//! 什麼時候該在這裡新增函式：同一段查詢在 **2 處以上**重複出現、且抽出來能讓呼叫端不必
//! 重複知道表名與欄位條件時。只被單一 service 用到的查詢留在該 service 內即可——
//! 搬過來只會讓介面變寬（多一個要維護的公開函式）而沒有換到任何抽象。
//!
//! **採用共用查詢時**的依賴方向：Services → Repositories → Models
//! （不是「所有 service 都必須經過這裡」——見上方定位說明）
//!
//! 相關背景：模組深度盤點 `docs/design/module-depth/PLAN.md`（R94-2 依使用者裁定採
//! 「保留目錄名、改 doc 寫清定位」，未改名為 `queries/`，以免動到 38 支檔的 import——
//! 2026-08-11 第五輪訂正，原記 39 誤含一筆日誌字串，口徑見 PLAN.md）。

pub mod ai;
pub(crate) mod animal;
pub mod equipment;

pub use ai::AiRepository;
pub mod accounting;
pub mod application_notice;
pub mod audit_log;
pub mod controlled_documents;
pub mod data_retention;
pub mod glp_compliance;
pub mod hr;
pub mod notification;
pub mod pen;
pub mod pen_alignment;
pub mod pending_owner;
pub mod product;
pub mod qa_plan;
pub mod role;
pub mod sacrifice_backfill;
pub mod sku;
pub mod user;
pub mod user_preference;
pub mod warehouse;

/// SQL 條件「動物在場」：狀態不是安樂死、猝死或已轉出。離場狀態清單只寫在這裡，
/// Rust 端的對應是 `AnimalStatus::is_terminal`（由下方測試鎖住兩邊一致）。
///
/// 展開成字串常值，供 `concat!` 組成靜態 SQL；參數是狀態欄位，例如 `"a.status"`。
/// 不含 `deleted_at IS NULL`，呼叫端要自行加上。
#[macro_export]
macro_rules! animal_on_site {
    ($status:literal) => {
        concat!(
            $status,
            " NOT IN ('euthanized', 'sudden_death', 'transferred')"
        )
    };
}

/// SQL 運算式「計畫書核准的豬數」：動物清單每列 `number` 的前導整數加總，沒填為 0。
///
/// 展開成字串常值，供 `concat!` 組成靜態 SQL；參數是計畫書內容欄位，例如 `"p.working_content"`。
#[macro_export]
macro_rules! approved_pig_count {
    ($content:literal) => {
        concat!(
            "CASE WHEN jsonb_typeof(",
            $content,
            "->'animals'->'animals') = 'array' THEN \
             COALESCE((SELECT SUM(NULLIF(substring(e->>'number' FROM '^\\d+'), '')::int) \
             FROM jsonb_array_elements(",
            $content,
            "->'animals'->'animals') e), 0)::bigint ELSE 0::bigint END"
        )
    };
}

/// 以台灣時間的日曆日（含起訖兩日）篩選 `timestamptz` 欄位，附加在既有的 `WHERE` 之後。
///
/// 裸日期直接跟 `timestamptz` 比時，PostgreSQL 會用 session 時區（實際上是 UTC）解讀成午夜，
/// 台灣凌晨 0 到 8 點的資料因此落到前一天；結束日用 `<=` 比也只會含到當天的第一瞬間。
pub fn push_taiwan_date_range(
    qb: &mut sqlx::QueryBuilder<sqlx::Postgres>,
    column: &'static str,
    date_from: Option<chrono::NaiveDate>,
    date_to: Option<chrono::NaiveDate>,
) {
    if let Some(from) = date_from {
        // SQL-SAFE: column 是 &'static str，由呼叫端寫死欄位名；日期走 push_bind
        qb.push(format!(" AND {column} >= ("));
        qb.push_bind(from);
        qb.push("::date::timestamp AT TIME ZONE 'Asia/Taipei')");
    }
    if let Some(to) = date_to {
        // SQL-SAFE: 同上，column 是 &'static str
        qb.push(format!(" AND {column} < (("));
        qb.push_bind(to);
        qb.push("::date + 1)::timestamp AT TIME ZONE 'Asia/Taipei')");
    }
}

#[cfg(test)]
mod tests {
    use crate::models::AnimalStatus;

    #[test]
    fn animal_on_site_matches_is_terminal() {
        let sql = animal_on_site!("status");
        for status in [
            AnimalStatus::Unassigned,
            AnimalStatus::InExperiment,
            AnimalStatus::Completed,
            AnimalStatus::Euthanized,
            AnimalStatus::SuddenDeath,
            AnimalStatus::Transferred,
        ] {
            let code = serde_json::to_value(status).expect("serialize status");
            let listed = sql.contains(&format!("'{}'", code.as_str().expect("string")));
            assert_eq!(listed, status.is_terminal(), "{status:?}");
        }
    }
}
