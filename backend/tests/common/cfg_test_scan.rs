//! 兩支靜態守衛（`sql_schema_guard`、`system_admin_role_code_guard`）共用：
//! 判斷 `backend/src/` 內哪些程式碼屬於單元測試、不是生產碼。
//!
//! 只做兩件事，其餘維持各守衛原樣：
//!
//! 1. [`test_mod_spans`]：找出每個「內嵌單元測試模組」**從屬性行到閉合 `}`** 的行範圍。
//!    只有 `#[cfg(test)]` 緊接的項目是 `mod xxx {`（內嵌模組）才算；
//!    掛在 `fn` / `impl` / `const` / `use` 上的 `#[cfg(test)]` 不算，
//!    否則它後面的生產程式碼會整段不被掃描。
//!    `#[cfg(test)] mod xxx;`（宣告到另一個檔案）同樣不算：
//!    宣告之後的程式碼仍是生產碼，測試內容在 `tests.rs`，由 [`is_test_only_file`] 排除。
//! 2. [`is_test_only_file`]：整檔都是測試的檔案（`tests.rs`，或位於 `tests/` 目錄下）。
//!
//! ## 為什麼回傳 span 而不是「生產碼終點」（CodeRabbit 於 #308 指出）
//!
//! 本函式原本叫 `production_end_line`，回傳的是測試模組的**起點**，
//! 兩支守衛的呼叫端卻把它當成生產碼的**終點**（截斷字串／`.take(n)`）。
//! 正式函式寫在 `#[cfg(test)] mod tests { … }` **後面**時（Rust 完全合法，
//! 模組不必擺在檔尾），那整段生產碼就一行都不掃，而守衛照樣全綠。
//! 改成回傳 span 之後，只跳過模組自己那幾行，模組前後的生產碼都照掃。
//!
//! ## 已知限制
//!
//! - `#[cfg(test)]` 與項目寫在同一行、且中間夾著其他屬性時（如
//!   `#[cfg(test)] #[allow(x)] mod t {`）不會被辨識為內嵌模組。目前 `backend/src/` 沒有這種寫法。
//! - 掛在 `impl` 區塊內單一方法上的 `#[cfg(test)]` 不截斷也不跳過（刻意：截斷會把該 `impl`
//!   後面的生產碼整段漏掉）。代價是該方法本身被當生產碼掃，其 fixture 可能誤報；
//!   目前 `backend/src/` 沒有在 test-only 方法裡寫出會觸發兩支守衛的字面值。
//! - 找閉合 `}` 的大括號計數會略過註解、`"…"`／`r#"…"#` 字串，以及 `'{'`／`'}'`／`'"'`
//!   這三個 char 字面值；其餘 char 字面值（如 `'\"'`）不特別處理，目前 `backend/src/` 沒有。

use std::ops::Range;

/// 每個內嵌單元測試模組佔用的行範圍（0 起算，半開區間 `[起, 迄)`）。
/// 起點是 `#[cfg(test)]` 那一行，迄點是閉合 `}` 的下一行。
pub fn test_mod_spans<S: AsRef<str>>(lines: &[S]) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let is_inline_mod = lines[i]
            .as_ref()
            .trim()
            .strip_prefix("#[cfg(test)]")
            .is_some_and(|rest| next_item_is_inline_mod(rest.trim(), lines, i + 1));
        if is_inline_mod {
            let end = inline_mod_end(lines, i);
            spans.push(i..end);
            i = end;
            continue;
        }
        i += 1;
    }
    spans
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

/// 從 `#[cfg(test)]` 那行往下數大括號，回傳模組閉合 `}` 的**下一行**索引。
/// 大括號沒配對（檔案在模組內就結束）時回傳 `lines.len()`，等於沿用舊的「掃到檔尾」行為。
fn inline_mod_end<S: AsRef<str>>(lines: &[S], start: usize) -> usize {
    let mut scan = CodeScan::default();
    let mut depth = 0i32;
    let mut opened = false;
    for (offset, line) in lines[start..].iter().enumerate() {
        let (delta, saw_open) = scan.brace_delta(line.as_ref());
        depth += delta;
        opened |= saw_open;
        if opened && depth <= 0 {
            return start + offset + 1;
        }
    }
    lines.len()
}

/// 跨行延續的語彙狀態：區塊註解深度、是否在一般字串內、是否在 raw string 內（記 `#` 數）。
#[derive(Default)]
struct CodeScan {
    block_comment: usize,
    in_string: bool,
    raw_hashes: Option<usize>,
}

