//! 零資料庫靜態守衛：檢查 `backend/src/` 的原生 SQL 字串是否與 `backend/migrations/` 的 schema 漂移。
//!
//! ## 防範的真實歷史故障
//!
//! 專案使用 runtime `sqlx::query` / `sqlx::query_as`（非 compile-time macro），因此 SQL 裡的
//! 表名或 `users` 欄位寫錯不會在 `cargo check` 失敗，直到正式機執行到該路徑才回 500 或靜默失效：
//!
//! - `4b328e7`（2026-10-23）：`services/animal/medical.rs` 對從未建表的 `animal_export_records`
//!   執行 `INSERT INTO` / `SELECT FROM`，四條病歷匯出路徑全面 500。
//! - `d2f3010`（2026-10-30）：`bin/legacy_import_approve.rs` 與 `services/legacy_import.rs`
//!   查詢不存在的 `users.is_admin` 欄位。
//! - `285f71a`（2026-11-02）：`handlers/health.rs` 查詢不存在的 `users.role` 欄位，導致 PDF
//!   服務斷線告警信從未成功寄出。
//!
//! 本測試直接以 `backend/migrations/*.sql`（排除 `down/`）為單一事實來源，不需連線 PostgreSQL。
//!
//! ## 範圍與限制（best-effort 守衛，不是完整保證）
//!
//! - 掃描範圍：`backend/src/` 的生產程式碼。內嵌單元測試模組（`#[cfg(test)] mod xxx { … }`）
//!   **佔的那幾個位元組**、以及整檔測試檔（`tests.rs` 或 `tests/` 目錄下）略過；模組**後面**
//!   （含閉合 `}` 同一行後面）的生產碼照掃，掛在 `fn` / `impl` 上的 `#[cfg(test)]` 也不略過，
//!   判斷邏輯見 `common/cfg_test_scan.rs`。
//! - 檔案與 migration 的列舉錯誤一律讓測試失敗，不靜默略過（見 `common/fs_scan.rs`
//!   與 [`migration_sql_files`]）：部分掃描下回報全綠，比沒有守衛更糟。
//! - migrations 依檔名順序套用：`CREATE` 加入 relation；`DROP TABLE|VIEW` 與
//!   `ALTER TABLE ... RENAME TO` 的舊名會被移除（`DROP TABLE users` 也清掉欄位集合）；
//!   `ALTER TABLE IF EXISTS` 的 rename 只在來源確實存在時才改名
//!   （PostgreSQL 在來源不存在時整段跳過）。
//!   `ALTER TABLE IF EXISTS` 的欄位變更同理——來源不存在時整段是 no-op。
//!   表改名時欄位 metadata 跟著搬家（`users` → `archived_users` 之後重建的 `users`
//!   不會殘留舊欄位，被改名成 `users` 的表帶著的 `role` 仍會被認出）。
//! - CTE 名稱只在**同一條查詢**內豁免 relation 檢查：同一個字面值，或可確定串成同一條
//!   查詢的片段（`format!` 插值、`QueryBuilder::push` 的 CTE 續段），見 [`scan_source`]。
//!   豁免只給**讀取**引用；`INSERT INTO` / `UPDATE` / `DELETE FROM` 的目標必須是真實
//!   relation，同名 CTE 不算（PostgreSQL 的要求）。
//! - 未限定的 `pg_` 名字不整批豁免，要查 [`BUILTIN_RELATIONS`]：拼錯的 catalog 名字要報錯。
//! - 不涵蓋：動態表名（`FROM {}` / `INTO {}`）、`QueryBuilder::push` 的續段、`concat!` 拼出的
//!   SQL、單獨成一個字串字面值的 `DELETE FROM `、逗號 join 的第二張表、`DELETE ... USING`。
//! - 已知限制（CodeRabbit 於 #308 指出，刻意不修）：relation 一律只記**未限定的名字**，
//!   `a.foo` 與 `b.foo` 視為同一張表，跨 schema 同名表分不開；`users` 欄位的未限定判定
//!   在多表查詢與投影別名上也有豁免，各自標在程式碼旁。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[path = "common/cfg_test_scan.rs"]
mod cfg_test_scan;
#[path = "common/fs_scan.rs"]
mod fs_scan;

/// 系統內建／非 migration 建立但合法的 relation（含 pg catalog 與 sqlx 內部表）。
const BUILTIN_RELATIONS: &[&str] = &[
    "_sqlx_migrations",
    "pg_stat_activity",
    "pg_stat_statements",
    "pg_stat_user_tables",
    "pg_tables",
    "pg_class",
    "pg_namespace",
    "pg_index",
    "pg_indexes",
    "pg_trigger",
    "pg_proc",
    "pg_attribute",
    "pg_constraint",
    "pg_type",
    "pg_enum",
    "pg_roles",
    "pg_database",
    "pg_locks",
    "pg_settings",
    "pg_inherits",
    "pg_partitioned_table",
    "pg_sequence",
    "pg_sequences",
    "pg_views",
    "pg_matviews",
    "pg_extension",
    "pg_available_extensions",
    "information_schema",
];

/// SQL `FROM` / `JOIN` 後面合法的非資料表關鍵字或集合回傳函式。
const SQL_NON_TABLE_KEYWORDS: &[&str] = &[
    "select",
    "values",
    "lateral",
    "only",
    "unnest",
    "generate_series",
    "json_each",
    "json_each_text",
    "jsonb_each",
    "jsonb_each_text",
    "json_array_elements",
    "json_array_elements_text",
    "jsonb_array_elements",
    "jsonb_array_elements_text",
    "json_to_recordset",
    "jsonb_to_recordset",
    "json_populate_recordset",
    "jsonb_populate_recordset",
    "regexp_split_to_table",
    "regexp_matches",
    "string_to_table",
    "rows",
    "current_date",
    "current_timestamp",
    "now",
    "null",
    "true",
    "false",
    "default",
    "dual",
];

#[derive(Debug, Clone)]
struct StringLiteral {
    line: usize,
    /// 字面值開頭（引號或 `r`）在原始碼中的位元組位置，用來往左找它的綁定名。
    start: usize,
    value: String,
}

/// 一個字串字面值在 Rust 層的「組裝身分」：它綁到哪個名字（`let X = …` / `const X: … = …`），
/// 以及它內部插了哪些 `{name}` 佔位符。
#[derive(Debug)]
struct SqlLiteral {
    line: usize,
    tokens: Vec<String>,
    binding: Option<String>,
    mentions: Vec<String>,
}

#[derive(Debug, Default)]
struct MigrationSchema {
    relations: HashSet<String>,
    /// 每張表的欄位集合。下游只斷言 `users`，但欄位必須**依表追蹤**，RENAME 才搬得動：
    /// `ALTER TABLE users RENAME TO archived_users` 之後再 `CREATE TABLE users (id)` 時，
    /// 欄位沒跟著搬就會殘留 `role`，守衛看到一張資料庫裡不存在的 schema；
    /// 反過來把一張帶 `role` 的表改名成 `users` 也必須認得
    /// （CodeRabbit 於 #308 第二輪指出）。
    columns: HashMap<String, HashSet<String>>,
}

impl MigrationSchema {
    /// 套完所有 migration 之後，`users` 表的欄位集合（沒有這張表時是空集合）。
    fn users_columns(&self) -> &HashSet<String> {
        static EMPTY: OnceLock<HashSet<String>> = OnceLock::new();
        self.columns
            .get("users")
            .unwrap_or_else(|| EMPTY.get_or_init(HashSet::new))
    }
}

/// `backend/src/` 下所有 `.rs` 檔；列舉失敗就讓測試失敗（見 `fs_scan` 的說明）。
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    fs_scan::collect_rust_files(dir, &mut out).unwrap_or_else(|e| panic!("{e}"));
    out
}

