#!/usr/bin/env bash
set -euo pipefail
echo "run with MISE_ENV=dev,bench" >&2
echo "${MISE_ENV:-}"
helper() {
  local name=$1
  shift
  echo "$name $#"
}
helper "ok"
items=(a b c)
echo "${#items[@]}"
cargo bench --locked -- "$@"
. "$(dirname "$0")/lib/common.sh"
awk -f budget.awk file.md
cat <<'EOF' > notes.txt
hello world
EOF
