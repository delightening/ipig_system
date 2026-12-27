#!/usr/bin/env bash
# deploy-prod.ps1 部署鎖的回歸測試：用假的 docker 與暫存 repo 執行真正的腳本。
# 需要 pwsh（GitHub 的 ubuntu runner 內建）。
set -euo pipefail

SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/deploy-prod.ps1"
WORK="$(mktemp -d)"
trap 'touch "$WORK/release"; wait 2>/dev/null || true; rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/programdata"
cat > "$WORK/bin/docker" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$DOCKER_LOG"
case "$*" in
  "compose config --services") printf 'api\nweb\noutbox-worker\ndb-backup\n' ;;
  *"ps --status running --services") echo db-backup ;;
  *" build "*)
    [ -z "${BUILD_FAIL:-}" ] || exit 1
    # 停在 build，直到測試放行（最多 60 秒），模擬部署進行中
    if [ -n "${HOLD_BUILD:-}" ]; then
      touch "$WORK/building"
      for _ in $(seq 600); do [ -e "$WORK/release" ] && break; sleep 0.1; done
    fi ;;
  inspect*) echo healthy ;;
esac
STUB
chmod +x "$WORK/bin/docker"
export WORK PATH="$WORK/bin:$PATH" ProgramData="$WORK/programdata"

# 兩份獨立的 checkout：鎖必須跨目錄生效
for c in a b; do
  git init -q -b main "$WORK/$c"
  git -C "$WORK/$c" -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m init
done

deploy() { # deploy <checkout> <log 名稱> [參數...]
  local dir="$1" log="$2"; shift 2
  (cd "$WORK/$dir" && DOCKER_LOG="$WORK/$log.docker" pwsh -NoProfile -File "$SRC" -SkipPull -NonInteractive "$@") \
    > "$WORK/$log.out" 2>&1
}
fail() { echo "::error::$1"; tail -n 40 "$WORK"/*.out; exit 1; }
expect() { # expect <說明> <預期 exit code> <實際>
  [ "$2" = "$3" ] || fail "$1：預期 exit $2，實際 $3"
  echo "✅ $1"
}

HOLD_BUILD=1 deploy a first & first=$!
for _ in $(seq 300); do [ -e "$WORK/building" ] && break; sleep 0.1; done
[ -e "$WORK/building" ] || fail "第一個部署沒有進到 build"

rc=0; deploy b second || rc=$?
expect "部署進行中，另一個 checkout 的部署被擋下" 3 "$rc"
! grep -qE 'build|exec|up -d' "$WORK/second.docker" || fail "被擋下的部署仍動了 docker"
grep -q '執行者' "$WORK/second.out" || fail "沒有顯示目前是誰在部署"

rc=0; deploy b dryrun -DryRun || rc=$?
expect "DryRun 不受鎖影響" 0 "$rc"

touch "$WORK/release"
rc=0; wait "$first" || rc=$?
expect "第一個部署正常完成" 0 "$rc"

# 同一個 PowerShell 行程連續呼叫（互動視窗與 watcher 的用法）：exit 之後鎖必須已釋放
rc=0
(cd "$WORK/b" && DOCKER_LOG="$WORK/same.docker" BUILD_FAIL=1 pwsh -NoProfile -Command \
  "& '$SRC' -SkipPull -NonInteractive; if (\$LASTEXITCODE -ne 1) { exit 90 }
   \$env:BUILD_FAIL=''; & '$SRC' -SkipPull -NonInteractive; exit \$LASTEXITCODE") > "$WORK/same.out" 2>&1 || rc=$?
expect "部署失敗後鎖已釋放，可立刻重跑" 0 "$rc"

# 行程被強制結束後不留下過期的鎖
rm -f "$WORK/building" "$WORK/release"
(cd "$WORK/a" && HOLD_BUILD=1 DOCKER_LOG="$WORK/killed.docker" exec pwsh -NoProfile -File "$SRC" -SkipPull -NonInteractive) \
  > "$WORK/killed.out" 2>&1 & killed=$!
for _ in $(seq 300); do [ -e "$WORK/building" ] && break; sleep 0.1; done
kill -9 "$killed"; wait "$killed" 2>/dev/null || true
touch "$WORK/release"
rc=0; deploy b afterkill || rc=$?
expect "前一個部署被強制結束後，可以直接再部署" 0 "$rc"
