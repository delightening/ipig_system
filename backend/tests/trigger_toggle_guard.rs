//! 零資料庫靜態守衛：強制所有切換 DB trigger 的測試走共用單一交易 helper 並標註 `#[serial]`。
//!
//! ## 防範的真實歷史問題
//!
//! - `ec4931b`（PR #278）：`tests/api_audit_r26.rs` 有兩支切換 `trg_user_activity_logs_immutable`
//!   的測試漏標 `#[serial]`，與其他測試平行執行時發生競態。
//! - `9d9cc61`（PR #291）：`tests/api_audit_default_v3.rs` 以三條獨立 SQL 執行
//!   `DISABLE TRIGGER` / `UPDATE` / `ENABLE TRIGGER`——中間一旦 panic，共用測試庫的 immutable
//!   trigger 就會永遠停在停用狀態；同問題也殘留在 `tests/api_audit_r26.rs` 的兩支既有測試。
//!
//! 本守衛強制兩條規則：
//! 1. 除了 `tests/common/mod.rs` 的共用交易 helper 外，禁止在任何 `backend/src/` 或 `backend/tests/`
//!    直接撰寫 `DISABLE TRIGGER` / `ENABLE TRIGGER`。
//! 2. 任何直接或間接呼叫 `with_audit_immutable_trigger_disabled`（或切換 trigger）的 `#[test]` /
//!    `#[tokio::test]` 測試函式，都必須標註 `#[serial]`。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const HELPER_NAME: &str = "with_audit_immutable_trigger_disabled";
const ALLOWED_HELPER_REL_PATH: &str = "tests/common/mod.rs";
const SELF_REL_PATH: &str = "tests/trigger_toggle_guard.rs";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

