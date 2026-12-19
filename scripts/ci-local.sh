#!/usr/bin/env bash
# Runs locally the same steps as .github/workflows/ci.yml, in the same order.
#   scripts/ci-local.sh
# Reuse an existing build cache with CARGO_TARGET_DIR=<dir>. Set PROPTEST_CASES for a longer run.
set -euo pipefail
cd "$(dirname "$0")/.."
CARGO="${CARGO:-cargo}"
export CARGO

step() { printf '\n==> %s\n' "$*"; }

step "1/5 cargo fmt --check"
"$CARGO" fmt --all -- --check

step "2/5 fetch the DeFindex vault wasm for the test bench (read only, sha256 checked)"
node scripts/fetch-defindex-wasm.mjs

step "3/5 cargo clippy (warnings are errors)"
"$CARGO" clippy --workspace --all-targets -- -D warnings

step "4/5 cargo test"
"$CARGO" test --workspace

step "5/5 wasm build"
scripts/build-wasm.sh

printf '\nAll CI steps passed.\n'
