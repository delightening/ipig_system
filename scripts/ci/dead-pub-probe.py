#!/usr/bin/env python3
"""找出 backend 裡「標了 pub 卻沒有任何人用」的項目。

## 為什麼需要這支

rustc 的 `dead_code` 只管非 `pub` 的項目。backend 是 lib crate，`pub` 的東西在編譯器
眼中都算「可能有外部使用者」，所以一個 `pub fn` 即使全專案沒人呼叫也不會有任何警告。
2026-12 盤點時這樣累積了 90 個沒人用的 `pub` 項目。

## 怎麼找

把 crate 複製一份到暫存目錄，改造成「只有一個 binary 的 crate」再交給編譯器：

1. `lib.rs` 的內容當作新的 crate root；原本的 `main.rs` 變成它底下的一個模組。
2. `src/bin/*.rs` 每支也各自變成一個模組，root 的 `main` 逐一引用它們的 `main`，
   這樣只被維運工具用到的項目不會被誤報。
3. 所有 `pub` 改成 `pub(crate)`。沒有東西對外公開之後，`dead_code` 就看得到全部了。
4. `cargo check`，收集 `dead_code` 診斷。

再扣掉兩種不算數的情況：

- **欄位與 enum variant**：刪掉會改變序列化與資料庫對應，不屬於這支要管的範圍。
- **只被測試用到的項目**：整合測試（`tests/`）、fuzz、`#[cfg(test)]` 區塊不在這次編譯裡，
  所以改用名稱比對。名稱出現在那些地方的項目一律放過（寧可漏報，不要誤報）。

## 基準檔

`backend/dead-pub-baseline.txt` 記錄目前已知、刻意保留的項目（寫好但還沒接上的功能）。

- 出現基準檔以外的項目 → 失敗。處理方式三選一：刪掉、接上、或確認要保留後加進基準檔。
- 基準檔裡的項目已經不再是死碼 → 也失敗，請把那一行刪掉。基準只會變短。

## 用法

    python3 scripts/ci/dead-pub-probe.py                    # 檢查
    python3 scripts/ci/dead-pub-probe.py --update-baseline  # 以目前結果重寫基準檔
    python3 scripts/ci/dead-pub-probe.py --self-test        # 只測判定函式，不編譯

環境變數 `DEAD_PUB_TARGET_DIR` 可指定 cargo 的 target 目錄（CI 用它接上快取）。
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
BACKEND = REPO_ROOT / "backend"
BASELINE = BACKEND / "dead-pub-baseline.txt"
CRATE_IDENT = "erp_backend"

# 複製 crate 時略過的目錄：編譯用不到，而且可能很大。
COPY_IGNORE = shutil.ignore_patterns("target", "target-*", "tests", "fuzz", "uploads", ".git")

# `pub` 後面接空白、而且不是 `pub(...)` 的才改。`public`、`pub(crate)`、`pub(super)` 都不會動到。
PUB_RE = re.compile(r"\bpub(?=\s)(?!\s*\()")
IDENT_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# 診斷訊息開頭的種類字樣 → 基準檔裡用的單數名稱。沒列在這裡的種類（欄位、variant）不納管。
KINDS = {
    "function": "function",
    "functions": "function",
    "method": "method",
    "methods": "method",
    "associated function": "function",
    "associated functions": "function",
    "associated constant": "constant",
    "associated constants": "constant",
    "associated item": "item",
    "associated items": "item",
    "struct": "struct",
    "enum": "enum",
    "union": "union",
    "trait": "trait",
    "type alias": "type",
    "constant": "constant",
    "static": "static",
}
IGNORED_KINDS = ("field", "fields", "variant", "variants", "multiple fields", "multiple variants")
# 宣告關鍵字 → 種類。基準檔的種類以這張表為準（見 kind_from_declaration）。
DECLARATION_KINDS = {
    "fn": "function",
    "const": "constant",
    "static": "static",
    "struct": "struct",
    "enum": "enum",
    "union": "union",
    "trait": "trait",
    "type": "type",
}
DECLARATION_RE = re.compile(r"\b(" + "|".join(DECLARATION_KINDS) + r")\b")


def to_crate_visibility(source: str) -> str:
    """把 `pub` 改成 `pub(crate)`。已經有限定範圍的不動。"""
    return PUB_RE.sub("pub(crate)", source)


def to_module_source(source: str) -> str:
    """把一支 binary 的原始碼改成可以當模組用：crate 名稱換成 `crate`，`main` 開放給 root 引用。"""
    source = re.sub(rf"\b{CRATE_IDENT}::", "crate::", source)
    source = re.sub(rf"\buse {CRATE_IDENT}\b", "use crate", source)
    return re.sub(r"^(\s*)(async\s+)?fn main\(", r"\1pub(crate) \2fn main(", source, count=1, flags=re.M)


def strip_bin_tables(cargo_toml: str) -> str:
    """拿掉 `[[bin]]` 區段，讓 crate 只剩 `src/main.rs` 這一個 binary。

    不能用 `autobins = false`：那會連 `src/main.rs` 都不再被自動認成 binary。
    `src/bin/` 已經先改名，cargo 的自動探索找不到它。
    """
    kept, skipping = [], False
    for line in cargo_toml.splitlines():
        stripped = line.strip()
        if stripped.startswith("[["):
            skipping = stripped == "[[bin]]"
        elif stripped.startswith("["):
            skipping = False
        if not skipping:
            kept.append(line)
    return "\n".join(kept) + "\n"


def classify(message: str) -> str | None:
    """由診斷訊息判斷種類。回傳 None 表示不納管（欄位、variant 或不認得的訊息）。"""
    if message.startswith(IGNORED_KINDS):
        return None
    for prefix in sorted(KINDS, key=len, reverse=True):
        if message.startswith(prefix + " "):
            return KINDS[prefix]
    return None


def kind_from_declaration(prefix: str, fallback: str) -> str:
    """由名稱前面的宣告關鍵字判斷種類。

    不能直接用診斷訊息的字樣：rustc 會把同一個 impl 裡的死項目合併成一則訊息，字樣隨
    「同伴是誰」而變。同一個 `fn`，旁邊還有死的 `const` 時叫 associated items，那個
    `const` 被接上之後就改叫 associated functions。用訊息字樣當 key，會讓別人的修改
    把沒動過的項目變成「基準檔過期」。宣告關鍵字只跟項目自己有關。
    """
    keywords = DECLARATION_RE.findall(prefix)
    return DECLARATION_KINDS[keywords[-1]] if keywords else fallback


def entries_from_diagnostic(diag: dict, crate_root: Path) -> list[str]:
    """一則 `dead_code` 診斷可能一次點名好幾個項目（每個是一個 primary span）。"""
    if (diag.get("code") or {}).get("code") != "dead_code":
        return []
    message_kind = classify(diag.get("message", ""))
    if message_kind is None:
        return []
    out = []
    for span in diag.get("spans", []):
        if not span.get("is_primary") or not span.get("text"):
            continue
        line = span["text"][0]
        name = line["text"][line["highlight_start"] - 1 : line["highlight_end"] - 1]
        if not IDENT_RE.fullmatch(name):
            continue
        kind = kind_from_declaration(line["text"][: line["highlight_start"] - 1], message_kind)
        file_name = Path(span["file_name"])
        if file_name.is_absolute():
            file_name = file_name.relative_to(crate_root)
        out.append(f"{file_name.as_posix()}::{kind}::{name}")
    return out


def test_only_identifiers(backend: Path) -> set[str]:
    """不在這次編譯裡、但確實會用到 crate 的地方出現過的所有識別字。"""
    found: set[str] = set()
    for folder in ("tests", "fuzz", "benches"):
        root = backend / folder
        if root.is_dir():
            for path in root.rglob("*.rs"):
                found.update(IDENT_RE.findall(path.read_text(encoding="utf-8")))
    for path in (backend / "src").rglob("*.rs"):
        text = path.read_text(encoding="utf-8")
        marker = text.find("#[cfg(test)]")
        if marker != -1:
            found.update(IDENT_RE.findall(text[marker:]))
        if path.name == "tests.rs" or "tests" in path.parts:
            found.update(IDENT_RE.findall(text))
    return found


def compare(found: set[str], baseline: set[str]) -> tuple[list[str], list[str]]:
    """回傳（基準以外的新項目, 基準裡已不存在的項目）。"""
    return sorted(found - baseline), sorted(baseline - found)


def build_probe_crate(workdir: Path) -> Path:
    """在 workdir 底下建立改造過的 crate，回傳它的路徑。"""
    crate = workdir / "backend"
    shutil.copytree(BACKEND, crate, ignore=COPY_IGNORE)
    toolchain = REPO_ROOT / "rust-toolchain.toml"
    if toolchain.is_file():
        shutil.copy(toolchain, workdir / "rust-toolchain.toml")

    src = crate / "src"
    lib_source = (src / "lib.rs").read_text(encoding="utf-8")
    main_source = (src / "main.rs").read_text(encoding="utf-8")

    bins_dir = src / "bin"
    bin_modules = []
    if bins_dir.is_dir():
        probe_bins = src / "probe_bins"
        bins_dir.rename(probe_bins)
        for path in sorted(probe_bins.glob("*.rs")):
            path.write_text(to_module_source(path.read_text(encoding="utf-8")), encoding="utf-8")
            bin_modules.append(path.stem)

    (src / "probe_main.rs").write_text(to_module_source(main_source), encoding="utf-8")
    (src / "lib.rs").unlink()

    root = [lib_source, "\n// ───── 以下由 dead-pub-probe 產生 ─────\n", "mod probe_main;\n"]
    for name in bin_modules:
        root.append(f'#[path = "probe_bins/{name}.rs"]\nmod probe_bin_{name};\n')
    root.append("\nfn main() {\n    let _ = probe_main::main;\n")
    for name in bin_modules:
        root.append(f"    let _ = probe_bin_{name}::main;\n")
    root.append("}\n")
    (src / "main.rs").write_text("".join(root), encoding="utf-8")

    for path in src.rglob("*.rs"):
        path.write_text(to_crate_visibility(path.read_text(encoding="utf-8")), encoding="utf-8")

    cargo_toml = crate / "Cargo.toml"
    cargo_toml.write_text(strip_bin_tables(cargo_toml.read_text(encoding="utf-8")), encoding="utf-8")
    return crate


def run_cargo_check(crate: Path) -> list[dict]:
    env = dict(os.environ, SQLX_OFFLINE="true")
    target_dir = os.environ.get("DEAD_PUB_TARGET_DIR")
    if target_dir:
        env["CARGO_TARGET_DIR"] = target_dir
    command = ["cargo", "check", "--locked", "--bin", "erp-backend", "--message-format=json"]
    print(f"$ {' '.join(command)}  (in {crate})", flush=True)
    process = subprocess.run(command, cwd=crate, env=env, stdout=subprocess.PIPE, text=True)
    diagnostics, errors = [], []
    for line in process.stdout.splitlines():
        if not line.startswith("{"):
            continue
        record = json.loads(line)
        if record.get("reason") != "compiler-message":
            continue
        message = record["message"]
        if message.get("level") == "error":
            errors.append(message.get("rendered") or message.get("message", ""))
        diagnostics.append(message)
    if process.returncode != 0:
        print("\n".join(errors[:20]), file=sys.stderr)
        sys.exit(
            "探針 crate 編譯失敗。這通常代表 main.rs、lib.rs 或某支 bin 的寫法變了，"
            "探針的改造步驟需要跟著調整（見本檔開頭的說明）。"
        )
    return diagnostics


def read_baseline() -> set[str]:
    if not BASELINE.is_file():
        return set()
    lines = BASELINE.read_text(encoding="utf-8").splitlines()
    return {line.strip() for line in lines if line.strip() and not line.startswith("#")}


BASELINE_HEADER = """\
# 已知、刻意保留的「pub 但沒人用」項目。由 scripts/ci/dead-pub-probe.py 維護。
#
# 這裡列的是寫好但還沒接上的功能，不是可以隨意增加的豁免清單。
# 這個檔只會變短：把項目接上或刪掉之後，請把對應的那一行拿掉。
# 格式：<相對於 backend/ 的路徑>::<種類>::<名稱>（種類取自宣告關鍵字，fn 一律記成 function）
"""


def write_baseline(entries: set[str]) -> None:
    BASELINE.write_text(BASELINE_HEADER + "".join(f"{entry}\n" for entry in sorted(entries)), encoding="utf-8")


def probe() -> set[str]:
    with tempfile.TemporaryDirectory(prefix="dead-pub-probe-") as tmp:
        crate = build_probe_crate(Path(tmp))
        diagnostics = run_cargo_check(crate)
        entries: set[str] = set()
        for diag in diagnostics:
            entries.update(entries_from_diagnostic(diag, crate))
    used_by_tests = test_only_identifiers(BACKEND)
    return {entry for entry in entries if entry.rsplit("::", 1)[1] not in used_by_tests}


def self_test() -> None:
    assert to_crate_visibility("pub fn a() {}") == "pub(crate) fn a() {}"
    assert to_crate_visibility("pub(crate) fn a() {}") == "pub(crate) fn a() {}"
    assert to_crate_visibility("pub(super) struct S(pub u8);") == "pub(super) struct S(pub(crate) u8);"
    assert to_crate_visibility("let public = 1; // republish") == "let public = 1; // republish"
    assert to_crate_visibility("pub\nfn a() {}") == "pub(crate)\nfn a() {}"

    module = to_module_source("use erp_backend::{A, B};\n#[tokio::main]\nasync fn main() -> Result<()> {\n    erp_backend::x();\n}\n")
    assert "use crate::{A, B};" in module and "crate::x();" in module
    assert "pub(crate) async fn main() -> Result<()> {" in module
    assert "pub(crate) fn main() -> ExitCode {" in to_module_source("fn main() -> ExitCode {\n}\n")

    toml = '[package]\nname = "x"\n\n[dependencies]\na = "1"\n\n[[bin]]\nname = "b"\npath = "src/bin/b.rs"\n\n[features]\nf = []\n'
    stripped = strip_bin_tables(toml)
    assert "[[bin]]" not in stripped and "src/bin/b.rs" not in stripped
    assert "[package]" in stripped and "[features]" in stripped and 'a = "1"' in stripped

    assert classify("function `foo` is never used") == "function"
    assert classify("methods `a` and `b` are never used") == "method"
    assert classify("associated function `new` is never used") == "function"
    assert classify("struct `S` is never constructed") == "struct"
    assert classify("constant `C` is never used") == "constant"
    assert classify("type alias `T` is never used") == "type"
    assert classify("field `x` is never read") is None
    assert classify("variants `A` and `B` are never constructed") is None
    assert classify("multiple fields are never read") is None
    assert classify("something rustc starts saying next year") is None

    assert kind_from_declaration("    pub(crate) async fn ", "item") == "function"
    assert kind_from_declaration("    pub(crate) const ", "item") == "constant"
    assert kind_from_declaration("    pub(crate) const fn ", "item") == "function"
    assert kind_from_declaration("pub(crate) struct ", "function") == "struct"
    assert kind_from_declaration("    ", "method") == "method"

    def span(name: str, primary: bool = True, declaration: str = "fn") -> dict:
        text = f"    pub(crate) {declaration} {name}() {{}}"
        start = text.rindex(name) + 1
        return {
            "is_primary": primary,
            "file_name": "src/services/x.rs",
            "text": [{"text": text, "highlight_start": start, "highlight_end": start + len(name)}],
        }

    diag = {"code": {"code": "dead_code"}, "message": "methods `a` and `b` are never used", "spans": [span("a"), span("b"), span("ctx", primary=False)]}
    assert entries_from_diagnostic(diag, Path("/tmp")) == ["src/services/x.rs::function::a", "src/services/x.rs::function::b"]
    # 同一個項目，不管 rustc 把它跟誰合併成一則訊息，key 都要一樣。
    grouped = {**diag, "message": "associated items `LIMIT` and `a` are never used", "spans": [span("LIMIT", declaration="const"), span("a")]}
    alone = {**diag, "message": "associated function `a` is never used", "spans": [span("a")]}
    assert entries_from_diagnostic(grouped, Path("/tmp")) == ["src/services/x.rs::constant::LIMIT", "src/services/x.rs::function::a"]
    assert entries_from_diagnostic(alone, Path("/tmp")) == ["src/services/x.rs::function::a"]
    assert entries_from_diagnostic({**diag, "code": {"code": "unused_imports"}}, Path("/tmp")) == []
    assert entries_from_diagnostic({**diag, "message": "fields `a` and `b` are never read"}, Path("/tmp")) == []

    assert compare({"a", "b"}, {"b", "c"}) == (["a"], ["c"])
    assert compare({"a"}, {"a"}) == ([], [])
    print("self-test 通過")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--update-baseline", action="store_true", help="以目前結果重寫基準檔")
    parser.add_argument("--self-test", action="store_true", help="只測判定函式，不編譯")
    args = parser.parse_args()

    self_test()
    if args.self_test:
        return

    found = probe()
    if args.update_baseline:
        write_baseline(found)
        print(f"已寫入 {BASELINE.relative_to(REPO_ROOT)}（{len(found)} 項）")
        return

    new, stale = compare(found, read_baseline())
    print(f"探針找到 {len(found)} 項，基準檔 {len(read_baseline())} 項")
    if new:
        print("\n❌ 下列項目標了 pub，但沒有任何地方用到：")
        for entry in new:
            print(f"  + {entry}")
        print(
            "\n處理方式三選一：\n"
            "  1. 沒有要用 → 刪掉\n"
            "  2. 應該要有人呼叫 → 接上\n"
            "  3. 確定要先留著 → 加進 backend/dead-pub-baseline.txt，並在 PR 說明原因"
        )
    if stale:
        print("\n❌ 基準檔裡下列項目已經不是死碼（被接上或被刪掉了），請把這幾行拿掉：")
        for entry in stale:
            print(f"  - {entry}")
    if new or stale:
        sys.exit(1)
    print("✅ 沒有基準檔以外的 pub 死碼")


if __name__ == "__main__":
    main()
