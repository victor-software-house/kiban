#!/usr/bin/env bash
set -euo pipefail

export MBX_DISABLE=1
manifest="${PERF_MANIFEST_PATH:-bench/Cargo.toml}"
base_ref="${1:-}"

if ! command -v valgrind >/dev/null 2>&1 || ! command -v gungraun-runner >/dev/null 2>&1; then
  printf '%s\n' \
    "valgrind and gungraun-runner are required; run with MISE_ENV=dev,bench (or ci,bench)" >&2
  exit 1
fi

if [ ! -f "$manifest" ]; then
  printf 'perf manifest not found: %s\n' "$manifest" >&2
  exit 1
fi

root_dir="target/perf"
bundle_dir="$root_dir/bundle"
rm -rf "$bundle_dir" "$root_dir/base-src"
mkdir -p "$bundle_dir/head" "$bundle_dir/base"

build_side() {
  local side="$1" src_manifest="$2" target_dir="$3"
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_TARGET_DIR="$target_dir" \
    cargo bench --no-run --locked --manifest-path "$src_manifest" --message-format=json \
    >"$root_dir/$side-artifacts.jsonl"
  jq -r '
    select(.reason == "compiler-artifact" and .target.kind == ["bench"] and .executable != null)
    | "\(.target.name)\t\(.executable)"
  ' "$root_dir/$side-artifacts.jsonl" >"$root_dir/$side-benches.tsv"
}

build_side head "$manifest" "$root_dir/head"

has_base=false
if [ -n "$base_ref" ] && git rev-parse --verify --quiet "${base_ref}^{commit}" >/dev/null 2>&1; then
  rel_manifest=$(git ls-files --full-name "$manifest" 2>/dev/null || printf '%s' "$manifest")
  if [ -n "$rel_manifest" ] && git cat-file -e "${base_ref}:${rel_manifest}" 2>/dev/null; then
    has_base=true
    mkdir -p "$root_dir/base-src"
    git archive "$base_ref" | tar -x -C "$root_dir/base-src"
    build_side base "$root_dir/base-src/$rel_manifest" "$root_dir/base"
  fi
fi

benches_json="[]"
while IFS=$'\t' read -r name exe; do
  [ -n "$name" ] || continue
  [ -x "$exe" ] || continue
  list_out=$("$exe" --bench --list --format terse 2>/dev/null || true)
  ids=$(printf '%s\n' "$list_out" | sed -n 's/: benchmark$//p' | LC_ALL=C sort -u)
  [ -n "$ids" ] || continue
  cp "$exe" "$bundle_dir/head/$name"
  chmod +x "$bundle_dir/head/$name"
  if [ "$has_base" = "true" ] && [ -f "$root_dir/base-benches.tsv" ]; then
    base_exe=$(awk -F'\t' -v n="$name" '$1 == n { print $2; exit }' "$root_dir/base-benches.tsv")
    if [ -n "${base_exe:-}" ] && [ -x "$base_exe" ]; then
      cp "$base_exe" "$bundle_dir/base/$name"
      chmod +x "$bundle_dir/base/$name"
    fi
  fi
  ids_json=$(printf '%s\n' "$ids" | jq -R . | jq -s .)
  benches_json=$(jq -nc --argjson cur "$benches_json" --arg n "$name" --argjson ids "$ids_json" \
    '$cur + [{name: $n, ids: $ids}]')
done < <(LC_ALL=C sort "$root_dir/head-benches.tsv")

jq -nc --argjson has_base "$has_base" --argjson benches "$benches_json" \
  '{has_base: $has_base, benches: $benches}' >"$bundle_dir/manifest.json"

count=$(jq '[.benches[].ids[]] | length' "$bundle_dir/manifest.json")
printf 'Built %s Gungraun benchmark(s) (has_base=%s) into %s\n' "$count" "$has_base" "$bundle_dir"
