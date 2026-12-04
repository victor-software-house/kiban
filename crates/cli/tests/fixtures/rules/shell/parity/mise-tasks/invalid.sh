#!/usr/bin/env bash
set -euo pipefail
export MISE_ENV=ci
MISE_ENV=dev,bench cargo test
suite="${1:-}"
echo "$suite"
shift
while getopts "a:" opt; do
  echo "$opt"
done
while [[ $# -gt 0 ]]; do
  echo ok
done
usage() {
  echo "usage: ${0} <suite>" >&2
}