/// 剝除 SQL 註解（`-- ...` 與可巢狀的 `/* ... */`），保留單引號字串原樣。
fn strip_sql_comments(sql: &str) -> String {
    let b = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0usize;
    let mut in_single = false;
    let mut block_depth = 0usize;

    while i < b.len() {
        if block_depth > 0 {
            if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                block_depth -= 1;
                i += 2;
                out.push(' ');
            } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                block_depth += 1;
                i += 2;
            } else {
                if b[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            continue;
        }
        if in_single {
            if b[i] == b'\'' {
                if b.get(i + 1) == Some(&b'\'') {
                    out.push('\'');
                    out.push('\'');
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            let ch = sql[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b[i] == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
            continue;
        }
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            block_depth = 1;
            i += 2;
            continue;
        }
        let ch = sql[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 將 SQL token 切成小寫詞元（識別字保留 `.` 以便處理 `public.foo`；標點單獨成 token）。
fn tokenize_sql(sql: &str) -> Vec<String> {
    let cleaned = strip_sql_comments(sql);
    let bytes = cleaned.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // 單引號字串字面值：整段視為單一 `'...'` 佔位，不拆內部單字，避免文字內容誤判為 SQL 關鍵字。
        if c == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push("'<str>'".to_string());
            continue;
        }
        // 雙引號識別字（例如 `"users"` 或 `"position"`）
        if c == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let ident = cleaned[start..i].to_ascii_lowercase();
            if i < bytes.len() {
                i += 1;
            }
            tokens.push(ident);
            continue;
        }
        // Rust format! 佔位符 `{...}`：整段跳過並標記成動態佔位符
        if c == b'{' {
            let start = i;
            while i < bytes.len() && bytes[i] != b'}' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            tokens.push(cleaned[start..i].to_string());
            continue;
        }
        // 一般識別字或關鍵字（允許 $1 參數）
        if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' {
            let start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            tokens.push(cleaned[start..i].to_ascii_lowercase());
            continue;
        }
        // 單字元標點（`(` `)` `,` `.` `;` `=` 等）
        if c.is_ascii() {
            tokens.push((c as char).to_string());
            i += 1;
        } else {
            let ch = cleaned[i..].chars().next().unwrap_or(' ');
            i += ch.len_utf8();
        }
    }
    tokens
}

fn is_ident(tok: &str) -> bool {
    let mut chars = tok.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 讀取 `schema.name` 或 `name`，回傳 `(schema, name, next_idx)`。
fn read_qualified_ident(tokens: &[String], idx: usize) -> Option<(Option<&str>, &str, usize)> {
    let first = tokens.get(idx)?.as_str();
    if !is_ident(first) {
        return None;
    }
    if tokens.get(idx + 1).map(String::as_str) == Some(".") {
        let second = tokens.get(idx + 2)?.as_str();
        if is_ident(second) {
            return Some((Some(first), second, idx + 3));
        }
    }
    Some((None, first, idx + 1))
}

/// 從目錄項目挑出要套用的 migration：**先看副檔名**，再用**可失敗的** metadata
/// 判定是不是一般檔案，錯誤帶著路徑往上傳。確定不是一般檔案的項目才略過。
///
/// ⚠️ 原本是 `p.extension() == Some("sql") && p.is_file()`。[`Path::is_file`] 在 metadata
/// 取不到時回 `false`（不是回錯誤），於是一個目標讀不到的 `.sql` symlink 會被**靜默丟掉**，
/// 其餘 migration 仍能滿足「非空」與「找到核心表」兩項斷言——守衛在不完整的掃描下
/// 回報全綠，正是 `common/fs_scan.rs` 修掉的那個形狀（CodeRabbit 於 #308 指出）。
/// 副檔名先判斷，`down/` 這類子目錄就不必取 metadata。
///
/// metadata 取得器由參數注入而不是直接呼叫 [`fs::metadata`]，是為了可測：
/// 不必在 Windows 上造一個目標壞掉的 symlink，就能注入「這一筆讀不到」。
/// 同理由見 `common/fs_scan.rs` 的 `collect_paths` 為什麼吃 iterator。
fn migration_sql_files<F>(paths: Vec<PathBuf>, is_regular_file: F) -> Result<Vec<PathBuf>, String>
where
    F: Fn(&Path) -> io::Result<bool>,
{
    let mut files = Vec::new();
    for path in paths {
        if path.extension().and_then(|e| e.to_str()) != Some("sql") {
            continue;
        }
        if is_regular_file(&path)
            .map_err(|e| format!("讀取 {} 的 metadata 失敗：{e}", path.display()))?
        {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}

/// `fs::metadata` 跟隨 symlink，與 `common/fs_scan.rs` 的選擇一致。
fn is_regular_file(path: &Path) -> io::Result<bool> {
    fs::metadata(path).map(|m| m.is_file())
}

fn parse_migrations(migrations_dir: &Path) -> MigrationSchema {
    let mut schema = MigrationSchema::default();
    for b in BUILTIN_RELATIONS {
        schema.relations.insert((*b).to_string());
    }

    // 先把 entries **可失敗地**收齊，再排序套用。原本是 `read_dir(...).flatten()`：
    // 逐筆錯誤被吞掉，漏掉的 migration 若 `DROP` 了某張表，守衛會誤留該表，
    // 於是引用已刪除表的過期查詢被放行（CodeRabbit 於 #308 指出）。
    let files = migration_sql_files(
        fs_scan::read_dir_paths(migrations_dir).unwrap_or_else(|e| panic!("{e}")),
        is_regular_file,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert!(!files.is_empty(), "backend/migrations 找不到任何 .sql 檔");

    for path in files {
        let sql = fs::read_to_string(&path).expect("讀取 migration SQL 失敗");
        apply_migration_sql(&mut schema, &sql);
    }
    schema
}

/// 依序套用一份 migration SQL：`CREATE` 加入、`DROP TABLE|VIEW` 與 `RENAME TO` 的舊名移除。
fn apply_migration_sql(schema: &mut MigrationSchema, sql: &str) {
    {
        let tokens = tokenize_sql(sql);
        let mut i = 0usize;
        while i < tokens.len() {
            match tokens[i].as_str() {
                "create" => {
                    let mut j = i + 1;
                    // CREATE [OR REPLACE] [TEMP|TEMPORARY|UNLOGGED] [MATERIALIZED] (TABLE|VIEW) [IF NOT EXISTS] <name>
                    if tokens.get(j).map(String::as_str) == Some("or")
                        && tokens.get(j + 1).map(String::as_str) == Some("replace")
                    {
                        j += 2;
                    }
                    while matches!(
                        tokens.get(j).map(String::as_str),
                        Some("temp" | "temporary" | "unlogged" | "materialized")
                    ) {
                        j += 1;
                    }
                    let kind = tokens.get(j).map(String::as_str);
                    if matches!(kind, Some("table" | "view")) {
                        j += 1;
                        if tokens.get(j).map(String::as_str) == Some("if")
                            && tokens.get(j + 1).map(String::as_str) == Some("not")
                            && tokens.get(j + 2).map(String::as_str) == Some("exists")
                        {
                            j += 3;
                        }
                        if let Some((_sch, name, next)) = read_qualified_ident(&tokens, j) {
                            // 已知限制（#308，不修）：只記未限定的名字，`a.foo` 與 `b.foo` 同名互通。
                            schema.relations.insert(name.to_string());
                            if kind == Some("table")
                                && tokens.get(next).map(String::as_str) == Some("(")
                            {
                                parse_create_table_columns(
                                    &tokens,
                                    next,
                                    schema.columns.entry(name.to_string()).or_default(),
                                );
                            }
                            i = next;
                            continue;
                        }
                    }
                }
                "drop" => {
                    // DROP [MATERIALIZED] (TABLE|VIEW) [IF EXISTS] <name> [, <name> ...]
                    let mut j = i + 1;
                    if tokens.get(j).map(String::as_str) == Some("materialized") {
                        j += 1;
                    }
                    if matches!(tokens.get(j).map(String::as_str), Some("table" | "view")) {
                        j += 1;
                        if tokens.get(j).map(String::as_str) == Some("if")
                            && tokens.get(j + 1).map(String::as_str) == Some("exists")
                        {
                            j += 2;
                        }
                        while let Some((_sch, name, next)) = read_qualified_ident(&tokens, j) {
                            schema.relations.remove(name);
                            // 表被 DROP 掉，它的欄位集合也要跟著清掉：之後的
                            // `CREATE TABLE users` 只會**加入**欄位，殘留的舊欄位會讓
                            // 守衛看到一張資料庫裡不存在的 schema（CodeRabbit 於 #308 指出）。
                            schema.columns.remove(name);
                            j = next;
                            if tokens.get(j).map(String::as_str) != Some(",") {
                                break;
                            }
                            j += 1;
                        }
                        i = j;
                        continue;
                    }
                }
                "alter" if tokens.get(i + 1).map(String::as_str) == Some("table") => {
                    let mut j = i + 2;
                    // `IF EXISTS` 讓整段 ALTER 變成條件式：來源不存在時 PostgreSQL 直接跳過。
                    let conditional = tokens.get(j).map(String::as_str) == Some("if")
                        && tokens.get(j + 1).map(String::as_str) == Some("exists");
                    if conditional {
                        j += 2;
                    }
                    if tokens.get(j).map(String::as_str) == Some("only") {
                        j += 1;
                    }
                    if let Some((_sch, tbl, mut next)) = read_qualified_ident(&tokens, j) {
                        // `ALTER TABLE IF EXISTS <t>`：`<t>` 不存在時 PostgreSQL 整段跳過，
                        // rename 與欄位變更**都**不會發生。rename 是 CodeRabbit 於 #308 指出的，
                        // 欄位變更是第二輪指出的：`ALTER TABLE IF EXISTS users ADD COLUMN role`
                        // 在 users 不存在時是 no-op，記下 `role` 會讓之後重建的 users 殘留它。
                        let applies = !conditional || schema.relations.contains(tbl);
                        // ALTER TABLE <old> RENAME TO <new>
                        if tokens.get(next).map(String::as_str) == Some("rename")
                            && tokens.get(next + 1).map(String::as_str) == Some("to")
                        {
                            if let Some((_s, new_name, after)) =
                                read_qualified_ident(&tokens, next + 2)
                            {
                                if applies {
                                    schema.relations.remove(tbl);
                                    schema.relations.insert(new_name.to_string());
                                    // 欄位 metadata 跟著 relation 搬到新名字底下。
                                    let moved = schema.columns.remove(tbl).unwrap_or_default();
                                    schema.columns.insert(new_name.to_string(), moved);
                                }
                                i = after;
                                continue;
                            }
                        }
                        // ALTER TABLE <t> ADD [COLUMN] [IF NOT EXISTS] <col> / DROP [COLUMN] [IF EXISTS] <col>
                        if applies {
                            let cols = schema.columns.entry(tbl.to_string()).or_default();
                            while next < tokens.len() && tokens[next] != ";" {
                                if tokens[next] == "add" {
                                    let mut k = next + 1;
                                    if tokens.get(k).map(String::as_str) == Some("column") {
                                        k += 1;
                                    }
                                    if tokens.get(k).map(String::as_str) == Some("if")
                                        && tokens.get(k + 1).map(String::as_str) == Some("not")
                                        && tokens.get(k + 2).map(String::as_str) == Some("exists")
                                    {
                                        k += 3;
                                    }
                                    if let Some(col) = tokens.get(k) {
                                        if is_ident(col)
                                            && !matches!(
                                                col.as_str(),
                                                "constraint"
                                                    | "primary"
                                                    | "unique"
                                                    | "foreign"
                                                    | "check"
                                            )
                                        {
                                            cols.insert(col.clone());
                                        }
                                    }
                                } else if tokens[next] == "drop" {
                                    let mut k = next + 1;
                                    if tokens.get(k).map(String::as_str) == Some("column") {
                                        k += 1;
                                    }
                                    if tokens.get(k).map(String::as_str) == Some("if")
                                        && tokens.get(k + 1).map(String::as_str) == Some("exists")
                                    {
                                        k += 2;
                                    }
                                    if let Some(col) = tokens.get(k) {
                                        cols.remove(col);
                                    }
                                }
                                next += 1;
                            }
                        }
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// 解析 `CREATE TABLE users ( col1 TYPE, col2 TYPE, CONSTRAINT ... )` 內的頂層欄位名稱。
fn parse_create_table_columns(tokens: &[String], open_paren: usize, out: &mut HashSet<String>) {
    let mut depth = 0usize;
    let mut expect_col = true;
    for tok in &tokens[open_paren..] {
        match tok.as_str() {
            "(" => {
                depth += 1;
                if depth == 1 {
                    expect_col = true;
                }
            }
            ")" => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            "," if depth == 1 => {
                expect_col = true;
            }
            other if depth == 1 && expect_col => {
                expect_col = false;
                if is_ident(other)
                    && !matches!(
                        other,
                        "constraint" | "primary" | "unique" | "foreign" | "check" | "exclude"
                    )
                {
                    out.insert(other.to_string());
                }
            }
            _ => {}
        }
    }
}

/// 擷取 Rust 原始碼中的所有字串字面值（一般 `"..."` 與 raw string `r"..."` / `r#"..."#`），
/// 跳過 `//`、可巢狀的 `/* ... */` 與 char 字面值。
fn extract_rust_string_literals(src: &str) -> Vec<StringLiteral> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;

    while i < b.len() {
        if b[i] == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        // 行註解
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // 可巢狀區塊註解
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut depth = 1usize;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i] == b'\n' {
                    line += 1;
                    i += 1;
                } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Raw string: `r"..."`, `r#"..."#`, `br#"..."#`
        let is_raw_start = (b[i] == b'r'
            && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')))
            || (b[i] == b'b'
                && b.get(i + 1) == Some(&b'r')
                && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_')));
        if is_raw_start {
            let r_pos = if b[i] == b'b' { i + 1 } else { i };
            let mut j = r_pos + 1;
            let mut hashes = 0usize;
            while j < b.len() && b[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < b.len() && b[j] == b'"' {
                let start_line = line;
                j += 1;
                let content_start = j;
                while j < b.len() {
                    if b[j] == b'\n' {
                        line += 1;
                        j += 1;
                        continue;
                    }
                    if b[j] == b'"' {
                        let mut matched = 0usize;
                        while matched < hashes && b.get(j + 1 + matched) == Some(&b'#') {
                            matched += 1;
                        }
                        if matched == hashes {
                            out.push(StringLiteral {
                                line: start_line,
                                start: i,
                                value: src[content_start..j].to_string(),
                            });
                            i = j + 1 + hashes;
                            break;
                        }
                    }
                    j += 1;
                }
                if j >= b.len() {
                    break;
                }
                continue;
            }
        }
        // Char 字面值（避免 `'"'` 誤開字串；lifetime `'a` 不會在此匹配）
        if b[i] == b'\'' {
            if let Some(end) = char_literal_end(b, i) {
                i = end + 1;
                continue;
            }
            i += 1;
            continue;
        }
        // 一般雙引號字串
        if b[i] == b'"' {
            let start_line = line;
            let lit_start = i;
            i += 1;
            let mut buf = String::new();
            while i < b.len() {
                if b[i] == b'\\' && i + 1 < b.len() {
                    // 數值跳脫要先解碼才分類得出 SQL：`"\x53ELECT id FROM gone"` 交給 SQLx 的是
                    // `SELECT id FROM gone`，不解碼時掃描器看到的是 `x53ELECT …`，
                    // `looks_like_sql` 直接略過整個字面值（CodeRabbit 於 #308 第二輪指出）。
                    // raw string 由另一條分支原樣複製，不受影響。
                    if let Some((decoded, after)) = decode_numeric_escape(src, b, i) {
                        buf.push(decoded);
                        i = after;
                        continue;
                    }
                    match b[i + 1] {
                        b'n' => buf.push('\n'),
                        b't' => buf.push('\t'),
                        b'r' => buf.push('\r'),
                        b'0' => buf.push('\0'),
                        b'"' | b'\'' | b'\\' => buf.push(b[i + 1] as char),
                        b'\n' => {
                            line += 1;
                        }
                        other => buf.push(other as char),
                    }
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                if b[i] == b'\n' {
                    line += 1;
                }
                let ch = src[i..].chars().next().unwrap_or(' ');
                buf.push(ch);
                i += ch.len_utf8();
            }
            out.push(StringLiteral {
                line: start_line,
                start: lit_start,
                value: buf,
            });
            continue;
        }
        i += 1;
    }
    out
}

/// 解 Rust 的數值跳脫：`\xNN`（兩位十六進位）與 `\u{…}`（1–6 位十六進位）。
/// 回傳 `(解出的字元, 跳脫序列結束後的位元組位置)`；其他跳脫（`\n`、`\\` 等）回 `None`，
/// 由呼叫端的 `match` 處理。
fn decode_numeric_escape(src: &str, b: &[u8], at: usize) -> Option<(char, usize)> {
    match b.get(at + 1)? {
        b'x' => {
            let value = u8::from_str_radix(src.get(at + 2..at + 4)?, 16).ok()?;
            Some((value as char, at + 4))
        }
        b'u' => {
            if b.get(at + 2) != Some(&b'{') {
                return None;
            }
            let close = at + 3 + b.get(at + 3..)?.iter().position(|c| *c == b'}')?;
            let value = u32::from_str_radix(src.get(at + 3..close)?, 16).ok()?;
            Some((char::from_u32(value)?, close + 1))
        }
        _ => None,
    }
}

fn char_literal_end(b: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if j >= b.len() {
        return None;
    }
    if b[j] == b'\\' {
        j += 1;
        if j >= b.len() {
            return None;
        }
        match b[j] {
            b'x' => j += 3,
            b'u' => {
                while j < b.len() && b[j] != b'}' {
                    j += 1;
                }
                j += 1;
            }
            _ => j += 1,
        }
    } else {
        j += 1;
        while j < b.len() && (b[j] & 0xC0) == 0x80 {
            j += 1;
        }
    }
    if j < b.len() && b[j] == b'\'' {
        Some(j)
    } else {
        None
    }
}

/// 判斷字串字面值是否像 SQL 敘述（排除英文錯誤訊息、log 文案、HTML 等）。
fn looks_like_sql(tokens: &[String]) -> bool {
    if tokens.len() < 3 {
        return false;
    }
    // 略過開頭的 format 佔位符（如 `"{base_cte} SELECT * FROM ..."`）
    let mut start = 0usize;
    while start < tokens.len() && tokens[start].starts_with('{') {
        start += 1;
    }
    let Some(first) = tokens.get(start).map(String::as_str) else {
        return false;
    };
    let tail = &tokens[start..];

    let starts_insert = first == "insert" && tail.get(1).map(String::as_str) == Some("into");
    let starts_delete = first == "delete" && tail.get(1).map(String::as_str) == Some("from");
    let starts_update = first == "update" && tail.iter().any(|t| t == "set");
    let starts_select = first == "select" && tail.iter().any(|t| t == "from");
    let starts_with = first == "with"
        && (tail.iter().any(|t| t == "select")
            || tail.windows(2).any(|w| w[0] == "insert" && w[1] == "into")
            || tail.windows(2).any(|w| w[0] == "delete" && w[1] == "from")
            || tail.iter().any(|t| t == "update"));
    starts_insert
        || starts_delete
        || starts_update
        || starts_select
        || starts_with
        || is_cte_continuation(tail)
}

/// 這串 token 是不是 `QueryBuilder::push` 拆開的 CTE 續段：
/// `GROUP BY … ), next_cte AS ( SELECT … FROM …`。
///
/// 這種片段不可能是獨立的一條查詢——開頭的 `)` 要靠前面幾段才閉合——所以它必然屬於
/// 同一個 `QueryBuilder` 組起來的那條查詢，可以共用同檔案的 CTE 名稱。
/// `services/report.rs` 與 `services/stock/inventory.rs` 都是這種寫法。
fn is_cte_continuation(tokens: &[String]) -> bool {
    tokens
        .windows(4)
        .any(|w| w[0] == ")" && w[1] == "," && is_ident(&w[2]) && w[3] == "as")
        && tokens.iter().any(|t| t == "select")
        && tokens.iter().any(|t| t == "from")
}

/// 擷取 `WITH [RECURSIVE] cte1 AS (...), cte2 AS (...)` 與跨字面值續段 `), cte2 AS (...)`
/// 定義的所有 CTE 名稱。
fn extract_cte_names(tokens: &[String]) -> HashSet<String> {
    let mut ctes = HashSet::new();
    let mut i = 0usize;
    while i < tokens.len() {
        // 支援 `QueryBuilder::push` 拆開的 CTE 續段：`... ), cte_name AS (`
        if tokens[i] == ")"
            && tokens.get(i + 1).map(String::as_str) == Some(",")
            && tokens.get(i + 2).is_some_and(|n| is_ident(n))
        {
            if let Some((name, _after_open)) = try_parse_cte_header(tokens, i + 2) {
                ctes.insert(name);
            }
        }
        if tokens[i] == "with" {
            let mut j = i + 1;
            if tokens.get(j).map(String::as_str) == Some("recursive") {
                j += 1;
            }
            while let Some((name, open_paren)) = try_parse_cte_header(tokens, j) {
                ctes.insert(name);
                // 跳過 CTE 主體 `(...)`（若同一字面值未閉合則自然停在尾端）
                let mut k = open_paren;
                let mut d = 0usize;
                while k < tokens.len() {
                    if tokens[k] == "(" {
                        d += 1;
                    } else if tokens[k] == ")" {
                        d -= 1;
                        if d == 0 {
                            k += 1;
                            break;
                        }
                    }
                    k += 1;
                }
                if tokens.get(k).map(String::as_str) == Some(",") {
                    j = k + 1;
                } else {
                    i = k.saturating_sub(1);
                    break;
                }
            }
        }
        i += 1;
    }
    ctes
}

/// 嘗試解析 `cte_name [(col1, ...)] AS [NOT] [MATERIALIZED] (`，回傳 `(cte_name, '(' 的索引)`。
fn try_parse_cte_header(tokens: &[String], name_idx: usize) -> Option<(String, usize)> {
    let name = tokens.get(name_idx)?;
    if !is_ident(name) {
        return None;
    }
    let mut k = name_idx + 1;
    if tokens.get(k).map(String::as_str) == Some("(") {
        let mut d = 0usize;
        while k < tokens.len() {
            if tokens[k] == "(" {
                d += 1;
            } else if tokens[k] == ")" {
                d -= 1;
                if d == 0 {
                    k += 1;
                    break;
                }
            }
            k += 1;
        }
    }
    if tokens.get(k).map(String::as_str) != Some("as") {
        return None;
    }
    k += 1;
    if tokens.get(k).map(String::as_str) == Some("not") {
        k += 1;
    }
    if tokens.get(k).map(String::as_str) == Some("materialized") {
        k += 1;
    }
    if tokens.get(k).map(String::as_str) != Some("(") {
        return None;
    }
    Some((name.clone(), k))
}

/// 檢查 `tokens[from_idx] == "from"` 是否位於 `EXTRACT(... FROM ...)`、`TRIM(... FROM ...)`、
/// `SUBSTRING(... FROM ...)`、`OVERLAY(... FROM ...)` 或 `IS [NOT] DISTINCT FROM` 等非資料表語境。
fn is_non_table_from_context(tokens: &[String], from_idx: usize) -> bool {
    if from_idx > 0 && tokens[from_idx - 1] == "distinct" {
        return true;
    }
    // 往回找最近的未閉合 `(`，若括號前是 extract / substring / trim / overlay / position 則為表達式 FROM
    let mut depth = 0i32;
    let mut k = from_idx;
    while k > 0 {
        k -= 1;
        match tokens[k].as_str() {
            ")" => depth += 1,
            "(" => {
                if depth == 0 {
                    if k > 0
                        && matches!(
                            tokens[k - 1].as_str(),
                            "extract" | "substring" | "trim" | "overlay" | "date_part"
                        )
                    {
                        return true;
                    }
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    false
}

/// 從單條 SQL token 串列擷取所有被引用的 relation 名稱（表或 view），並排除已知 CTE 名稱。
fn extract_referenced_relations(tokens: &[String], file_ctes: &HashSet<String>) -> Vec<String> {
    let mut ctes = extract_cte_names(tokens);
    ctes.extend(file_ctes.iter().cloned());
    let has_set = tokens.iter().any(|t| t == "set");
    let mut refs = Vec::new();
    let mut i = 0usize;

    while i < tokens.len() {
        let candidate_start = match tokens[i].as_str() {
            "into" if i > 0 && tokens[i - 1] == "insert" => Some(i + 1),
            "update" if has_set => {
                // 排除 `ON CONFLICT ... DO UPDATE SET`（後面直接接 SET，沒有表名）
                // 以及 `FOR UPDATE` / `FOR NO KEY UPDATE`
                let prev = i
                    .checked_sub(1)
                    .and_then(|p| tokens.get(p))
                    .map(String::as_str);
                let next = tokens.get(i + 1).map(String::as_str);
                if matches!(prev, Some("do" | "for" | "key")) || next == Some("set") {
                    None
                } else if next == Some("only") {
                    Some(i + 2)
                } else {
                    Some(i + 1)
                }
            }
            "from" => {
                if is_non_table_from_context(tokens, i) {
                    None
                } else if tokens.get(i + 1).map(String::as_str) == Some("only") {
                    Some(i + 2)
                } else {
                    Some(i + 1)
                }
            }
            "join" => {
                if tokens.get(i + 1).map(String::as_str) == Some("only") {
                    Some(i + 2)
                } else {
                    Some(i + 1)
                }
            }
            _ => None,
        };

        if let Some(start) = candidate_start {
            // 寫入目標不吃 CTE 豁免：`WITH obsolete AS (SELECT 1 AS id) DELETE FROM obsolete`
            // 的 DELETE 目標在 PostgreSQL 必須是真實 relation，CTE 同名不代表它存在
            // （CodeRabbit 於 #308 第二輪指出）。讀取端的 `SELECT * FROM obsolete` 照樣豁免。
            let is_write_target = match tokens[i].as_str() {
                "into" | "update" => true,
                "from" => i > 0 && tokens[i - 1] == "delete",
                _ => false,
            };
            if let Some((sch, name, after)) = read_qualified_ident(tokens, start) {
                // `foo(...)` 是集合回傳函式（例如 `unnest(...)` / `jsonb_array_elements(...)`）
                let is_func_call =
                    tokens.get(after).map(String::as_str) == Some("(") && tokens[i] != "into";
                // 只有**限定**到 catalog schema 時才整批豁免。未限定的 `pg_` 名字照樣要查
                // migration 與 `BUILTIN_RELATIONS`：原本的前綴豁免讓
                // `FROM pg_stat_actvity` 這種拼錯的 catalog 名字在查表之前就過關
                // （CodeRabbit 於 #308 指出）。新增用到的 catalog relation 要補進
                // `BUILTIN_RELATIONS`——那正是本守衛要的「寫下來才算知道」。
                let is_pg_catalog = sch == Some("information_schema") || sch == Some("pg_catalog");
                if !is_func_call
                    && !is_pg_catalog
                    && (is_write_target || !ctes.contains(name))
                    && !SQL_NON_TABLE_KEYWORDS.contains(&name)
                {
                    refs.push(name.to_string());
                }
            }
        }
        i += 1;
    }
    refs
}

/// 檢查單條 SQL 是否誤用了不存在的 `users.is_admin` 或 `users.role` 欄位。
fn check_nonexistent_users_columns(tokens: &[String], file_ctes: &HashSet<String>) -> Vec<String> {
    let mut violations = Vec::new();
    let referenced = extract_referenced_relations(tokens, file_ctes);
    if !referenced.iter().any(|r| r == "users") {
        return violations;
    }

    // 收集 `users` 表在這個查詢中的別名（如 `FROM users u` / `JOIN users AS usr`）
    let mut user_aliases: HashSet<String> = HashSet::new();
    user_aliases.insert("users".to_string());
    let clause_stop = [
        "where",
        "join",
        "inner",
        "left",
        "right",
        "full",
        "cross",
        "on",
        "set",
        "order",
        "group",
        "limit",
        "offset",
        "having",
        "returning",
        "union",
        "intersect",
        "except",
        "for",
        "using",
        "values",
        ",",
        ")",
        ";",
        // `INSERT INTO users SELECT …` / `INSERT INTO users DEFAULT VALUES`：
        // 目標後面接的是子句關鍵字，不是別名。
        "select",
        "default",
        "overriding",
    ];
    for i in 0..tokens.len() {
        // `INSERT INTO users AS u (…) … RETURNING u.role`：別名收集原本只看
        // `FROM` / `JOIN` / `UPDATE`，漏了 INSERT 目標，於是 `u.role` 的限定寫法
        // 認不出來，未限定檢查又因為 `.` 在前而略過——整條查詢什麼都不報
        // （CodeRabbit 於 #308 第二輪指出）。
        let start = match tokens[i].as_str() {
            "from" | "join" | "update" => {
                if tokens.get(i + 1).map(String::as_str) == Some("only") {
                    i + 2
                } else {
                    i + 1
                }
            }
            "into" if i > 0 && tokens[i - 1] == "insert" => i + 1,
            _ => continue,
        };
        if let Some((_sch, name, after)) = read_qualified_ident(tokens, start) {
            if name == "users" {
                let alias_idx = if tokens.get(after).map(String::as_str) == Some("as") {
                    after + 1
                } else {
                    after
                };
                if let Some(alias) = tokens.get(alias_idx) {
                    if is_ident(alias) && !clause_stop.contains(&alias.as_str()) {
                        user_aliases.insert(alias.clone());
                    }
                }
            }
        }
    }

    // 1. 限定寫法：`users.is_admin` / `u.is_admin` / `users.role` / `u.role`
    for w in tokens.windows(3) {
        if w[1] == "."
            && user_aliases.contains(&w[0])
            && matches!(w[2].as_str(), "is_admin" | "role")
        {
            violations.push(format!("{}.{}", w[0], w[2]));
        }
    }

    // 2. 未限定寫法：`SELECT is_admin FROM users` / `SELECT id, is_admin FROM users` /
    //    `SELECT email FROM users WHERE role = 'ADMIN'`
    //    排除別名定義 `AS is_admin` / `AS role`（及由同查詢 CTE 定義 `AS is_admin` 後於外層取用的情況）。
    // 已知限制（#308，不修）：多表查詢時未限定的 `role` 不判定——它可能屬於 JOIN 進來的
    // 其他表（`roles.role`），在這裡分不出歸屬，寧可漏報也不誤報。
    let only_users_table = referenced.iter().all(|r| r == "users");
    let defines_is_admin_alias = tokens
        .windows(2)
        .any(|w| w[0] == "as" && w[1] == "is_admin");
    // 已知限制（#308，不修）：整條查詢只要有一個 `AS role` 投影別名，該查詢所有未限定的
    // `role` 都一併豁免（含 `WHERE role = …`）；別名與取用處的範圍沒有分開追。
    let defines_role_alias = tokens.windows(2).any(|w| w[0] == "as" && w[1] == "role");
    for (idx, tok) in tokens.iter().enumerate() {
        let prev = idx
            .checked_sub(1)
            .and_then(|p| tokens.get(p))
            .map(String::as_str);
        if prev == Some("as") || prev == Some(".") {
            continue;
        }
        if tok == "is_admin" && !defines_is_admin_alias {
            // 整張資料庫都沒有任何表有 is_admin 欄位
            violations.push("unqualified `is_admin` on `users` query".to_string());
        } else if tok == "role" && only_users_table && !defines_role_alias {
            violations.push("unqualified `role` on `users` query".to_string());
        }
    }

    violations
}

/// 把內嵌單元測試模組（`#[cfg(test)] mod xxx { … }`）**佔用的那幾個位元組**換成空白，
/// 避免 SQL parser 單元測試裡的 `INSERT INTO foo` 假陽性。掛在 `fn` / `impl` / `const` 上的
/// `#[cfg(test)]` 不略過，見 [`cfg_test_scan`]。
///
/// ⚠️ 原本是「截斷模組起點之後的全部內容」。測試模組不必擺在檔尾，正式函式寫在它
/// **後面**時那整段生產 SQL 一行都不掃，而守衛照樣全綠（CodeRabbit 於 #308 指出）。
///
/// 換成空白而不是刪掉：行號與欄位位移要跟原始碼對齊，違規訊息才指得到正確的行。
fn production_source(src: &str) -> String {
    cfg_test_scan::blank_test_mods(src)
}

/// 字面值左邊最近的 `let X = …` / `const X: … = …` / `static X: … = …` 綁定名。
/// 邊界是上一個 `;`、`{` 或 `}`——再往前就是別的敘述了。`_` 不算綁定。
fn binding_name(src: &str, lit_start: usize) -> Option<String> {
    let before = src.get(..lit_start)?;
    let stmt_start = [';', '{', '}']
        .iter()
        .filter_map(|c| before.rfind(*c))
        .max()
        .map_or(0, |p| p + 1);
    let stmt = &before[stmt_start..];
    let (at, kw) = ["let ", "const ", "static "]
        .iter()
        .filter_map(|kw| stmt.rfind(kw).map(|p| (p, *kw)))
        .max_by_key(|(p, _)| *p)?;
    let name: String = stmt[at + kw.len()..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    (name != "_" && is_ident(&name)).then_some(name)
}

/// 字面值裡的 `{name}` 佔位符名稱（`{}`、`{0}`、`{x:?}` 的格式規格都切掉）。
fn placeholder_names(tokens: &[String]) -> Vec<String> {
    tokens
        .iter()
        .filter_map(|t| t.strip_prefix('{')?.strip_suffix('}'))
        .map(|inner| inner.split(':').next().unwrap_or("").trim().to_string())
        .filter(|name| is_ident(name))
        .collect()
}

fn scan_source(rel: &str, src: &str, schema: &MigrationSchema) -> (Vec<String>, Vec<String>) {
    if cfg_test_scan::is_test_only_file(rel) {
        return (Vec::new(), Vec::new());
    }
    let prod = production_source(src);
    let literals: Vec<SqlLiteral> = extract_rust_string_literals(&prod)
        .into_iter()
        .map(|lit| {
            let tokens = tokenize_sql(&lit.value);
            SqlLiteral {
                line: lit.line,
                binding: binding_name(&prod, lit.start),
                mentions: placeholder_names(&tokens),
                tokens,
            }
        })
        .collect();

    // 同檔案所有 CTE 名稱，只給「真的串成同一條查詢」的片段用。
    //
    // ⚠️ 原本是無條件給同檔案的每一個字面值（CodeRabbit 於 #308 指出）：A 定義的
    // `WITH inventory AS (…)` 會讓另一條獨立 `sqlx::query` 的 `SELECT * FROM inventory`
    // 整個豁免，而 PostgreSQL 根本不會把 CTE 分享給另一條查詢——migrations 裡沒有
    // `inventory` 時那條查詢沒有東西可讀，守衛卻放行；把它搬到別的檔案就會被報告，
    // SQL 與 schema 卻一模一樣。
    //
    // 「屬於同一條查詢」有三種可以確定的證據，三者之一成立才共用：
    // 1. 這個字面值自己插了 `{name}` 佔位符（`format!("{base_cte} SELECT …")`）。
    // 2. 它的綁定名被別的字面值插值進去（`repositories/equipment.rs` 的
    //    `let count_tail = "… FROM timeline"` 經由 `format!("{TIMELINE_SQL} {count_tail}")`）。
    // 3. 它是 `QueryBuilder::push` 的 CTE 續段，見 [`is_cte_continuation`]。
    // 三者都不成立的字面值自成一條敘述，只能用它自己定義的 CTE。
    let composed: HashSet<&str> = literals
        .iter()
        .flat_map(|lit| lit.mentions.iter().map(String::as_str))
        .collect();
    let file_ctes: HashSet<String> = literals
        .iter()
        .flat_map(|lit| extract_cte_names(&lit.tokens))
        .collect();
    let no_shared_ctes = HashSet::new();

    let mut missing_tables = Vec::new();
    let mut bad_user_cols = Vec::new();

    for lit in &literals {
        if !looks_like_sql(&lit.tokens) {
            continue;
        }
        let line = lit.line;
        let in_one_query = !lit.mentions.is_empty()
            || is_cte_continuation(&lit.tokens)
            || lit
                .binding
                .as_deref()
                .is_some_and(|name| composed.contains(name));
        let shared = if in_one_query {
            &file_ctes
        } else {
            &no_shared_ctes
        };
        for table in extract_referenced_relations(&lit.tokens, shared) {
            if !schema.relations.contains(&table) {
                missing_tables.push(format!("{rel}:{line}  未知資料表 `{table}`"));
            }
        }
        for col in check_nonexistent_users_columns(&lit.tokens, shared) {
            bad_user_cols.push(format!("{rel}:{line}  不存在的 users 欄位 `{col}`"));
        }
    }

    (missing_tables, bad_user_cols)
}

fn load_repo_schema() -> MigrationSchema {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    parse_migrations(&root.join("migrations"))
}

#[test]
fn all_sql_relations_in_src_exist_in_migrations() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = load_repo_schema();
    assert!(
        schema.relations.contains("users") && schema.relations.contains("user_roles"),
        "migrations 解析異常：未找到基礎資料表 users / user_roles"
    );

    let files = rust_files(&root.join("src"));
    assert!(!files.is_empty(), "沒掃到任何 .rs，路徑設定有問題");

    let mut missing = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let src = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("讀取 {} 失敗：{e}", path.display()));
        let (m, _) = scan_source(&rel, &src, &schema);
        missing.extend(m);
    }

    assert!(
        missing.is_empty(),
        "以下 `backend/src/` 的 SQL 引用了 `backend/migrations/` 中不存在的資料表或 view：\n{}\n\n\
         修法：確認表名拼字，或先補齊對應 migration（與 migrations/down/）再寫查詢。",
        missing.join("\n")
    );
}

#[test]
fn no_nonexistent_users_role_or_is_admin_column_in_src() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let schema = load_repo_schema();
    assert!(
        !schema.users_columns().contains("is_admin") && !schema.users_columns().contains("role"),
        "若未來真的在 users 表新增了 is_admin 或 role 欄位，請同步更新本守衛"
    );

    let files = rust_files(&root.join("src"));
    assert!(!files.is_empty(), "沒掃到任何 .rs，路徑設定有問題");

    let mut bad = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let src = fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("讀取 {} 失敗：{e}", path.display()));
        let (_, b) = scan_source(&rel, &src, &schema);
        bad.extend(b);
    }

    assert!(
        bad.is_empty(),
        "以下 SQL 引用了 `users` 表不存在的 `role` 或 `is_admin` 欄位：\n{}\n\n\
         修法：角色存於 `user_roles` + `roles`（欄位 `roles.code`），管理員請改用\
         `CurrentUser::is_admin()` 或 `JOIN user_roles ur JOIN roles r ... WHERE r.code IN ('admin', 'SYSTEM_ADMIN')`。",
        bad.join("\n")
    );
}

// ── 守衛自我測試（重現真實歷史故障） ──

#[test]
fn catches_4b328e7_nonexistent_animal_export_records_table() {
    let schema = load_repo_schema();
    let src = r###"
        let _ = sqlx::query(
            r#"
            INSERT INTO animal_export_records (id, animal_id, created_at)
            VALUES ($1, $2, NOW())
            "#,
        );
        let _ = sqlx::query("SELECT * FROM animal_export_records ORDER BY created_at DESC LIMIT $1");
    "###;
    let (missing, _) = scan_source("medical.rs", src, &schema);
    assert_eq!(
        missing.len(),
        2,
        "應抓到 INSERT INTO 與 SELECT FROM animal_export_records 兩處。實際：{missing:?}"
    );
}

#[test]
fn catches_d2f3010_users_is_admin_column() {
    let schema = load_repo_schema();
    let src = r###"
        let _ = sqlx::query_as(
            r#"SELECT id, is_admin FROM users WHERE lower(email) = lower($1) AND is_active = true LIMIT 1"#,
        );
        let _ = sqlx::query_scalar("SELECT is_admin FROM users WHERE id = $1");
    "###;
    let (_, bad) = scan_source("legacy_import.rs", src, &schema);
    assert_eq!(
        bad.len(),
        2,
        "應抓到 d2f3010~1 兩處 SELECT is_admin FROM users。實際：{bad:?}"
    );
}

#[test]
fn catches_285f71a_users_role_column() {
    let schema = load_repo_schema();
    let src = r###"
        let _ = sqlx::query_scalar(
            "SELECT email FROM users WHERE role = 'ADMIN' AND is_active = true AND deleted_at IS NULL",
        );
        let _ = sqlx::query_scalar(
            "SELECT u.email FROM users u JOIN departments d ON d.id = u.id WHERE u.role = 'admin'",
        );
    "###;
    let (_, bad) = scan_source("health.rs", src, &schema);
    assert_eq!(
        bad.len(),
        2,
        "應抓到 285f71a~1 的 users.role 與別名 u.role 查詢。實際：{bad:?}"
    );
}

#[test]
fn allows_ctes_sql_from_expressions_and_valid_admin_role_join() {
    let schema = load_repo_schema();
    let src = r###"
        let _ = sqlx::query(
            r#"
            WITH active_admins AS (
                SELECT u.id, u.email,
                       EXTRACT(EPOCH FROM NOW() - u.created_at) AS age_secs,
                       EXISTS (
                           SELECT 1 FROM user_roles ur
                           INNER JOIN roles r ON r.id = ur.role_id
                           WHERE ur.user_id = u.id AND r.code IN ('admin', 'SYSTEM_ADMIN')
                       ) AS is_admin
                FROM users u
                WHERE u.is_active = true
                  AND TRIM(BOTH ' ' FROM u.email) <> ''
            )
            SELECT id, email, is_admin FROM active_admins
            "#,
        );
        // 註解裡的 DELETE FROM nonexistent_table 不應被掃到
        let msg = "Failed to delete from nonexistent_table in user message";
    "###;
    let (missing, bad) = scan_source("valid.rs", src, &schema);
    assert!(
        missing.is_empty(),
        "合法 CTE 與 EXTRACT/TRIM 不應誤報：{missing:?}"
    );
    assert!(
        bad.is_empty(),
        "AS is_admin 別名與 user_roles JOIN 不應誤報：{bad:?}"
    );
}

#[test]
fn method_level_cfg_test_does_not_hide_later_production_sql() {
    let schema = load_repo_schema();
    let src = r###"
        impl Repo {
            #[cfg(test)]
            pub fn parse_code_sequence(code: &str) -> Option<i32> {
                None
            }

            pub async fn export(&self) {
                let _ = sqlx::query("SELECT id FROM table_that_does_not_exist WHERE id = $1");
                let _ = sqlx::query_scalar("SELECT email FROM users WHERE role = 'admin'");
            }
        }

        #[cfg(test)]
        mod tests {
            fn fixture() {
                let _ = "INSERT INTO table_only_used_by_unit_tests (id) VALUES (1)";
            }
        }
    "###;
    let (missing, bad) = scan_source("repo.rs", src, &schema);
    assert_eq!(
        missing.len(),
        1,
        "方法層級 #[cfg(test)] 之後的生產 SQL 仍應被掃描，且內嵌 mod tests 仍應被略過：{missing:?}"
    );
    assert!(
        missing[0].contains("table_that_does_not_exist"),
        "命中的應是生產 SQL：{missing:?}"
    );
    assert_eq!(
        bad.len(),
        1,
        "方法層級 #[cfg(test)] 之後的 users.role 仍應被攔截：{bad:?}"
    );

    // `#[cfg(test)] mod tests;` 只是宣告，不截斷其後的生產碼；整檔測試檔 `tests.rs` 整個略過。
    let declared = r###"
        #[cfg(test)]
        mod tests;

        fn later() {
            let _ = sqlx::query("DELETE FROM table_that_does_not_exist");
        }
    "###;
    let (missing, _) = scan_source("auth/mod.rs", declared, &schema);
    assert_eq!(
        missing.len(),
        1,
        "mod tests; 之後的生產 SQL 應被掃描：{missing:?}"
    );
    let (missing, bad) = scan_source("auth/tests.rs", declared, &schema);
    assert!(
        missing.is_empty() && bad.is_empty(),
        "tests.rs 整檔視為測試，應略過"
    );
}

#[test]
fn drop_table_removes_relation_from_schema() {
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "CREATE TABLE old_a (id UUID);\n\
         CREATE TABLE old_b (id UUID);\n\
         CREATE TABLE keep_c (id UUID);\n\
         DROP TABLE IF EXISTS old_a, public.old_b CASCADE;",
    );
    assert!(
        !schema.relations.contains("old_a"),
        "DROP TABLE 應移除 old_a"
    );
    assert!(
        !schema.relations.contains("old_b"),
        "DROP TABLE 的逗號清單與 schema 前綴應移除 old_b"
    );
    assert!(schema.relations.contains("keep_c"));

    // 之後的 SQL 若仍引用被刪除的表，守衛要攔截；重新建立後則放行。
    let src = r#"let _ = sqlx::query("SELECT id FROM old_a");"#;
    let (missing, _) = scan_source("x.rs", src, &schema);
    assert_eq!(missing.len(), 1, "引用已刪除的表應被攔截：{missing:?}");
    apply_migration_sql(&mut schema, "CREATE TABLE old_a (id UUID);");
    let (missing, _) = scan_source("x.rs", src, &schema);
    assert!(missing.is_empty(), "重新建立後應放行：{missing:?}");
}

#[test]
fn rename_table_removes_old_name_from_schema() {
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "CREATE TABLE before_name (id UUID);\n\
         ALTER TABLE before_name RENAME TO after_name;",
    );
    assert!(
        !schema.relations.contains("before_name"),
        "RENAME TO 後應移除舊名"
    );
    assert!(
        schema.relations.contains("after_name"),
        "RENAME TO 後應有新名"
    );

    let src = r#"let _ = sqlx::query("SELECT id FROM before_name");"#;
    let (missing, _) = scan_source("x.rs", src, &schema);
    assert_eq!(missing.len(), 1, "引用舊名應被攔截：{missing:?}");
}

#[test]
fn conditional_rename_of_missing_source_does_not_create_the_target() {
    // `ALTER TABLE IF EXISTS old RENAME TO new`：old 不存在時 PostgreSQL 整段跳過，
    // 資料庫裡不會有 new。守衛若無條件插入 new，之後引用 new 的查詢就被放行。
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "CREATE TABLE keep_c (id UUID);\n\
         ALTER TABLE IF EXISTS never_created RENAME TO phantom_target;",
    );
    assert!(
        !schema.relations.contains("phantom_target"),
        "來源不存在的條件式 rename 不該建出目的地：{:?}",
        schema.relations
    );

    let src = r#"let _ = sqlx::query("SELECT * FROM phantom_target");"#;
    let (missing, _) = scan_source("x.rs", src, &schema);
    assert_eq!(
        missing.len(),
        1,
        "引用從未存在的 rename 目的地應被攔截：{missing:?}"
    );
}

#[test]
fn conditional_rename_of_existing_source_still_renames() {
    // 對照組：來源存在時 `IF EXISTS` 的 rename 照常生效（舊名移除、新名加入）。
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "CREATE TABLE real_source (id UUID);\n\
         ALTER TABLE IF EXISTS real_source RENAME TO real_target;",
    );
    assert!(
        !schema.relations.contains("real_source"),
        "舊名應移除：{:?}",
        schema.relations
    );
    assert!(
        schema.relations.contains("real_target"),
        "新名應加入：{:?}",
        schema.relations
    );

    let (missing, _) = scan_source(
        "x.rs",
        r#"let _ = sqlx::query("SELECT id FROM real_target");"#,
        &schema,
    );
    assert!(missing.is_empty(), "改名後的新名應放行：{missing:?}");
}

#[test]
fn production_sql_after_inline_test_module_is_still_scanned() {
    // 測試模組不必擺在檔尾。舊版把模組起點當成生產碼終點，於是模組**之後**的
    // 生產 SQL 一行都不掃，而守衛照樣全綠（CodeRabbit 於 #308 指出）。
    let schema = load_repo_schema();
    let src = r###"
        pub fn before_tests() {
            let _ = sqlx::query("SELECT id FROM users WHERE id = $1");
        }

        #[cfg(test)]
        mod tests {
            fn fixture() -> &'static str {
                "INSERT INTO table_only_used_by_unit_tests (id) VALUES (1)"
            }

            #[test]
            fn braces_in_fixture_do_not_end_the_module() {
                let _ = "a } b { c";
            }
        }

        pub fn after_tests() {
            let _ = sqlx::query("SELECT id FROM table_after_the_test_module WHERE id = $1");
        }
    "###;
    let (missing, _) = scan_source("repo.rs", src, &schema);
    assert_eq!(
        missing.len(),
        1,
        "模組內的 fixture 要略過，模組之後的生產 SQL 要抓到：{missing:?}"
    );
    assert!(
        missing[0].contains("table_after_the_test_module"),
        "命中的應是測試模組之後那一行：{missing:?}"
    );
    // 行號要對齊原始碼（換空白而非刪行）：`after_tests` 的查詢在第 19 行。
    assert!(
        missing[0].contains("repo.rs:19"),
        "違規訊息的行號應與原始碼對齊：{missing:?}"
    );
}

// ── CodeRabbit 於 #308 第二輪指出的回歸測試 ──

#[test]
fn migration_candidate_metadata_error_fails_the_scan() {
    // `Path::is_file()` 在 metadata 取不到時回 `false`。於是一個目標讀不到的 `.sql`
    // symlink 會被**靜默丟掉**，其餘 migration 仍能滿足「非空」與「找到核心表」兩項斷言
    // ——守衛在不完整的掃描下回報全綠，正是 `common/fs_scan.rs` 修掉的那個形狀。
    let paths = vec![
        PathBuf::from("m/002_second.sql"),
        PathBuf::from("m/001_init.sql"),
        PathBuf::from("m/003_broken_link.sql"),
        PathBuf::from("m/down"),
    ];
    let err = migration_sql_files(paths.clone(), |p| {
        if p.ends_with("003_broken_link.sql") {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "boom"))
        } else {
            Ok(true)
        }
    })
    .expect_err("metadata 取不到時必須讓守衛失敗，不能把候選靜默丟掉");
    assert!(
        err.contains("003_broken_link.sql"),
        "錯誤訊息要帶受影響的路徑，否則看不出哪一份 migration 沒套用：{err}"
    );

    // 反面一：副檔名不符的項目連 metadata 都不該碰（`down/` 子目錄取不到也不算錯）。
    // 反面二：確定不是一般檔案的 `.sql` 項目照樣略過，結果依檔名排序。
    let files = migration_sql_files(paths, |p| {
        assert!(
            !p.ends_with("down"),
            "副檔名不符的項目不該取 metadata：{}",
            p.display()
        );
        Ok(!p.ends_with("003_broken_link.sql"))
    })
    .expect("確定不是一般檔案時應略過，不該回報錯誤");
    assert_eq!(
        files,
        vec![
            PathBuf::from("m/001_init.sql"),
            PathBuf::from("m/002_second.sql")
        ]
    );
}

#[test]
fn dropping_users_clears_its_column_metadata() {
    // `DROP TABLE users` 之後的 `CREATE TABLE users` 只會**加入**欄位，殘留的舊欄位
    // 會讓守衛看到一張資料庫裡不存在的 schema。
    let mut schema = MigrationSchema::default();
    apply_migration_sql(&mut schema, "CREATE TABLE users (id UUID, role TEXT);");
    assert!(
        schema.users_columns().contains("role"),
        "前提：第一版的 users 有 role 欄位"
    );

    apply_migration_sql(
        &mut schema,
        "DROP TABLE users;\nCREATE TABLE users (id BIGINT, email TEXT);",
    );
    assert!(
        !schema.users_columns().contains("role"),
        "被 DROP 的 users 欄位集合要跟著清掉：{:?}",
        schema.users_columns()
    );
    assert!(
        schema.users_columns().contains("email"),
        "重建後的欄位要記得：{:?}",
        schema.users_columns()
    );

    // 反面：最終的 users 真的保留 role 欄位時守衛仍要認得它，否則變成漏報。
    let mut kept = MigrationSchema::default();
    apply_migration_sql(
        &mut kept,
        "CREATE TABLE users (id UUID, role TEXT);\n\
         DROP TABLE users;\n\
         CREATE TABLE users (id BIGINT, role TEXT);",
    );
    assert!(
        kept.users_columns().contains("role"),
        "重建時仍帶 role 欄位就該留著：{:?}",
        kept.users_columns()
    );
}

// ── CodeRabbit 於 #308 第二輪指出的回歸測試 ──

#[test]
fn renaming_users_moves_its_column_metadata() {
    // `users(role)` 改名成 `archived_users` 之後重建的 `users(id)` 不該殘留 `role`：
    // 那個欄位屬於封存表，守衛會看到一張資料庫裡不存在的 schema。
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "CREATE TABLE users (id UUID, role TEXT);\n\
         ALTER TABLE users RENAME TO archived_users;\n\
         CREATE TABLE users (id BIGINT);",
    );
    assert!(
        !schema.users_columns().contains("role"),
        "舊欄位要跟著 relation 搬到 archived_users：{:?}",
        schema.users_columns()
    );

    // 反面：真的把一張帶 role 的表改名成 users，那個欄位就該被認出來，否則變成漏報。
    let mut renamed_in = MigrationSchema::default();
    apply_migration_sql(
        &mut renamed_in,
        "CREATE TABLE staging_users (id UUID, role TEXT);\n\
         ALTER TABLE staging_users RENAME TO users;",
    );
    assert!(
        renamed_in.users_columns().contains("role"),
        "被改名成 users 的表帶著的 role 要認得：{:?}",
        renamed_in.users_columns()
    );
}

#[test]
fn conditional_alter_on_missing_table_records_no_column() {
    // `ALTER TABLE IF EXISTS users ADD COLUMN role text` 在 users 不存在時是 no-op，
    // 記下 `role` 會讓之後 `CREATE TABLE users (id)` 殘留一個資料庫裡沒有的欄位。
    let mut schema = MigrationSchema::default();
    apply_migration_sql(
        &mut schema,
        "ALTER TABLE IF EXISTS users ADD COLUMN role TEXT;\n\
         CREATE TABLE users (id BIGINT);",
    );
    assert!(
        !schema.users_columns().contains("role"),
        "來源不存在的條件式 ALTER 不該記錄欄位：{:?}",
        schema.users_columns()
    );

    // 對照：表存在時 `IF EXISTS` 的欄位變更照常生效。
    let mut exists = MigrationSchema::default();
    apply_migration_sql(
        &mut exists,
        "CREATE TABLE users (id BIGINT);\n\
         ALTER TABLE IF EXISTS users ADD COLUMN nickname TEXT;",
    );
    assert!(
        exists.users_columns().contains("nickname"),
        "表存在時欄位要記得：{:?}",
        exists.users_columns()
    );
}

#[test]
fn rust_string_escapes_are_decoded_before_classifying_sql() {
    // `"\x53ELECT …"` 傳給 SQLx 的是 `SELECT …`。不解碼時掃描器看到 `x53ELECT …`，
    // `looks_like_sql` 判定不是 SQL，整個字面值連同不存在的資料表一起放行。
    let schema = load_repo_schema();
    let escaped = r#"let _ = sqlx::query("\x53ELECT id FROM animal_export_records");"#;
    let (missing, _) = scan_source("x.rs", escaped, &schema);
    assert_eq!(
        missing.len(),
        1,
        "跳脫過的 SELECT 仍要被分類成 SQL 並查表：{missing:?}"
    );

    // `\u{…}` 同理。
    let unicode = r#"let _ = sqlx::query("\u{53}ELECT id FROM animal_export_records");"#;
    let (missing, _) = scan_source("x.rs", unicode, &schema);
    assert_eq!(missing.len(), 1, "`\\u{{…}}` 也要解碼：{missing:?}");
}

#[test]
fn cte_name_does_not_exempt_a_write_target() {
    // PostgreSQL 要求 `DELETE FROM` 的目標是真實 relation；同名 CTE 不算。
    let schema = load_repo_schema();
    let write = r#"let _ = sqlx::query("WITH obsolete AS (SELECT 1 AS id) DELETE FROM obsolete WHERE id = 1");"#;
    let (missing, _) = scan_source("x.rs", write, &schema);
    assert_eq!(
        missing.len(),
        1,
        "寫入目標不吃 CTE 豁免，應攔截：{missing:?}"
    );

    // 對照：讀取引用照樣豁免。
    let read =
        r#"let _ = sqlx::query("WITH obsolete AS (SELECT 1 AS id) SELECT * FROM obsolete");"#;
    let (missing, _) = scan_source("x.rs", read, &schema);
    assert!(missing.is_empty(), "CTE 的讀取引用不該誤報：{missing:?}");
}

#[test]
fn insert_target_alias_is_collected_for_users_columns() {
    // `INSERT INTO users AS u (…) … RETURNING u.role`：別名收集漏了 INSERT 目標時，
    // 限定寫法認不出 `u`，未限定檢查又因為 `.` 在前而略過——整條查詢什麼都不報。
    let schema = load_repo_schema();
    let bad = r#"let _ = sqlx::query("INSERT INTO users AS u (id) VALUES ($1) RETURNING u.role");"#;
    let (_, bad_cols) = scan_source("x.rs", bad, &schema);
    assert_eq!(
        bad_cols.len(),
        1,
        "INSERT 目標的別名要收集，`u.role` 應被攔截：{bad_cols:?}"
    );

    // 對照：同樣的別名寫法，取用真實欄位不該誤報。
    let ok = r#"let _ = sqlx::query("INSERT INTO users AS u (id) VALUES ($1) RETURNING u.id");"#;
    let (_, ok_cols) = scan_source("x.rs", ok, &schema);
    assert!(
        ok_cols.is_empty(),
        "`u.id` 是真實欄位，不該誤報：{ok_cols:?}"
    );
}

#[test]
fn misspelled_unqualified_pg_relation_is_reported() {
    // 未限定的 `pg_` 前綴原本整批豁免，於是拼錯的 catalog 名字在 migration 與
    // BUILTIN_RELATIONS 的查表之前就被放行。
    let schema = load_repo_schema();
    let (missing, _) = scan_source(
        "x.rs",
        r#"let _ = sqlx::query("SELECT pid FROM pg_stat_actvity WHERE state = $1");"#,
        &schema,
    );
    assert_eq!(
        missing.len(),
        1,
        "拼錯的 pg_ catalog 名字應被攔截：{missing:?}"
    );

    // 對照：拼對的 catalog relation，限定與未限定寫法都照樣放行
    // （下面每一條都是 `backend/src/` 現有的寫法）。
    for sql in [
        r#"let _ = sqlx::query("SELECT pid FROM pg_stat_activity WHERE state = $1");"#,
        r#"let _ = sqlx::query("SELECT relname FROM pg_catalog.pg_class WHERE oid = $1");"#,
        r#"let _ = sqlx::query("SELECT tablename FROM pg_tables WHERE schemaname = $1");"#,
        r#"let _ = sqlx::query("SELECT a.attname FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid");"#,
        r#"let _ = sqlx::query("SELECT c.relname FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid");"#,
        r#"let _ = sqlx::query("SELECT column_name FROM information_schema.columns WHERE table_name = $1");"#,
    ] {
        let (missing, _) = scan_source("x.rs", sql, &schema);
        assert!(
            missing.is_empty(),
            "已知 catalog relation 不該誤報：{sql}\n{missing:?}"
        );
    }
}

#[test]
fn fake_cfg_test_header_inside_raw_string_does_not_hide_production_sql() {
    // raw string 的**內容**可以剛好是 `#[cfg(test)]` 與 `mod example {` 兩行。
    // 舊版把它當成真的模組表頭，而且找閉合 `}` 時從該行重算語彙狀態、錯過 raw string
    // 的開頭，排除範圍一路延伸到檔尾——字串後面的生產 SQL 一行都不掃。
    let schema = load_repo_schema();
    let src = "pub fn template() -> &'static str {
    r#\"
#[cfg(test)]
mod example {
\"#
}

pub fn real() {
    let _ = sqlx::query(\"SELECT id FROM table_that_does_not_exist WHERE id = $1\");
}
";
    let (missing, _) = scan_source("repo.rs", src, &schema);
    assert_eq!(
        missing.len(),
        1,
        "raw string 裡的假模組表頭不該讓後面的生產 SQL 隱形：{missing:?}"
    );
    assert!(
        missing[0].contains("repo.rs:9"),
        "命中的應是真正的生產 SQL 那一行：{missing:?}"
    );
}

#[test]
fn production_sql_sharing_the_test_module_closing_line_is_still_scanned() {
    // 測試模組的閉合 `}` 與生產碼同行（`} pub fn after() {`）時，兩個大括號在逐行的
    // 淨變化裡互相抵銷，排除範圍會一路延伸到那個生產函式結束——整段生產 SQL 都不掃。
    let schema = load_repo_schema();
    let src = "#[cfg(test)]
mod tests {
    fn fixture() {
        let _ = \"INSERT INTO table_only_used_by_unit_tests (id) VALUES (1)\";
    }
} pub fn after() {
    let _ = sqlx::query(\"SELECT id FROM table_after_the_test_module WHERE id = $1\");
}
";
    let (missing, _) = scan_source("repo.rs", src, &schema);
    assert_eq!(
        missing.len(),
        1,
        "模組內的 fixture 要略過，閉合大括號之後的生產 SQL 要抓到：{missing:?}"
    );
    assert!(
        missing[0].contains("table_after_the_test_module"),
        "命中的應是生產 SQL：{missing:?}"
    );
    assert!(
        missing[0].contains("repo.rs:7"),
        "行號要與原始碼對齊：{missing:?}"
    );
}

#[test]
fn cte_from_another_query_literal_is_not_shared() {
    // PostgreSQL 不會把一條查詢的 CTE 分享給另一條。原本同檔案所有字面值的 CTE 名稱
    // 併成一池，於是 A 定義的 `inventory` 讓 B 的 `FROM inventory` 整個豁免；
    // 把 B 搬到另一個檔案就會被報告，SQL 與 schema 卻一模一樣。
    let schema = load_repo_schema();
    assert!(
        !schema.relations.contains("inventory"),
        "前提：migrations 沒有 inventory 這張表"
    );

    let separate = r###"
        let _ = sqlx::query(
            r#"WITH inventory AS (SELECT 1 AS n) SELECT n FROM inventory"#,
        );
        let _ = sqlx::query("SELECT n FROM inventory WHERE n = $1");
    "###;
    let (missing, _) = scan_source("x.rs", separate, &schema);
    assert_eq!(
        missing.len(),
        1,
        "獨立的字面值不該共用別條查詢的 CTE：{missing:?}"
    );
    assert!(missing[0].contains("inventory"), "{missing:?}");

    // 反面一：同一個字面值內定義並使用的 CTE 照樣放行。
    let same_query = r###"
        let _ = sqlx::query(
            r#"WITH inventory AS (SELECT 1 AS n) SELECT n FROM inventory"#,
        );
    "###;
    let (missing, _) = scan_source("x.rs", same_query, &schema);
    assert!(missing.is_empty(), "同一條查詢內的 CTE 應放行：{missing:?}");

    // 反面二：Rust 層真的串成同一條查詢時仍要放行。`format!("{prefix} …")` 的插值是
    // 守衛唯一看得到的「這幾段屬於同一條查詢」的證據，包含只在組裝字面值裡被提到的
    // 尾段（`repositories/equipment.rs` 的 `count_tail` 就是這種寫法）。
    let composed = r###"
        const PREFIX_SQL: &str = r#"WITH inventory AS (SELECT 1 AS n)"#;
        let tail = "SELECT COUNT(*)::bigint AS cnt FROM inventory";
        let page = format!("{PREFIX_SQL} SELECT n FROM inventory ORDER BY n LIMIT $1");
        let count = format!("{PREFIX_SQL} {tail}");
    "###;
    let (missing, _) = scan_source("x.rs", composed, &schema);
    assert!(
        missing.is_empty(),
        "同一條查詢的組裝片段應共用 CTE：{missing:?}"
    );
}
