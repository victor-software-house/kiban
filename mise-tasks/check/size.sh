#!/usr/bin/env bash
#MISE description="Check stripped release binary against size_budget caps"
set -euo pipefail

cargo build --locked --release -p kiban
exec target/release/kiban check-size "$@" target/release/kiban
