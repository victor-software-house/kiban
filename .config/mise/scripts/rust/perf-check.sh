#!/usr/bin/env bash
set -euo pipefail

manifest="${PERF_MANIFEST_PATH:-bench/Cargo.toml}"
if [ ! -f "$manifest" ]; then
  printf 'perf manifest not found: %s\n' "$manifest" >&2
  exit 1
fi

if [ -n "${RUSTFMT_TOOLCHAIN:-}" ]; then
  cargo "$RUSTFMT_TOOLCHAIN" fmt --manifest-path "$manifest" -- --check
else
  cargo fmt --manifest-path "$manifest" -- --check
fi
cargo clippy --locked --manifest-path "$manifest" --all-targets -- -D warnings
cargo test --locked --manifest-path "$manifest" --lib
