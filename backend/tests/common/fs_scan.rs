//! 兩支靜態守衛（`sql_schema_guard`、`system_admin_role_code_guard`）共用：
//! 列舉要掃描的檔案，且**任何列舉錯誤都往上傳**。
//!
//! ## 為什麼不能吞錯（CodeRabbit 於 #308 指出，三處同一個形狀）
//!
//! 原本兩支守衛各有一份走訪：`let Ok(entries) = fs::read_dir(dir) else { return; }`
//! 再接 `entries.flatten()`。目錄讀不到、或某一筆 entry 取不到時都**靜默跳過整個子樹**，
//! 而呼叫端的「掃到的檔案非空」檢查照樣通過——守衛在**部分掃描**下回報全綠。
//! 讀檔那層的錯誤處理也抓不到它：漏掉的檔案根本沒進清單，不會被讀。
//!
//! migrations 的列舉同理但後果不同：漏掉的 migration 若 `DROP` 了某張表，
//! 守衛會誤留該表，於是引用已刪除表的過期查詢被放行。
//!
//! 所以錯誤一律往上傳，訊息帶受影響的路徑——才看得出是「哪一段沒掃到」。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// 把一個目錄的 entry 迭代結果收成路徑清單；**任何一筆錯誤都讓整個列舉失敗**。
///
/// 吃 iterator 而不是直接吃目錄是為了可測：`DirEntry` 無法在測試裡偽造，
/// 而逐筆 `Err` 的處理正是 `flatten()` 吞掉的那一半。
pub fn collect_paths<I>(dir: &Path, entries: I) -> Result<Vec<PathBuf>, String>
where
    I: IntoIterator<Item = io::Result<PathBuf>>,
{
    entries
        .into_iter()
        .map(|entry| entry.map_err(|e| format!("列舉 {} 的項目失敗：{e}", dir.display())))
        .collect()
}

/// 列出一個目錄下所有項目的路徑（不遞迴）。
pub fn read_dir_paths(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("讀取目錄 {} 失敗：{e}", dir.display()))?;
    collect_paths(dir, entries.map(|entry| entry.map(|e| e.path())))
}

/// 遞迴蒐集 `dir` 底下所有 `.rs` 檔；任一層列舉失敗就整個失敗。
///
/// 用 [`fs::metadata`]（跟隨 symlink）而不是 `Path::is_dir()`：後者在取不到 metadata 時
/// 回 `false`，於是一個讀不到的子目錄會被當成「不是 .rs 的檔案」靜默略過。
pub fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for path in read_dir_paths(dir)? {
        let meta = fs::metadata(&path)
            .map_err(|e| format!("讀取 {} 的 metadata 失敗：{e}", path.display()))?;
        if meta.is_dir() {
            collect_rust_files(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
    Ok(())
}

// ── 回歸測試（兩支守衛各自的測試二進位都會跑一次） ──

#[test]
fn collect_paths_propagates_per_entry_errors() {
    let dir = Path::new("backend/src/services");
    assert_eq!(
        collect_paths(
            dir,
            vec![Ok(PathBuf::from("a.rs")), Ok(PathBuf::from("b.rs"))]
        )
        .expect("全部 Ok 時應正常收齊"),
        vec![PathBuf::from("a.rs"), PathBuf::from("b.rs")]
    );

    // 舊版的 `entries.flatten()` 會回傳 `[a.rs, b.rs]`——漏掉的那一筆無聲消失。
    let err = collect_paths(
        dir,
        vec![
            Ok(PathBuf::from("a.rs")),
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "boom")),
            Ok(PathBuf::from("b.rs")),
        ],
    )
    .expect_err("逐筆錯誤必須往上傳，不能只回傳讀得到的那幾筆");
    assert!(
        err.contains("backend/src/services"),
        "錯誤訊息要帶受影響的路徑，否則看不出哪一段沒掃到：{err}"
    );
}

#[test]
fn collect_rust_files_fails_on_unreadable_directory() {
    // 舊版是 `let Ok(entries) = read_dir(dir) else { return; }`：讀不到就靜默回傳空清單，
    // 呼叫端的「非空」檢查靠其他子樹補滿，於是部分掃描看起來是全綠。
    let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("__no_such_dir_for_guard_test__");
    let mut out = Vec::new();
    let err = collect_rust_files(&missing, &mut out)
        .expect_err("讀不到的目錄必須回報錯誤，不能靜默略過整個子樹");
    assert!(err.contains("__no_such_dir_for_guard_test__"), "{err}");
    assert!(out.is_empty());
}

#[test]
fn collect_rust_files_walks_subdirectories() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    collect_rust_files(&src, &mut out).expect("backend/src 應可完整列舉");
    assert!(
        out.iter().any(|p| p.ends_with("main.rs")),
        "應掃到頂層 main.rs"
    );
    assert!(
        out.iter().any(|p| p.ends_with("services/user.rs")),
        "應遞迴進子目錄（services/user.rs）"
    );
}
