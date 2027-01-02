#!/usr/bin/env bash
# 比對所有寫死 Rust 版本的地方是否與 rust-toolchain.toml 相同（含 patch 版）。
#
# 為什麼需要：Dependabot 會單獨升 Dockerfile 的 base image，不會改 rust-toolchain.toml。
# 2027-01 實查時 CI 用 1.99.1、正式映像用 1.100、開發映像用 1.99，
# 等於測試通過的編譯器不是上線的編譯器。
set -euo pipefail
cd "${1:-$(dirname "$0")/../..}"

V='[0-9]+\.[0-9]+(\.[0-9]+)?'
WANT=$(sed -nE "s/^channel = \"($V)\".*/\1/p" rust-toolchain.toml)
if [ -z "$WANT" ]; then
  echo "::error file=rust-toolchain.toml::讀不到 channel 版本"
  exit 1
fi

fail=0
check() { # 檔案、擷取版本的 sed 樣式（\1 為版本）
  local got
  got=$(sed -nE "s#$2#\1#p" "$1")
  if [ "$got" = "$WANT" ]; then
    echo "✅ $1：$got"
  else
    echo "::error file=$1::Rust 版本是「${got:-讀不到}」，rust-toolchain.toml 是 $WANT；請改成同一版"
    fail=1
  fi
}

check .github/actions/setup-rust/action.yml "^ +toolchain: \"($V)\".*"
check backend/Dockerfile "^FROM lukemathwalker/cargo-chef:latest-rust-($V)-bookworm.*"
check backend/Dockerfile.outbox-worker "^FROM lukemathwalker/cargo-chef:latest-rust-($V)-bookworm.*"
check backend/Dockerfile.dev "^FROM rust:($V)-bookworm.*"
check CONTRIBUTING.md "^\| Rust \| ($V).*"
exit "$fail"