/// 剝除 `//` 與可巢狀的 `/* ... */` 註解，保留字串字面值與行數（以換行對齊行號）。
fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_str = false;

    while i < b.len() {
        if depth > 0 {
            if b[i] == b'\n' {
                out.push('\n');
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
            continue;
        }
        if in_str {
            if b[i] == b'\\' && i + 1 < b.len() {
                let c1 = b[i] as char;
                let c2 = b[i + 1] as char;
                out.push(c1);
                out.push(c2);
                i += 2;
                continue;
            }
            if b[i] == b'"' {
                in_str = false;
                out.push('"');
                i += 1;
                continue;
            }
            let ch = src[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b[i] == b'"' {
            in_str = true;
            out.push('"');
            i += 1;
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            depth = 1;
            i += 2;
            continue;
        }
        let ch = src[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 不分大小寫且忽略多重空白檢查是否含 `DISABLE TRIGGER` 或 `ENABLE TRIGGER`。
fn contains_raw_trigger_toggle(code: &str) -> bool {
    let words: Vec<String> = code
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    words
        .windows(2)
        .any(|w| (w[0] == "disable" || w[0] == "enable") && w[1] == "trigger")
}

/// 回傳檔案中所有違規的原始 `DISABLE TRIGGER` / `ENABLE TRIGGER` 行。
fn raw_trigger_toggle_violations(rel: &str, src: &str) -> Vec<String> {
    if rel == ALLOWED_HELPER_REL_PATH || rel == SELF_REL_PATH {
        return Vec::new();
    }
    let stripped = strip_comments(src);
    let mut violations = Vec::new();
    for (idx, line) in stripped.lines().enumerate() {
        if contains_raw_trigger_toggle(line) {
            violations.push(format!("{rel}:{}  {}", idx + 1, line.trim()));
        }
    }
    // 跨行寫法（例如 `DISABLE\n TRIGGER`）
    if violations.is_empty() && contains_raw_trigger_toggle(&stripped) {
        violations.push(format!("{rel}:1  (multi-line DISABLE/ENABLE TRIGGER)"));
    }
    violations
}

#[derive(Debug)]
struct ParsedFn {
    name: String,
    line: usize,
    is_test: bool,
    is_serial: bool,
    body: String,
}

/// 擷取檔案中的函式定義（名稱、行號、是否有 `#[test]`/`#[tokio::test]`、是否有 `#[serial]`、函式主體）。
fn parse_functions(src: &str) -> Vec<ParsedFn> {
    let stripped = strip_comments(src);
    let lines: Vec<&str> = stripped.lines().collect();
    let mut fns = Vec::new();
    let mut i = 0usize;
    let mut pending_attrs: Vec<String> = Vec::new();

    while i < lines.len() {
        let trimmed = lines[i].trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with("#[") {
            pending_attrs.push(trimmed.to_string());
            i += 1;
            continue;
        }
        if let Some(name) = extract_fn_name(trimmed) {
            let fn_line = i + 1;
            let is_test = pending_attrs.iter().any(|a| {
                a.contains("#[test]") || a.contains("tokio::test") || a.contains("sqlx::test")
            });
            let is_serial = pending_attrs.iter().any(|a| {
                a.contains("#[serial]")
                    || a.contains("#[serial(")
                    || a.contains("serial_test::serial")
            });
            pending_attrs.clear();

            // 收集整個函式區塊 `{ ... }`（忽略字串內的大括號）
            let mut body = String::new();
            let mut brace_depth = 0i32;
            let mut seen_open = false;
            let mut j = i;
            while j < lines.len() {
                let l = lines[j];
                body.push_str(l);
                body.push('\n');
                let mut in_str = false;
                let bytes = l.as_bytes();
                let mut k = 0usize;
                while k < bytes.len() {
                    if in_str {
                        if bytes[k] == b'\\' {
                            k += 2;
                            continue;
                        }
                        if bytes[k] == b'"' {
                            in_str = false;
                        }
                    } else if bytes[k] == b'"' {
                        in_str = true;
                    } else if bytes[k] == b'{' {
                        brace_depth += 1;
                        seen_open = true;
                    } else if bytes[k] == b'}' {
                        brace_depth -= 1;
                    }
                    k += 1;
                }
                j += 1;
                if seen_open && brace_depth <= 0 {
                    break;
                }
            }
            fns.push(ParsedFn {
                name,
                line: fn_line,
                is_test,
                is_serial,
                body,
            });
            i = j;
            continue;
        }

        // 非屬性也非函式宣告（例如 `struct`、`const`、`use`），清空暫存屬性
        pending_attrs.clear();
        i += 1;
    }
    fns
}

fn extract_fn_name(line: &str) -> Option<String> {
    // 支援 `fn foo(`, `async fn foo(`, `pub async fn foo<T>(`, `pub(crate) fn foo(`
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i + 2 < bytes.len() {
        let is_fn_kw = bytes[i] == b'f'
            && bytes[i + 1] == b'n'
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
            && bytes[i + 2].is_ascii_whitespace();
        if is_fn_kw {
            // 只接受行首到 `fn` 之間只有修飾字（pub / pub(...) / async / unsafe / const / extern）
            let prefix = line[..i].trim();
            let valid_prefix = prefix.is_empty()
                || prefix.split_whitespace().all(|tok| {
                    matches!(tok, "pub" | "async" | "unsafe" | "const" | "extern")
                        || tok.starts_with("pub(")
                });
            if !valid_prefix {
                return None;
            }
            let rest = line[i + 2..].trim_start();
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
        i += 1;
    }
    None
}

/// 檢查程式碼中是否以函式呼叫形式呼叫 `callee(`（含單字邊界，避免子字串誤判）。
fn calls_ident(body: &str, callee: &str) -> bool {
    let bytes = body.as_bytes();
    let target = callee.as_bytes();
    if target.is_empty() || bytes.len() < target.len() + 1 {
        return false;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut i = 0usize;
    while i + target.len() <= bytes.len() {
        if &bytes[i..i + target.len()] == target {
            let before_ok = i == 0 || !is_word(bytes[i - 1]);
            let mut after = i + target.len();
            while after < bytes.len() && bytes[after].is_ascii_whitespace() {
                after += 1;
            }
            // 支援 `callee(` 或 `callee::<...>`
            let is_call = after < bytes.len()
                && (bytes[after] == b'('
                    || (bytes[after] == b':' && bytes.get(after + 1) == Some(&b':')));
            if before_ok && is_call {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// 找出檔案內直接或間接切換 DB trigger 卻未標註 `#[serial]` 的測試函式。
fn missing_serial_violations(rel: &str, src: &str) -> Vec<String> {
    let fns = parse_functions(src);
    let mut toggles: HashSet<String> = HashSet::new();

    for f in &fns {
        if calls_ident(&f.body, HELPER_NAME) || contains_raw_trigger_toggle(&f.body) {
            toggles.insert(f.name.clone());
        }
    }

    // 遞移閉包：若函式 A 呼叫同檔內會切換 trigger 的 helper B，A 也視為會切換 trigger。
    let fn_bodies: HashMap<&str, &str> = fns
        .iter()
        .map(|f| (f.name.as_str(), f.body.as_str()))
        .collect();
    loop {
        let mut added = Vec::new();
        for f in &fns {
            if toggles.contains(&f.name) {
                continue;
            }
            let body = fn_bodies[f.name.as_str()];
            if toggles.iter().any(|callee| calls_ident(body, callee)) {
                added.push(f.name.clone());
            }
        }
        if added.is_empty() {
            break;
        }
        toggles.extend(added);
    }

    fns.iter()
        .filter(|f| f.is_test && toggles.contains(&f.name) && !f.is_serial)
        .map(|f| {
            format!(
                "{rel}:{}  `{}` 切換了 DB trigger 卻缺少 `#[serial]`",
                f.line, f.name
            )
        })
        .collect()
}

#[test]
fn no_raw_trigger_toggle_outside_common_helper() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    assert!(!files.is_empty(), "沒掃到任何 .rs，路徑設定有問題");

    let mut offenders = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(src) = fs::read_to_string(path) else {
            continue;
        };
        offenders.extend(raw_trigger_toggle_violations(&rel, &src));
    }

    assert!(
        offenders.is_empty(),
        "以下位置直接寫了 `DISABLE TRIGGER` / `ENABLE TRIGGER`（非共用交易 helper）：\n{}\n\n\
         修法：改用 `common::{HELPER_NAME}(&pool, |mut tx| async move {{ ...; tx }}).await`，\n\
         確保停用、寫入、重啟在同一交易內完成，失敗或 panic 時自動回滾不污染共用測試庫，\n\
         並在測試函式上標註 `#[serial]`。",
        offenders.join("\n")
    );
}

#[test]
fn every_test_toggling_triggers_must_be_serial() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("tests"), &mut files);

    let mut offenders = Vec::new();
    for path in &files {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with("tests/common/") || rel == SELF_REL_PATH {
            continue;
        }
        let Ok(src) = fs::read_to_string(path) else {
            continue;
        };
        offenders.extend(missing_serial_violations(&rel, &src));
    }

    assert!(
        offenders.is_empty(),
        "以下測試會直接或間接切換 DB trigger 卻未標註 `#[serial]`（平行執行會造成競態）：\n{}\n\n\
         修法：在該測試函式加上 `#[serial]`（`use serial_test::serial;`）。",
        offenders.join("\n")
    );
}

// ── 守衛自我測試（重現真實歷史問題） ──

#[test]
fn catches_9d9cc61_raw_non_transactional_trigger_toggle() {
    let src = r#"
        async fn tamper_with(app: &TestApp) {
            sqlx::query("ALTER TABLE user_activity_logs DISABLE TRIGGER trg_user_activity_logs_immutable")
                .execute(&app.db_pool).await.unwrap();
            sqlx::query("ALTER TABLE user_activity_logs ENABLE TRIGGER trg_user_activity_logs_immutable")
                .execute(&app.db_pool).await.unwrap();
        }
    "#;
    let v = raw_trigger_toggle_violations("tests/api_audit_default_v3.rs", src);
    assert_eq!(v.len(), 2, "應抓到 DISABLE 與 ENABLE 兩處。實際：{v:?}");
}

#[test]
fn catches_ec4931b_missing_serial_both_direct_and_indirect() {
    let src = r#"
        async fn low_level(pool: &PgPool) {
            common::with_audit_immutable_trigger_disabled(pool, |tx| async move { tx }).await;
        }

        async fn mid_level(pool: &PgPool) {
            low_level(pool).await;
        }

        #[tokio::test]
        async fn missing_serial_indirect() {
            mid_level(&pool).await;
        }

        #[tokio::test]
        async fn missing_serial_direct() {
            common::with_audit_immutable_trigger_disabled(&pool, |tx| async move { tx }).await;
        }

        #[tokio::test]
        #[serial]
        async fn properly_serialized() {
            mid_level(&pool).await;
        }

        #[tokio::test]
        async fn unrelated_test() {
            let _ = 1 + 1;
        }
    "#;
    let v = missing_serial_violations("tests/api_audit_r26.rs", src);
    assert_eq!(
        v.len(),
        2,
        "應抓到直接與間接漏標 #[serial] 各 1 支。實際：{v:?}"
    );
    assert!(v.iter().any(|m| m.contains("missing_serial_indirect")));
    assert!(v.iter().any(|m| m.contains("missing_serial_direct")));
}

#[test]
fn ignores_comments_and_allows_common_helper() {
    let src = r#"
        // 說明：過去這裡寫過 ALTER TABLE user_activity_logs DISABLE TRIGGER ...
        /* ENABLE TRIGGER 註解不該觸發 */
        #[tokio::test]
        #[serial]
        async fn safe_test() {
            common::with_audit_immutable_trigger_disabled(&pool, |tx| async move { tx }).await;
        }
    "#;
    assert!(raw_trigger_toggle_violations("tests/safe.rs", src).is_empty());
    assert!(missing_serial_violations("tests/safe.rs", src).is_empty());
}
