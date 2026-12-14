//! 兩支靜態守衛（`sql_schema_guard`、`system_admin_role_code_guard`）共用：
//! 判斷 `backend/src/` 內哪些程式碼屬於單元測試、不是生產碼。
//!
//! 只做兩件事，其餘維持各守衛原樣：
//!
//! 1. [`blank_test_mods`]／[`test_mod_byte_spans`]：找出每個「內嵌單元測試模組」
//!    **從屬性行行首到閉合 `}`** 的位元組範圍。
//!    只有 `#[cfg(test)]` 緊接的項目是 `mod xxx {`（內嵌模組）才算；
//!    掛在 `fn` / `impl` / `const` / `use` 上的 `#[cfg(test)]` 不算，
//!    否則它後面的生產程式碼會整段不被掃描。
//!    `#[cfg(test)] mod xxx;`（宣告到另一個檔案）同樣不算：
//!    宣告之後的程式碼仍是生產碼，測試內容在 `tests.rs`，由 [`is_test_only_file`] 排除。
//! 2. [`is_test_only_file`]：整檔都是測試的檔案（`tests.rs`，或位於 `tests/` 目錄下）。
//!
//! ## 為什麼回傳範圍而不是「生產碼終點」（CodeRabbit 於 #308 指出）
//!
//! 本函式原本叫 `production_end_line`，回傳的是測試模組的**起點**，
//! 兩支守衛的呼叫端卻把它當成生產碼的**終點**（截斷字串／`.take(n)`）。
//! 正式函式寫在 `#[cfg(test)] mod tests { … }` **後面**時（Rust 完全合法，
//! 模組不必擺在檔尾），那整段生產碼就一行都不掃，而守衛照樣全綠。
//! 改成回傳範圍之後，只跳過模組自己那一段，模組前後的生產碼都照掃。
//!
//! ## 為什麼是位元組範圍而不是行範圍（CodeRabbit 於 #308 第二輪指出）
//!
//! 模組的閉合 `}` 可以跟生產碼同行（`} fn production() {`）。逐行計算大括號淨變化時
//! 這一行是 0，排除範圍於是一路延伸到那個生產函式結束——整段生產碼都不掃。
//! 現在改成**依 token 順序**找配對的 `}`，範圍到該位元組為止，同一行後面的生產碼照掃。
//!
//! ## 為什麼要從檔頭追語彙狀態（CodeRabbit 於 #308 第二輪指出）
//!
//! 多行 raw string 的**內容**可以剛好是 `#[cfg(test)]` 與 `mod example {` 兩行。
//! 舊版逐行比字串、找閉合 `}` 時又從該行重新開始算語彙狀態，於是把字串裡的假表頭
//! 當成真模組，而且因為錯過了 raw string 的開頭，範圍一路延伸到檔尾——
//! 字串後面的生產碼一行都不掃，兩支守衛照樣全綠。
//! 現在 [`test_mod_byte_spans`] 從檔案第一個位元組開始維護一份 [`CodeScan`]，
//! 只有「行首確實在程式碼狀態」的 `#[cfg(test)]` 才算表頭。
//!
//! ## 為什麼掃完一個模組要從閉合 `}` 之後接著看（CodeRabbit 於 #308 第二輪指出）
//!
//! `} #[cfg(test)] mod more_tests { … }` 是一行合法的 Rust。第一個模組的範圍在那個 `}`
//! 結束之後若直接跳到下一行，第二個表頭就永遠看不到，`more_tests` 的 fixture 會被
//! 兩支守衛當成生產碼違規。現在 [`test_mod_byte_spans`] 帶著「本行從第幾個位元組開始看」
//! 的游標，閉合 `}` 之後的表頭、生產碼都照常辨識。
//!
//! ## 已知限制
//!
//! - `#[cfg(test)]` 與項目寫在同一行、且中間夾著其他屬性時（如
//!   `#[cfg(test)] #[allow(x)] mod t {`）不會被辨識為內嵌模組。目前 `backend/src/` 沒有這種寫法。
//! - 掛在 `impl` 區塊內單一方法上的 `#[cfg(test)]` 不截斷也不跳過（刻意：截斷會把該 `impl`
//!   後面的生產碼整段漏掉）。代價是該方法本身被當生產碼掃，其 fixture 可能誤報；
//!   目前 `backend/src/` 沒有在 test-only 方法裡寫出會觸發兩支守衛的字面值。
//! - 大括號計數會略過註解、`"…"`／`r#"…"#` 字串，以及 `'{'`／`'}'`／`'"'`
//!   這三個 char 字面值；其餘 char 字面值（如 `'\"'`）不特別處理，目前 `backend/src/` 沒有。

