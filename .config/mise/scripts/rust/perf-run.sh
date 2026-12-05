#!/usr/bin/env bash
set -euo pipefail

export MBX_DISABLE=1
export GUNGRAUN_PARALLEL="${GUNGRAUN_PARALLEL:-$(nproc 2>/dev/null || echo 1)}"

repo_root=$(pwd -P)
bundle_dir="$repo_root/target/perf/bundle"
manifest_json="$bundle_dir/manifest.json"
shard="${SHARD:-1/1}"
tolerance="${PERF_TOLERANCE_PCT:-0.5}"
cache_sim="${PERF_CACHE_SIM:-true}"

if [ ! -f "$manifest_json" ]; then
  printf 'perf bundle missing (%s); run perf:build first\n' "$manifest_json" >&2
  exit 1
fi

# Artifact downloads drop the execute bit on files, so set it back.
if [ -d "$bundle_dir/head" ]; then
  find "$bundle_dir/head" -maxdepth 1 -type f -exec chmod +x {} +
fi
if [ -d "$bundle_dir/base" ]; then
  find "$bundle_dir/base" -maxdepth 1 -type f -exec chmod +x {} +
fi

shard_idx="${shard%/*}"
shard_total="${shard#*/}"
if ! [[ $shard =~ ^[0-9]+/[0-9]+$ ]] ||
  [ "$shard_idx" -lt 1 ] || [ "$shard_idx" -gt "$shard_total" ]; then
  printf 'invalid SHARD=%s (expected i/N with 1 <= i <= N)\n' "$shard" >&2
  exit 1
fi

extra_args=()
if [ "$cache_sim" = "false" ]; then
  extra_args+=(--callgrind-args=--cache-sim=no)
fi

has_base=$(jq -r '.has_base' "$manifest_json")
work_dir="$repo_root/target/perf/run-${shard_idx}-of-${shard_total}"
rm -rf "$work_dir"
mkdir -p "$work_dir"

export GUNGRAUN_WORKSPACE_ROOT="$repo_root"
export GUNGRAUN_HOME="$work_dir/gungraun-home"

jq -r '.benches[] | .name as $b | .ids[] | "\($b)\t\(.)"' "$manifest_json" |
  LC_ALL=C sort >"$work_dir/all.tsv"

awk -v idx="$shard_idx" -v total="$shard_total" \
  '(NR - 1) % total == (idx - 1)' "$work_dir/all.tsv" >"$work_dir/slice.tsv"

if [ ! -s "$work_dir/slice.tsv" ]; then
  printf 'Shard %s has no benchmarks to execute.\n' "$shard"
  exit 0
fi

rows_file="$work_dir/rows.md"
: >"$rows_file"
failed=0