impl CodeScan {
    /// 掃一行，回傳**程式碼位置上**的大括號淨變化，以及這行有沒有出現過 `{`。
    fn brace_delta(&mut self, line: &str) -> (i32, bool) {
        let b = line.as_bytes();
        let mut delta = 0i32;
        let mut saw_open = false;
        let mut i = 0usize;
        while i < b.len() {
            if self.block_comment > 0 {
                if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                    self.block_comment += 1;
                    i += 2;
                } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
                    self.block_comment -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if let Some(hashes) = self.raw_hashes {
                if b[i] == b'"' && (0..hashes).all(|m| b.get(i + 1 + m) == Some(&b'#')) {
                    self.raw_hashes = None;
                    i += 1 + hashes;
                } else {
                    i += 1;
                }
                continue;
            }
            if self.in_string {
                match b[i] {
                    b'\\' => i += 2,
                    b'"' => {
                        self.in_string = false;
                        i += 1;
                    }
                    _ => i += 1,
                }
                continue;
            }
            // 以下是程式碼位置。
            if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
                break; // 行註解到行尾
            }
            if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
                self.block_comment = 1;
                i += 2;
                continue;
            }
            // 只認會干擾本掃描的三個 char 字面值；其餘 `'` 可能是 lifetime，不動它。
            if b[i] == b'\''
                && matches!(b.get(i + 1), Some(b'{' | b'}' | b'"'))
                && b.get(i + 2) == Some(&b'\'')
            {
                i += 3;
                continue;
            }
            if let Some((hashes, after)) = raw_string_start(b, i) {
                self.raw_hashes = Some(hashes);
                i = after;
                continue;
            }
            match b[i] {
                b'"' => self.in_string = true,
                b'{' => {
                    delta += 1;
                    saw_open = true;
                }
                b'}' => delta -= 1,
                _ => {}
            }
            i += 1;
        }
        (delta, saw_open)
    }
}

/// `b[i]` 是否開啟一個 raw string（`r"`、`r#"…`、`br#"…`）；回傳 `(# 數, 字串內容起點)`。
fn raw_string_start(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let r_pos = match b[i] {
        b'r' => i,
        b'b' if b.get(i + 1) == Some(&b'r') => i + 1,
        _ => return None,
    };
    // 前一個字元是識別字字元時，這個 `r` 只是某個名字的一部分（如 `var"`）。
    if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') {
        return None;
    }
    let mut j = r_pos + 1;
    let mut hashes = 0usize;
    while b.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if b.get(j) == Some(&b'"') {
        Some((hashes, j + 1))
    } else {
        None
    }
}

// ── 回歸測試（兩支守衛各自的測試二進位都會跑一次） ──

#[test]
fn test_mod_span_ends_at_the_closing_brace() {
    let src = "fn before() {}
#[cfg(test)]
mod tests {
    fn fixture() {
        let _ = \"{ not a brace }\";
    }
}
fn after() {}
";
    let lines: Vec<&str> = src.lines().collect();
    assert_eq!(
        test_mod_spans(&lines),
        vec![1..7],
        "span 應只蓋住 #[cfg(test)] 到模組閉合 `}}`，第 8 行的 after() 仍是生產碼"
    );
}

#[test]
fn test_mod_spans_finds_every_inline_module() {
    let src = "#[cfg(test)]
mod a {
    fn x() {}
}
fn prod() {}
#[cfg(test)]
mod b {
    fn y() {}
}
";
    let lines: Vec<&str> = src.lines().collect();
    assert_eq!(test_mod_spans(&lines), vec![0..4, 5..9]);
}

#[test]
fn cfg_test_on_fn_or_mod_declaration_is_not_a_span() {
    let on_fn: Vec<&str> = "#[cfg(test)]\nfn helper() {}\nfn prod() {}\n"
        .lines()
        .collect();
    assert!(
        test_mod_spans(&on_fn).is_empty(),
        "掛在 fn 上的 #[cfg(test)] 不是內嵌模組"
    );
    let declared: Vec<&str> = "#[cfg(test)]\nmod tests;\nfn prod() {}\n".lines().collect();
    assert!(
        test_mod_spans(&declared).is_empty(),
        "`mod tests;` 只是宣告，測試內容不在本檔"
    );
}

#[test]
fn unclosed_test_mod_spans_to_end_of_file() {
    let lines: Vec<&str> = "#[cfg(test)]\nmod tests {\n    fn x() {}\n"
        .lines()
        .collect();
    assert_eq!(test_mod_spans(&lines), vec![0..3]);
}