use std::ops::Range;

/// 每個內嵌單元測試模組佔用的位元組範圍（半開區間 `[起, 迄)`）。
/// 起點是 `#[cfg(test)]` 那一行的行首，迄點是模組閉合 `}` 的下一個位元組。
/// 大括號沒配對（檔案在模組內就結束）時延伸到 `src.len()`，等於沿用舊的「掃到檔尾」行為。
pub fn test_mod_byte_spans(src: &str) -> Vec<Range<usize>> {
    let lines = line_offsets(src);
    let mut spans = Vec::new();
    let mut scan = CodeScan::default();
    let mut i = 0usize;
    // 這一行要從哪個位元組欄位開始看。上一個模組的閉合 `}` 之後，同一行可以再寫一個
    // `#[cfg(test)] mod more_tests { … }`，所以結束後要**從該位元組之後**接著看表頭，
    // 不能直接跳到下一行——否則第二個模組的 fixture 被當成生產碼
    //（CodeRabbit 於 #308 第二輪指出）。
    let mut col = 0usize;
    while i < lines.len() {
        let (start, text) = lines[i];
        let rest = &text[col..];
        // 行首必須確實在程式碼狀態：多行 raw string 的內容裡也可以寫出 `#[cfg(test)]`。
        let is_header = scan.in_code()
            && rest
                .trim()
                .strip_prefix("#[cfg(test)]")
                .is_some_and(|tail| next_item_is_inline_mod(tail.trim(), &lines, i + 1));
        if is_header {
            match find_mod_close(&mut scan, &lines, i, col) {
                Some((end_line, end_byte)) => {
                    spans.push(start + col..end_byte);
                    col = end_byte - lines[end_line].0;
                    i = end_line;
                }
                None => {
                    spans.push(start + col..src.len());
                    return spans;
                }
            }
            continue;
        }
        scan.scan_line(rest);
        i += 1;
        col = 0;
    }
    spans
}

