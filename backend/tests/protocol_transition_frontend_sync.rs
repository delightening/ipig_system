//! 守衛：前端 `allowedTransitions` 必須是後端 `can_change_status_to` 的子集。
//!
//! 前端多出來的選項，使用者看得到、點下去必定被後端拒絕。不需要資料庫。

use std::path::Path;

use erp_backend::models::ProtocolStatus;
use regex::Regex;

fn parse_status(raw: &str) -> ProtocolStatus {
    serde_json::from_value(serde_json::Value::String(raw.to_string()))
        .unwrap_or_else(|_| panic!("前端出現後端沒有的狀態：{raw}"))
}

#[test]
fn frontend_transitions_are_allowed_by_backend() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../frontend/src/pages/protocols/constants.ts");
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("讀不到 {}：{e}", path.display()));
    let table = source
        .split_once("export const allowedTransitions")
        .and_then(|(_, rest)| rest.split_once("= {"))
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .map(|(body, _)| body)
        .expect("找不到 allowedTransitions，若已改名或搬家請同步更新本測試");

    let row = Regex::new(r"(?m)^\s*([A-Z_]+):\s*\[([^\]]*)\]").expect("row regex");
    let item = Regex::new(r"'([A-Z_]+)'").expect("item regex");

    let mut rows = 0;
    let mut violations = Vec::new();
    for cap in row.captures_iter(table) {
        rows += 1;
        let from = parse_status(&cap[1]);
        for target in item.captures_iter(&cap[2]) {
            if !from.can_change_status_to(parse_status(&target[1])) {
                violations.push(format!("{} → {}", &cap[1], &target[1]));
            }
        }
    }
    assert_eq!(rows, 16, "應解析到 16 個狀態，解析規則可能已失效");
    assert!(
        violations.is_empty(),
        "前端提供了後端會拒絕的轉移：{violations:?}"
    );
}