while IFS=$'\t' read -r bench id; do
  head_exe="$bundle_dir/head/$bench"
  base_exe="$bundle_dir/base/$bench"
  safe_id=$(printf '%s_%s' "$bench" "$id" | tr -c 'A-Za-z0-9._-' '_')
  json_out="$work_dir/${safe_id}.jsonl"
  err_out="$work_dir/${safe_id}.err"

  export CARGO_TARGET_DIR="$work_dir/gungraun-target"
  status="pass"
  in_base=false
  if [ "$has_base" = "true" ] && [ -x "$base_exe" ]; then
    base_list_file="$work_dir/base-list-${bench}.txt"
    if [ ! -f "$base_list_file" ]; then
      "$base_exe" --bench --list --format terse 2>/dev/null >"$base_list_file" || true
    fi
    if awk -v target="${id}: benchmark" \
      '$0 == target { found = 1 } END { exit !found }' "$base_list_file"; then
      in_base=true
    fi
  fi
  if [ "$in_base" = "true" ]; then
    base_rc=0
    "$base_exe" --bench "$id" --save-baseline=base \
      ${extra_args[@]+"${extra_args[@]}"} >/dev/null 2>"$err_out" || base_rc=$?
    if [ "$base_rc" -ne 0 ]; then
      status="BASE FAIL (rc=$base_rc)"
      failed=1
      printf -- '=== %s::%s base stderr (rc=%s) ===\n' "$bench" "$id" "$base_rc" >&2
      cat "$err_out" >&2 || true
      : >"$json_out"
    else
      rc=0
      "$head_exe" --bench "$id" --baseline=base --save-baseline=head \
        --callgrind-limits="Ir=${tolerance}%" --output-format=json \
        ${extra_args[@]+"${extra_args[@]}"} >"$json_out" 2>>"$err_out" || rc=$?
      if [ "$rc" -ne 0 ]; then
        status="FAIL (rc=$rc)"
        failed=1
        printf -- '=== %s::%s head stderr (rc=%s) ===\n' "$bench" "$id" "$rc" >&2
        cat "$err_out" >&2 || true
        if [ ! -s "$err_out" ] && [ -s "$json_out" ]; then
          cat "$json_out" >&2 || true
        fi
      fi
    fi
  else
    rc=0
    "$head_exe" --bench "$id" --save-baseline=head --output-format=json \
      ${extra_args[@]+"${extra_args[@]}"} >"$json_out" 2>"$err_out" || rc=$?
    if [ "$rc" -ne 0 ]; then
      status="FAIL (rc=$rc)"
      failed=1
      printf -- '=== %s::%s head stderr (rc=%s) ===\n' "$bench" "$id" "$rc" >&2
      cat "$err_out" >&2 || true
      if [ ! -s "$err_out" ] && [ -s "$json_out" ]; then
        cat "$json_out" >&2 || true
      fi
    elif [ "$has_base" = "true" ]; then
      status="new"
    fi
  fi

  read -r tool base_ir head_ir cyc l1 dhat_bytes dhat_blocks < <(
    jq -sr '
      (.[0].profiles[0] // {}) as $p
      | ($p.data.total.metrics // {}) as $m
      | [
          ($p.tool // "none"),
          ($m.Ir.values.old // 0),
          ($m.Ir.values.new // 0),
          ($m.EstimatedCycles.values.new // 0),
          ($m.L1HitRate.values.new // 0),
          ($m.TotalBytes.values.new // 0),
          ($m.TotalBlocks.values.new // 0)
        ]
      | map(tostring) | join(" ")
    ' "$json_out" 2>/dev/null || echo "none 0 0 0 0 0 0"
  )

  awk -v b="$bench" -v id="$id" -v tool="$tool" -v bi="$base_ir" -v hi="$head_ir" \
    -v cyc="$cyc" -v l1="$l1" -v db="$dhat_bytes" -v dblk="$dhat_blocks" -v st="$status" 'BEGIN {
      delta = (bi > 0) ? sprintf("%+.3f%%", (hi - bi) * 100.0 / bi) : "new"
      b_str = (bi > 0) ? sprintf("%.2f", bi / 1e6) : "n/a"
      h_str = (hi > 0) ? sprintf("%.2f", hi / 1e6) : "n/a"
      c_str = (cyc > 0) ? sprintf("%.2f", cyc / 1e6) : "n/a"
      l1_str = (l1 > 0) ? sprintf("%.2f%%", l1) : "n/a"
      if (tool == "DHAT" && db > 0 && (st == "pass" || st == "new")) {
        st = sprintf("%s (dhat %.1f KiB / %d blocks)", st, db / 1024.0, dblk)
      }
      printf "| `%s::%s` | %s | %s | %s | %s | %s | %s |\n",
        b, id, b_str, h_str, delta, c_str, l1_str, st
    }' >>"$rows_file"
done <"$work_dir/slice.tsv"

summary_md=$(
  cat <<EOF
### Rust Perf Shard ${shard} (tolerance ${tolerance}%, cache-sim=${cache_sim})

| Benchmark | Base (M Ir) | Head (M Ir) | Delta | Est. Cycles (M) | L1 Hit % | Status |
|:--|--:|--:|--:|--:|--:|:--|
$(cat "$rows_file")
EOF
)

printf '\n%s\n' "$summary_md"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  printf '%s\n' "$summary_md" >>"$GITHUB_STEP_SUMMARY"
fi

exit "$failed"
