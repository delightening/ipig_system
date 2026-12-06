//! 兩支靜態守衛（`sql_schema_guard`、`system_admin_role_code_guard`）共用：
//! 判斷 `backend/src/` 內哪些程式碼屬於單元測試、不是生產碼。
//!
//! 只做兩件事，其餘維持各守衛原樣：
//!
//! 1. [`production_end_line`]：找出「內嵌單元測試模組」的起點。
//!    只有 `#[cfg(test)]` 緊接的項目是 `mod xxx {`（內嵌模組）才算；
//!    掛在 `fn` / `impl` / `const` / `use` 上的 `#[cfg(test)]` 不截斷，
//!    否則它後面的生產程式碼會整段不被掃描。
//!    `#[cfg(test)] mod xxx;`（宣告到另一個檔案）同樣不截斷：
//!    宣告之後的程式碼仍是生產碼，測試內容在 `tests.rs`，由 [`is_test_only_file`] 排除。
//! 2. [`is_test_only_file`]：整檔都是測試的檔案（`tests.rs`，或位於 `tests/` 目錄下）。
//!
//! 已知限制：`#[cfg(test)]` 與項目寫在同一行、且中間夾著其他屬性時（如
//! `#[cfg(test)] #[allow(x)] mod t {`）不會被辨識為內嵌模組。目前 `backend/src/` 沒有這種寫法。

/// 回傳內嵌單元測試模組的起點行索引（0 起算）；沒有則回傳 `lines.len()`。
pub fn production_end_line<S: AsRef<str>>(lines: &[S]) -> usize {
    for (i, line) in lines.iter().enumerate() {
        let Some(rest) = line.as_ref().trim().strip_prefix("#[cfg(test)]") else {
            continue;
        };
        if next_item_is_inline_mod(rest.trim(), lines, i + 1) {
            return i;
        }
    }
    lines.len()
}

/// 整檔都是測試的檔案：檔名為 `tests.rs`，或路徑中有名為 `tests` 的目錄。
pub fn is_test_only_file(rel: &str) -> bool {
    rel.split('/')
        .any(|part| part == "tests" || part == "tests.rs")
}

/// `first` 是 `#[cfg(test)]` 同一行後面的文字；空白行、其他屬性、`//` 註解略過，
/// 取第一個真正的項目行，判斷它是不是 `mod xxx {`。
fn next_item_is_inline_mod<S: AsRef<str>>(first: &str, lines: &[S], next: usize) -> bool {
    let mut item = first;
    let mut j = next;
    while item.is_empty() || item.starts_with("#[") || item.starts_with("//") {
        let Some(line) = lines.get(j) else {
            return false;
        };
        item = line.as_ref().trim();
        j += 1;
    }

    // 略過可見性：`pub` / `pub(crate)` / `pub(super)`。
    if let Some(after) = item.strip_prefix("pub") {
        if after.starts_with(|c: char| c.is_whitespace() || c == '(') {
            let after = after.trim_start();
            item = match after.strip_prefix('(') {
                Some(inner) => inner.split_once(')').map_or("", |(_, tail)| tail),
                None => after,
            }
            .trim_start();
        }
    }

    let Some(after_mod) = item.strip_prefix("mod ") else {
        return false;
    };
    let after_name = after_mod
        .trim_start()
        .trim_start_matches(|c: char| c.is_alphanumeric() || c == '_')
        .trim_start();
    after_name.is_empty() || after_name.starts_with('{')
}
