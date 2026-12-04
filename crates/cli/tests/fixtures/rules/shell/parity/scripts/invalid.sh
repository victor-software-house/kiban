#!/usr/bin/env bash
set -euo pipefail
cat <<'PY' > script.py
print("hello")
PY
python3 - <<'PY'
print("hello")
PY
cat >"$out/run.sh" <<'SH'
echo hi
SH
awk '{ print $1 }' file.txt
python3 -c 'import json; print(1)'
node -e 'console.log(1)'
