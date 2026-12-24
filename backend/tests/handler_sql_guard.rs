//! 守衛：`src/handlers/` 不得再新增直接寫 SQL 的地方。
//!
//! ## 這支測試防的事
//!
//! `CONTRIBUTING.md` §6.2 規定「Handler 只做 HTTP 解析 + 回應組裝，禁止在 handler 寫
//! SQL 或業務邏輯」，但這條一直只是文字。2026-12 盤點時 handler 裡有 62 處
//! `sqlx::query`，分布在 22 個檔。
//!
//! 一次全部下沉的風險太大，所以改用**只減不增**的作法：
//!
//! - 下面的 `BASELINE` 記錄每個還沒清乾淨的檔目前有幾處。
//! - 不在名單上的檔必須是 0 處。新寫的 handler 一開始就不能有 SQL。
//! - 名單上的檔不能超過記錄的數字。
//! - 數字降了也會紅燈，要求把 `BASELINE` 一起調低。這樣基準不會悄悄變鬆，
//!   之後有人把數字加回去時才擋得住。
//!
//! ## 判準
//!
//! 純文字掃描，不編譯、不連資料庫。逐行數下列字樣出現的次數：
//!
//! - `sqlx::query`（涵蓋 `query`／`query_as`／`query_scalar` 與對應的巨集）
//! - `QueryBuilder`
//!
//! 另外禁止 `use sqlx::{query, …}` 這類把查詢函式引進來的 import，否則不寫 `sqlx::`
//! 前綴就能繞過計數。型別的 import（`PgPool`、`FromRow` 等）不受影響。
//!
//! 註解行不算。`#[cfg(test)]` 之後的內容不算：測試可以直接用 SQL 準備資料。
//!
//! 和其他守衛同一個原則：除了掃真實目錄，也用合成輸入直接測判定函式。
//! 「目錄是乾淨的」與「判定壞掉」從外面看完全一樣。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// 還沒清乾淨的 handler 檔與目前的 SQL 處數。路徑相對於 `src/handlers/`。
///
/// **這個名單只能變短、數字只能變小。** 下沉某個檔之後請把它的數字調低，
/// 清到 0 就整行刪掉。
const BASELINE: &[(&str, usize)] = &[
    ("amendment.rs", 5),
    ("animal/animal_core.rs", 1),
    ("animal/care_record.rs", 1),
    ("animal/dashboard.rs", 1),
    ("animal/pdf_export.rs", 1),
    ("euthanasia.rs", 1),
    ("health.rs", 2),
    ("honeypot.rs", 1),
    ("hr/dashboard.rs", 2),
    ("hr/overtime.rs", 1),
    ("mcp.rs", 5),
    ("mcp_keys.rs", 5),
    ("messaging.rs", 2),
    ("protocol/ai_review.rs", 1),
    ("protocol/crud.rs", 5),
    ("protocol/pi_provision.rs", 1),
    ("signature/protocol_closure.rs", 1),
    ("system_settings.rs", 2),
    ("user.rs", 1),
    ("version.rs", 1),
];

const SQL_MARKERS: &[&str] = &["sqlx::query", "QueryBuilder"];
const FORBIDDEN_IMPORTS: &[&str] = &["query", "query_as", "query_scalar", "QueryBuilder"];

/// 一個檔案的掃描結果。
#[derive(Debug, Default, PartialEq, Eq)]
struct Scan {
    /// SQL 呼叫處數
    sql_sites: usize,
    /// 把查詢函式引進來的 `use sqlx::…` 行（原文）
    forbidden_imports: Vec<String>,
}

/// 掃描一份原始碼。只看 `#[cfg(test)]` 之前、且不是註解的行。
fn scan_source(source: &str) -> Scan {
    let mut scan = Scan::default();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#[cfg(test)]") {
            break;
        }
        if trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("use sqlx::") {
            if imports_query_fn(trimmed) {
                scan.forbidden_imports.push(trimmed.to_string());
            }
            continue;
        }
        scan.sql_sites += SQL_MARKERS
            .iter()
            .map(|marker| trimmed.matches(marker).count())
            .sum::<usize>();
    }
    scan
}

/// `use sqlx::…` 這一行有沒有引進查詢函式。以識別字為單位比對，
/// `PgQueryResult` 這種只是名字裡含 query 的型別不算。
fn imports_query_fn(use_line: &str) -> bool {
    use_line
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|ident| FORBIDDEN_IMPORTS.contains(&ident))
}

