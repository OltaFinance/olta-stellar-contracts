#!/usr/bin/env bash
# Builds the three contracts to wasm without stellar-cli.
#
# Why this script exists: soroban-sdk 29 refuses to build a contract outside stellar-cli unless
# the build system promises to post-process the contract spec. The SDK leaves markers in the
# wasm, and stellar-cli normally removes the unused types from the `contractspecv0` section.
# Here we set the variable that stellar-cli would set, then run tools/spec-shaker, which does the
# same post-processing with the `shaking` module of soroban-spec 29.0.1 (the SDK's own code). It
# checks that every type referenced by a function is still present and never touches executable
# code. Byte equality with a stellar-cli build has not been verified.
#
# Steps:
#   1. Optional disk guard (MIN_FREE_GB, default 4) on the filesystem that holds the target dir.
#   2. cargo build --target wasm32v1-none --release for the three contracts.
#   3. tools/spec-shaker on each wasm, in place.
#   4. sha256 of the final wasm files (the hash a network upload will report).
#
# Modes:
#   scripts/build-wasm.sh                  default build. This is the mode that produced the wasm
#                                          deployed on testnet (label 20261122a). Panic-location
#                                          strings keep the absolute path of the local Cargo registry.
#   scripts/build-wasm.sh --reproducible   path-remapped build, intended for mainnet: rustc
#                                          --remap-path-prefix for CARGO_HOME (/cargo), RUSTUP_HOME
#                                          (/rustup), the toolchain sysroot (/rustup/toolchain), the
#                                          workspace root (/build) and the target dir (/target), plus
#                                          cargo --locked. No local path is left in the wasm and the
#                                          hashes do not depend on the checkout location. Without
#                                          CARGO_TARGET_DIR, output goes to target/reproducible.
#
# The flags go through CARGO_ENCODED_RUSTFLAGS (0x1f separated), which takes precedence over
# RUSTFLAGS and over build.rustflags / target.*.rustflags in any .cargo/config.toml, so the flags
# are exactly the script's. With --target they do not reach build scripts or proc macros.
# --remap-path-scope is left at its default ("all"); it is stable in Rust 1.99.1.
set -euo pipefail
cd "$(dirname "$0")/.."

REPRODUCIBLE=0
for arg in "$@"; do
  case "$arg" in
    --reproducible) REPRODUCIBLE=1 ;;
    *) echo "usage: $0 [--reproducible]" >&2; exit 2 ;;
  esac
done

CARGO="${CARGO:-cargo}"
if [ "$REPRODUCIBLE" = 1 ]; then
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/reproducible}"
fi
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
MIN_FREE_GB="${MIN_FREE_GB:-4}"

mkdir -p "$TARGET_DIR"
free_kb=$(df -Pk "$TARGET_DIR" | awk 'NR==2 {print $4}')
if [ "$free_kb" -lt $((MIN_FREE_GB * 1024 * 1024)) ]; then
  echo "STOP: less than ${MIN_FREE_GB} GB free for $TARGET_DIR ($((free_kb / 1024)) MB)." >&2
  exit 1
fi

PACKAGES="-p oracle-median -p combo-router -p rebalance-guard"
LOCKED=""
if [ "$REPRODUCIBLE" = 1 ]; then
  # Path as rustc sees it: Windows form (C:\...) under Git Bash, unchanged elsewhere.
  native() { if command -v cygpath >/dev/null 2>&1; then cygpath -w "$1"; else printf '%s\n' "$1"; fi; }
  RUSTC_BIN="${RUSTC:-$(dirname "$(command -v "$CARGO")")/rustc}"
  [ -x "$RUSTC_BIN" ] || RUSTC_BIN=rustc

  # From the most general prefix to the most specific: rustc applies the last one that matches.
  REMAPS=()
  add_remap() {
    local from to="$2"
    from="$(native "$1")"
    REMAPS+=("--remap-path-prefix=$from=$to")
    # Forward-slash variant (C:/...), in case a path reaches rustc in that form.
    local from_slashes="${from//\\//}"
    if [ "$from_slashes" != "$from" ]; then REMAPS+=("--remap-path-prefix=$from_slashes=$to"); fi
    echo "remap: $3 -> $to"
  }
  add_remap "${CARGO_HOME:-$HOME/.cargo}" /cargo CARGO_HOME
  add_remap "${RUSTUP_HOME:-$HOME/.rustup}" /rustup RUSTUP_HOME
  add_remap "$("$RUSTC_BIN" --print sysroot)" /rustup/toolchain sysroot
  add_remap "$(pwd)" /build "workspace root"
  add_remap "$(cd "$TARGET_DIR" && pwd)" /target CARGO_TARGET_DIR

  FLAGS="$(IFS=$'\x1f'; printf '%s' "${REMAPS[*]}")"
  unset RUSTFLAGS
  LOCKED="--locked"
  # shellcheck disable=SC2086
  CARGO_ENCODED_RUSTFLAGS="$FLAGS" SOROBAN_SDK_BUILD_SYSTEM_SUPPORTS_SPEC_SHAKING_V2=1 \
    "$CARGO" build $LOCKED --target wasm32v1-none --release $PACKAGES
else
  # shellcheck disable=SC2086
  SOROBAN_SDK_BUILD_SYSTEM_SUPPORTS_SPEC_SHAKING_V2=1 \
    "$CARGO" build --target wasm32v1-none --release $PACKAGES
fi

OUT="$TARGET_DIR/wasm32v1-none/release"
WASMS="$OUT/oracle_median.wasm $OUT/combo_router.wasm $OUT/rebalance_guard.wasm"
# shellcheck disable=SC2086
"$CARGO" run $LOCKED --quiet --release -p spec-shaker -- $WASMS
# shellcheck disable=SC2086
sha256sum $WASMS
