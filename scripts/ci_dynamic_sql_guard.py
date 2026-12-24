#!/usr/bin/env python3
"""CI Guard：動態 SQL 必須逐處說明為什麼安全。

為什麼掃 `AssertSqlSafe`：sqlx 0.9 的 `query*()` 只收 `&'static str`，執行期組出來的
字串要包 `AssertSqlSafe` 才編得過。編譯器已經把動態 SQL 逼到這個入口，掃它不必猜
`format!` 怎麼換行（舊 guard 逐行 grep `format!(... SELECT`，多行寫法全部漏掉）。

另一個入口是 `QueryBuilder::new / push`，它收任何 `Display`，不受上述型別限制，
所以傳入非字面值時也要說明（綁使用者輸入請用 `push_bind`）。

規則：每一處的同一行或往上 5 行內，要有 `// SQL-SAFE: <理由>`。
既有未說明的數量記在 `dynamic_sql_baseline.json`，每檔只能減、不能增。

用法：
  python3 scripts/ci_dynamic_sql_guard.py            檢查（違規回 1）
  python3 scripts/ci_dynamic_sql_guard.py --update   補完理由後，把 baseline 往下調
"""
from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SRC = ROOT / "backend" / "src"
DEFAULT_BASELINE = ROOT / "scripts" / "dynamic_sql_baseline.json"

LOOKBACK = 5
REASON_RE = re.compile(r"//\s*SQL-SAFE:\s*\S")
ASSERT_RE = re.compile(r"\bAssertSqlSafe\s*\(")
# 改名匯入會讓上面的比對失效，直接禁止。
ALIAS_RE = re.compile(r"\bAssertSqlSafe\s+as\b")
BUILDER_NEW_RE = re.compile(r"\bQueryBuilder(?:::<[^>]*>)?::new\s*\(\s*")
BUILDER_VAR_RE = re.compile(
    r"\blet\s+mut\s+(\w+)\s*(?::[^=;]*QueryBuilder[^=;]*)?=\s*[\w:]*QueryBuilder"
    r"|\blet\s+mut\s+(\w+)\s*:[^=;]*QueryBuilder"
    r"|\b(\w+)\s*:\s*&mut\s+[\w:]*QueryBuilder"
)
LITERAL_RE = re.compile(r'r?#*"')


def blank_comments(text: str) -> str:
    """把整行註解換成空白（保留換行），避免說明文字被當成呼叫。"""
    return re.sub(r"(?m)^(\s*)//.*$", r"\1", text)


def find_sites(text: str) -> list[int]:
    """回傳需要說明的行號（1-based，已排除有 SQL-SAFE 理由者）。"""
    code = blank_comments(text)
    offsets = [m.start() for m in ASSERT_RE.finditer(code)]
    for m in BUILDER_NEW_RE.finditer(code):
        if not LITERAL_RE.match(code, m.end()):
            offsets.append(m.start())
    names = {n for m in BUILDER_VAR_RE.finditer(code) for n in m.groups() if n}
    if names:
        push = re.compile(r"\b(?:%s)\s*\.push\s*\(\s*" % "|".join(sorted(names)))
        for m in push.finditer(code):
            if not LITERAL_RE.match(code, m.end()):
                offsets.append(m.start())

    lines = text.splitlines()
    sites = []
    for offset in sorted(set(offsets)):
        line = code.count("\n", 0, offset) + 1
        window = lines[max(0, line - 1 - LOOKBACK) : line]
        if not any(REASON_RE.search(w) for w in window):
            sites.append(line)
    return sites


def scan(src: Path) -> tuple[dict[str, list[int]], list[str]]:
    files = sorted(src.rglob("*.rs"))
    if not files:
        sys.exit(f"::error::{src} 底下沒有 .rs 檔，路徑可能已改，拒絕回報通過")
    sites: dict[str, list[int]] = {}
    aliases = []
    for path in files:
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(src).as_posix()
        if ALIAS_RE.search(blank_comments(text)):
            aliases.append(rel)
        found = find_sites(text)
        if found:
            sites[rel] = found
    return sites, aliases


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--src", type=Path, default=DEFAULT_SRC)
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()

    sites, aliases = scan(args.src)
    baseline: dict[str, int] = (
        json.loads(args.baseline.read_text(encoding="utf-8")) if args.baseline.exists() else {}
    )
    failed = False
    for rel in aliases:
        print(f"::error::{rel}：AssertSqlSafe 不可改名匯入，會繞過本檢查")
        failed = True
    for rel, lines in sites.items():
        allowed = baseline.get(rel, 0)
        if len(lines) > allowed:
            print(f"::error::{rel}：{len(lines)} 處動態 SQL 沒有理由，上限 {allowed}（行 {lines}）")
            failed = True
    if failed:
        print("請在呼叫處上方加 `// SQL-SAFE: <動態片段來自哪裡、為何不含使用者輸入>`")
        print("使用者輸入一律用 .bind() / push_bind()")
        return 1

    current = {rel: len(lines) for rel, lines in sites.items()}
    total, limit = sum(current.values()), sum(baseline.values())
    if args.update:
        args.baseline.write_text(
            json.dumps(current, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        print(f"baseline 已更新：{limit} → {total}")
    elif current != baseline:
        print(f"::error::baseline 過鬆（{limit}，實際 {total}），請執行 --update 後一併提交")
        return 1
    print(f"✅ 動態 SQL 檢查通過（既有待補理由 {total} 處）")
    return 0


if __name__ == "__main__":
    sys.exit(main())