/// 拿掃描結果與基準比對，回傳所有問題（空 = 通過）。
fn problems(found: &BTreeMap<String, Scan>, baseline: &[(&str, usize)]) -> Vec<String> {
    let mut out = Vec::new();
    let allowed: BTreeMap<&str, usize> = baseline.iter().copied().collect();
    if allowed.len() != baseline.len() {
        out.push("BASELINE 有重複的檔名".to_string());
    }

    for (file, scan) in found {
        for import in &scan.forbidden_imports {
            out.push(format!(
                "{file}: 不得把查詢函式 import 進 handler（`{import}`）。SQL 請寫在 service"
            ));
        }
        match (allowed.get(file.as_str()), scan.sql_sites) {
            (None, 0) => {}
            (None, n) => out.push(format!(
                "{file}: 有 {n} 處直接寫 SQL。handler 只做 HTTP 解析與回應組裝，查詢請放進 service"
            )),
            (Some(&limit), n) if n > limit => out.push(format!(
                "{file}: SQL 由 {limit} 處增加到 {n} 處。新的查詢請放進 service，不要加在 handler"
            )),
            (Some(&limit), n) if n < limit => out.push(format!(
                "{file}: SQL 已由 {limit} 處降到 {n} 處。請把 BASELINE 裡的數字改成 {n}{}",
                if n == 0 {
                    "（清到 0 就整行刪掉）"
                } else {
                    ""
                }
            )),
            (Some(_), _) => {}
        }
    }

    for (file, limit) in baseline {
        if !found.contains_key(*file) {
            out.push(format!(
                "{file}: BASELINE 記了 {limit} 處，但這個檔已經不存在。請刪掉這一行"
            ));
        }
    }
    out
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("讀不到 {}: {e}", dir.display()));
    for entry in entries {
        let path = entry.expect("read dir entry").path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn scan_handlers() -> BTreeMap<String, Scan> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/handlers");
    let mut files = Vec::new();
    collect_rs_files(&root, &mut files);
    assert!(!files.is_empty(), "src/handlers 底下沒有任何 .rs 檔");

    files
        .into_iter()
        .map(|path| {
            let rel = path
                .strip_prefix(&root)
                .expect("handler path is under root")
                .to_string_lossy()
                .replace('\\', "/");
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("讀不到 {}: {e}", path.display()));
            (rel, scan_source(&source))
        })
        .collect()
}

#[test]
fn handlers_do_not_gain_sql() {
    let found = scan_handlers();
    let issues = problems(&found, BASELINE);
    assert!(
        issues.is_empty(),
        "handler 的 SQL 守門未通過：\n  - {}",
        issues.join("\n  - ")
    );
}

#[test]
fn baseline_is_sorted_and_positive() {
    let names: Vec<&str> = BASELINE.iter().map(|(name, _)| *name).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "BASELINE 請依檔名排序，方便比對");
    for (name, count) in BASELINE {
        assert!(*count > 0, "{name}: 數字為 0 的項目應整行刪掉");
    }
}

// ───────── 以合成輸入測判定函式 ─────────

fn found(entries: &[(&str, usize)]) -> BTreeMap<String, Scan> {
    entries
        .iter()
        .map(|(name, n)| {
            (
                name.to_string(),
                Scan {
                    sql_sites: *n,
                    forbidden_imports: Vec::new(),
                },
            )
        })
        .collect()
}

#[test]
fn counts_each_query_form() {
    let source = r#"
        let a = sqlx::query("SELECT 1").execute(&db).await?;
        let b: (i64,) = sqlx::query_as("SELECT 2").fetch_one(&db).await?;
        let c: i64 = sqlx::query_scalar("SELECT 3").fetch_one(&db).await?;
        let d = sqlx::query!("SELECT 4").fetch_one(&db).await?;
        let mut qb = sqlx::QueryBuilder::new("SELECT 5");
    "#;
    assert_eq!(scan_source(source).sql_sites, 5);
}

#[test]
fn counts_two_sites_on_one_line() {
    let source =
        r#"let x = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("{}", sqlx::query("y"))));"#;
    assert_eq!(scan_source(source).sql_sites, 2);
}

#[test]
fn ignores_comments_and_test_modules() {
    let source = r#"
        // sqlx::query("in a comment")
        /// sqlx::query_as("in a doc comment")
        pub async fn handler() {}
        #[cfg(test)]
        mod tests {
            fn fixture() { sqlx::query("INSERT ..."); }
        }
    "#;
    assert_eq!(scan_source(source), Scan::default());
}

#[test]
fn type_imports_are_fine_but_query_imports_are_not() {
    assert_eq!(
        scan_source("use sqlx::PgPool;\nuse sqlx::{FromRow, postgres::PgQueryResult};"),
        Scan::default()
    );
    let scan = scan_source("use sqlx::{query_as, PgPool};");
    assert_eq!(scan.forbidden_imports.len(), 1);
    assert_eq!(scan_source("use sqlx::query;").forbidden_imports.len(), 1);
    assert_eq!(
        scan_source("use sqlx::QueryBuilder;")
            .forbidden_imports
            .len(),
        1
    );
}

#[test]
fn clean_tree_passes() {
    let tree = found(&[("a.rs", 0), ("b.rs", 2)]);
    assert!(problems(&tree, &[("b.rs", 2)]).is_empty());
}

#[test]
fn new_file_with_sql_is_rejected() {
    let tree = found(&[("brand_new.rs", 1)]);
    let issues = problems(&tree, &[]);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("brand_new.rs"));
}

#[test]
fn growth_beyond_baseline_is_rejected() {
    let tree = found(&[("b.rs", 3)]);
    let issues = problems(&tree, &[("b.rs", 2)]);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("增加"));
}

#[test]
fn shrinking_requires_lowering_the_baseline() {
    let tree = found(&[("b.rs", 1), ("c.rs", 0)]);
    let issues = problems(&tree, &[("b.rs", 2), ("c.rs", 1)]);
    assert_eq!(issues.len(), 2);
    assert!(issues.iter().all(|issue| issue.contains("BASELINE")));
    assert!(issues.iter().any(|issue| issue.contains("整行刪掉")));
}

#[test]
fn stale_baseline_entry_is_rejected() {
    let tree = found(&[("a.rs", 0)]);
    let issues = problems(&tree, &[("gone.rs", 1)]);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("gone.rs"));
}

#[test]
fn forbidden_import_is_reported_even_without_sites() {
    let mut tree = found(&[("a.rs", 0)]);
    tree.get_mut("a.rs")
        .expect("entry exists")
        .forbidden_imports
        .push("use sqlx::query;".to_string());
    let issues = problems(&tree, &[]);
    assert_eq!(issues.len(), 1);
    assert!(issues[0].contains("import"));
}
