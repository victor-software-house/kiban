#!/usr/bin/env bash
#MISE description="Sample shell consumer task"
#USAGE arg "[target]" default="."
set -euo pipefail
target="${usage_target:-.}"
printf 'checking %s\n' "$target"