/// 把每個內嵌單元測試模組佔用的位元組換成空白（`\n`／`\r` 原樣保留）。
///
/// 換成空白而不是刪掉：行號、行長與欄位位移都要跟原始碼對齊，違規訊息才指得到正確位置。
pub fn blank_test_mods(src: &str) -> String {
    let spans = test_mod_byte_spans(src);
    if spans.is_empty() {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len());
    for (at, ch) in src.char_indices() {
        if ch != '\n' && ch != '\r' && spans.iter().any(|span| span.contains(&at)) {
            for _ in 0..ch.len_utf8() {
                out.push(' ');
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 整檔都是測試的檔案：檔名為 `tests.rs`，或路徑中有名為 `tests` 的目錄。
pub fn is_test_only_file(rel: &str) -> bool {
    rel.split('/')
        .any(|part| part == "tests" || part == "tests.rs")
}

/// `(每行的起始位元組, 不含行尾換行的行內容)`。
fn line_offsets(src: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    for raw in src.split_inclusive('\n') {
        out.push((at, raw.trim_end_matches('\n').trim_end_matches('\r')));
        at += raw.len();
    }
    out
}

/// `first` 是 `#[cfg(test)]` 同一行後面的文字；空白行、其他屬性、`//` 註解略過，
/// 取第一個真正的項目行，判斷它是不是 `mod xxx {`。
fn next_item_is_inline_mod(first: &str, lines: &[(usize, &str)], next: usize) -> bool {
    let mut item = first;
    let mut j = next;
    while item.is_empty() || item.starts_with("#[") || item.starts_with("//") {
        let Some((_, line)) = lines.get(j) else {
            return false;
        };
        item = line.trim();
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
    // 模組名後面的第一個 token 決定一切：`{` 是內嵌模組，`;` 只是宣告到另一個檔案。
    // Rust 允許 `#[cfg(test)]`、`mod tests`、`;` 分三行寫；名字後面空白時必須往下
    // 找下一個非註解 token 才判斷得出來。把空白一律當成內嵌模組的話，
    // [`find_mod_close`] 會拿下一個生產函式的大括號當模組主體，那段生產碼整個不掃
    //（CodeRabbit 於 #308 第二輪指出）。
    match after_name.chars().next() {
        Some('{') => true,
        Some(_) => false,
        None => next_token_char(lines, j) == Some('{'),
    }
}

/// 從第 `j` 行起往下找第一個非空白、非 `//` 註解行的開頭字元。
fn next_token_char(lines: &[(usize, &str)], mut j: usize) -> Option<char> {
    loop {
        let (_, line) = lines.get(j)?;
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("//") {
            return trimmed.chars().next();
        }
        j += 1;
    }
}

/// 從 `#[cfg(test)]` 那行的第 `from` 個位元組開始往下找模組的閉合 `}`，
/// 回傳 `(該 `}` 所在的行索引, 該 `}` 之後的位元組位置)`。
///
/// ⚠️ 依 **token 順序**配對，不是逐行的淨變化。`} fn production() {` 這一行的淨變化是 0，
/// 逐行判斷會讓排除範圍一路延伸到那個生產函式結束（CodeRabbit 於 #308 指出）。
///
/// 找到配對就**停在該 `}` 之後**，`scan` 的語彙狀態也停在那裡：呼叫端要能從同一行的
/// 那個位置接著找下一個表頭（CodeRabbit 於 #308 第二輪指出）。沒找到則整行掃完，
/// 語彙狀態推進到行尾，後面的行才判斷得準。
fn find_mod_close(
    scan: &mut CodeScan,
    lines: &[(usize, &str)],
    start: usize,
    from: usize,
) -> Option<(usize, usize)> {
    let mut depth = 0i32;
    let mut opened = false;
    let mut col = from;
    for (idx, (offset, text)) in lines.iter().enumerate().skip(start) {
        let stopped = scan.scan_braces(text, col, |brace| {
            if brace == b'{' {
                depth += 1;
                opened = true;
                false
            } else {
                depth -= 1;
                opened && depth <= 0
            }
        });
        if let Some(after) = stopped {
            return Some((idx, offset + after));
        }
        col = 0;
    }
    None
}

/// 跨行延續的語彙狀態：區塊註解深度、是否在一般字串內、是否在 raw string 內（記 `#` 數）。
#[derive(Default)]
struct CodeScan {
    block_comment: usize,
    in_string: bool,
    raw_hashes: Option<usize>,
}

impl CodeScan {
    /// 目前是否停在程式碼位置（不在區塊註解、一般字串或 raw string 內）。
    fn in_code(&self) -> bool {
        self.block_comment == 0 && !self.in_string && self.raw_hashes.is_none()
    }

    /// 只推進語彙狀態，不關心大括號。
    fn scan_line(&mut self, line: &str) {
        let _ = self.scan_braces(line, 0, |_| false);
    }

    /// 掃一行的 `[from, 行尾)`，對**程式碼位置上**的每個大括號依出現順序呼叫 `on_brace`。
    /// `on_brace` 回傳 `true` 就立刻停下，回傳該大括號之後的位元組欄位；掃到行尾回 `None`。
    fn scan_braces<F>(&mut self, line: &str, from: usize, mut on_brace: F) -> Option<usize>
    where
        F: FnMut(u8) -> bool,
    {
        let b = line.as_bytes();
        let mut i = from;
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
                b'{' | b'}' if on_brace(b[i]) => return Some(i + 1),
                _ => {}
            }
            i += 1;
        }
        None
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
    let blanked = blank_test_mods(src);
    assert_eq!(blanked.len(), src.len(), "長度要一致，行號才對齊");
    assert!(blanked.contains("fn before() {}"), "模組之前的生產碼要留下");
    assert!(blanked.contains("fn after() {}"), "模組之後的生產碼要留下");
    assert!(
        !blanked.contains("fixture"),
        "模組內容要被清掉：\n{blanked}"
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
    assert_eq!(test_mod_byte_spans(src).len(), 2);
    let blanked = blank_test_mods(src);
    assert!(!blanked.contains("fn x()") && !blanked.contains("fn y()"));
    assert!(
        blanked.contains("fn prod() {}"),
        "兩個模組之間的生產碼要留下"
    );
}

#[test]
fn cfg_test_on_fn_or_mod_declaration_is_not_a_span() {
    assert!(
        test_mod_byte_spans("#[cfg(test)]\nfn helper() {}\nfn prod() {}\n").is_empty(),
        "掛在 fn 上的 #[cfg(test)] 不是內嵌模組"
    );
    assert!(
        test_mod_byte_spans("#[cfg(test)]\nmod tests;\nfn prod() {}\n").is_empty(),
        "`mod tests;` 只是宣告，測試內容不在本檔"
    );
}

#[test]
fn unclosed_test_mod_spans_to_end_of_file() {
    let src = "#[cfg(test)]\nmod tests {\n    fn x() {}\n";
    assert_eq!(test_mod_byte_spans(src), vec![0..src.len()]);
}

#[test]
fn fake_module_header_inside_raw_string_is_not_a_test_span() {
    // CodeRabbit 於 #308 指出：raw string 的**內容**可以是 `#[cfg(test)]` + `mod example {`。
    // 舊版把它當成真表頭，找閉合 `}` 時又從該行重算語彙狀態、錯過 raw string 的開頭，
    // 範圍於是一路延伸到檔尾——字串後面的生產碼一行都不掃。
    let src = "fn template() -> &'static str {
    r#\"
#[cfg(test)]
mod example {
\"#
}
#[cfg(test)]
mod tests {
    fn x() {}
}
fn after() {}
";
    let spans = test_mod_byte_spans(src);
    assert_eq!(spans.len(), 1, "只有真正的模組算一個範圍：{spans:?}");
    let blanked = blank_test_mods(src);
    assert!(
        blanked.contains("mod example {"),
        "raw string 的內容不是測試模組，不該被清掉：\n{blanked}"
    );
    assert!(
        blanked.contains("fn after() {}"),
        "假表頭後面的生產碼必須留下：\n{blanked}"
    );
    assert!(
        !blanked.contains("fn x()"),
        "真模組的內容要被清掉：\n{blanked}"
    );
}

#[test]
fn closing_brace_shared_with_production_code_ends_the_span() {
    // CodeRabbit 於 #308 指出：`} fn production() {` 這一行的大括號淨變化是 0，
    // 逐行判斷會讓排除範圍延伸到生產函式結束，整段生產碼都不掃。
    let src = "#[cfg(test)]
mod tests {
    fn fixture() {}
} fn production() {
    let _ = \"SELECT 1 FROM gone\";
}
";
    let blanked = blank_test_mods(src);
    assert_eq!(blanked.len(), src.len());
    assert!(
        !blanked.contains("fn fixture"),
        "模組內容要被清掉：\n{blanked}"
    );
    assert!(
        blanked.contains("fn production() {"),
        "閉合 `}}` 之後、同一行的生產碼要留下：\n{blanked}"
    );
    assert!(
        blanked.contains("SELECT 1 FROM gone"),
        "生產函式的內容要留下：\n{blanked}"
    );
}

// ── CodeRabbit 於 #308 第二輪指出的回歸測試 ──

#[test]
fn second_test_module_on_the_closing_line_is_also_a_span() {
    // 第一個模組的閉合 `}` 之後，同一行還可以再開一個測試模組。範圍結束後若跳到下一行，
    // 第二個表頭永遠看不到，`more_tests` 的 fixture 會被當成生產碼違規。
    let src = "#[cfg(test)]
mod tests {
    fn fixture_a() {}
} #[cfg(test)] mod more_tests { fn fixture_b() {} } fn tail() {}
fn after() {}
";
    let spans = test_mod_byte_spans(src);
    assert_eq!(
        spans.len(),
        2,
        "同一行上的第二個表頭也要算一個範圍：{spans:?}"
    );
    let blanked = blank_test_mods(src);
    assert_eq!(blanked.len(), src.len(), "長度要一致，行號才對齊");
    assert!(
        !blanked.contains("fixture_a") && !blanked.contains("fixture_b"),
        "兩個模組的內容都要被清掉：\n{blanked}"
    );
    assert!(
        blanked.contains("fn tail() {}"),
        "第二個模組閉合 `}}` 之後、同一行的生產碼要留下：\n{blanked}"
    );
    assert!(
        blanked.contains("fn after() {}"),
        "後面的生產碼要留下：\n{blanked}"
    );
}

#[test]
fn split_mod_declaration_with_semicolon_is_not_a_span() {
    // `#[cfg(test)]`、`mod tests`、`;` 分三行寫是合法的 Rust。名字後面是空的就當成內嵌模組，
    // `find_mod_close` 會拿下一個生產函式的大括號當模組主體，那段生產碼整個不掃。
    let declared = "#[cfg(test)]
mod tests
;
fn prod() {
    let _ = \"SELECT 1 FROM gone\";
}
";
    let spans = test_mod_byte_spans(declared);
    assert!(
        spans.is_empty(),
        "分行寫的 `mod tests;` 只是宣告，不是內嵌模組：{spans:?}"
    );
    assert!(
        blank_test_mods(declared).contains("SELECT 1 FROM gone"),
        "宣告之後的生產碼必須照掃"
    );

    // 對照：大括號寫在下一行仍然是內嵌模組。
    let inline = "#[cfg(test)]
mod tests
{
    fn x() {}
}
fn prod() {}
";
    assert_eq!(
        test_mod_byte_spans(inline).len(),
        1,
        "`{{` 寫在下一行仍是內嵌模組"
    );
    assert!(!blank_test_mods(inline).contains("fn x()"));
}
