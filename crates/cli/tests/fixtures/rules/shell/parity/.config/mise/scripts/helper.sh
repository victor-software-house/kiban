#!/usr/bin/env bash
set -euo pipefail
python3 -c 'print(1)'
cat <<'PY' > script.py
print("hello")
PY
