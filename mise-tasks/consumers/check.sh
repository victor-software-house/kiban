#!/usr/bin/env bash
#MISE description="Run consumer fixtures and binary budget checks on a candidate build"
set -euo pipefail

repo_root="$(pwd)"
fixtures_dir="${CONSUMERS_FIXTURES_DIR:-${repo_root}/crates/kiban/tests/fixtures/consumers}"
lockfile="${CARGO_LOCK_PATH:-${repo_root}/Cargo.lock}"
max_archive_bytes="${KIBAN_MAX_ARCHIVE_BYTES:-3500000}"
skip_size_check="${KIBAN_SKIP_SIZE_CHECK:-0}"

work_root="$(mktemp -d)"
cleanup() {
  rm -rf "$work_root"
}
trap cleanup EXIT

fail() {
  printf 'consumers gate failed: %s\n' "$1" >&2
  exit 1
}

check_banned_crates() {
  local crate
  for crate in tokio reqwest rustls regorus wasmtime; do
    if grep -Fq "name = \"${crate}\"" "$lockfile"; then
      fail "banned crate ${crate} found in ${lockfile}"
    fi
  done
  printf 'ok: Cargo.lock omits banned crates\n'
}

check_binary_size() {
  local bin_path="$1"
  local bin_dir bin_name archive_path unpacked_bytes packed_bytes
  bin_dir="$(dirname "$bin_path")"
  bin_name="$(basename "$bin_path")"
  archive_path="${work_root}/kiban.tar.gz"
  tar -cf - -C "$bin_dir" "$bin_name" | gzip -9 >"$archive_path"
  unpacked_bytes="$(wc -c <"$bin_path" | tr -d '[:space:]')"
  packed_bytes="$(wc -c <"$archive_path" | tr -d '[:space:]')"
  printf 'size: unpacked=%s bytes, gzip9=%s bytes (limit=%s bytes)\n' \
    "$unpacked_bytes" "$packed_bytes" "$max_archive_bytes"
  if [ "$packed_bytes" -gt "$max_archive_bytes" ]; then
    fail "archive size ${packed_bytes} bytes exceeds limit ${max_archive_bytes} bytes"
  fi
}

make_sandbox_env() {
  local base="$1"
  mkdir -p "${base}/cache" "${base}/config" "${base}/data" "${base}/state"
}

init_git_repo() {
  local dir="$1"
  git -C "$dir" init -q
  git -C "$dir" config user.email "ci@example.com"
  git -C "$dir" config user.name "CI"
  git -C "$dir" add -A
  git -C "$dir" commit -q -m "chore: seed consumer fixture"
}

run_clean_fixture() {
  local name="$1"
  local bin_path="$2"
  local src="${fixtures_dir}/${name}"
  local dst="${work_root}/clean-${name}"
  local xdg="${work_root}/xdg-${name}"
  local plan_out check_out err_count

  if [ ! -d "$src" ]; then
    fail "missing consumer fixture ${src}"
  fi
  cp -R "$src" "$dst"
  make_sandbox_env "$xdg"
  init_git_repo "$dst"

  plan_out="$(XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" plan --dir "$dst" --json)" || fail "kiban plan failed on ${name}"
  printf '%s' "$plan_out" | jq -e '.packs | length > 0' >/dev/null ||
    fail "kiban plan emitted no active packs on ${name}"

  XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" plan --dir "$dst" --profile pre-push --tools >/dev/null ||
    fail "kiban plan --tools failed on ${name}"

  if ! check_out="$(XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" check --dir "$dst" --format json)"; then
    printf '%s\n' "$check_out" >&2
    fail "kiban check failed on clean consumer fixture ${name}"
  fi
  err_count="$(printf '%s' "$check_out" | jq '[.diagnostics[] | select(.severity == "error")] | length')"
  if [ "$err_count" != "0" ]; then
    printf '%s\n' "$check_out" >&2
    fail "clean consumer fixture ${name} produced ${err_count} errors"
  fi
  printf 'ok: clean consumer fixture %s passed\n' "$name"
}

run_ide_and_lsp_smoke() {
  local bin_path="$1"
  local dst="${work_root}/clean-rust-workspace"
  local xdg="${work_root}/xdg-rust-workspace"
  local tombi_before tombi_after ide_out schema_path
  local root_uri file_uri lsp_in lsp_out

  tombi_before="$(cat "${dst}/tombi.toml")"
  ide_out="$(XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" ide setup --dir "$dst" --json)" || fail "kiban ide setup failed"

  if [ ! -f "${dst}/.kiban/.cache/types.d.luau" ]; then
    fail "kiban ide setup did not write .kiban/.cache/types.d.luau"
  fi
  schema_path="$(printf '%s' "$ide_out" | jq -r '.schema_path')"
  if [ ! -f "$schema_path" ]; then
    fail "kiban ide setup did not write ${schema_path}"
  fi
  tombi_after="$(cat "${dst}/tombi.toml")"
  if [ "$tombi_before" != "$tombi_after" ]; then
    fail "kiban ide setup changed repo-root tombi.toml"
  fi

  root_uri="file://$(cd "$dst" && pwd -P)"
  file_uri="${root_uri}/src/lib.rs"
  lsp_in="${work_root}/lsp-in.txt"
  : >"$lsp_in"

  append_rpc() {
    local body="$1"
    local byte_len
    byte_len="$(printf '%s' "$body" | wc -c | tr -d '[:space:]')"
    printf 'Content-Length: %s\r\n\r\n%s' "$byte_len" "$body" >>"$lsp_in"
  }

  append_rpc "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"capabilities\":{},\"workspaceFolders\":[{\"uri\":\"${root_uri}\",\"name\":\"repo\"}]}}"
  append_rpc '{"jsonrpc":"2.0","method":"initialized","params":{}}'
  append_rpc "{\"jsonrpc\":\"2.0\",\"method\":\"textDocument/didOpen\",\"params\":{\"textDocument\":{\"uri\":\"${file_uri}\",\"languageId\":\"rust\",\"version\":1,\"text\":\"pub fn bad() -> &'static str { \\\"a \\\\\\\"b\\\\\\\"\\\" }\\n\"}}}"
  append_rpc '{"jsonrpc":"2.0","id":2,"method":"shutdown","params":null}'
  append_rpc '{"jsonrpc":"2.0","method":"exit","params":null}'

  lsp_out="$(XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" lsp --dir "$dst" <"$lsp_in")" || fail "kiban lsp smoke check exited non-zero"

  case "$lsp_out" in
    *publishDiagnostics*rust/no-escaped-quote*) ;;
    *)
      printf '%s\n' "$lsp_out" >&2
      fail "kiban lsp did not publish rust/no-escaped-quote diagnostic"
      ;;
  esac
  printf 'ok: kiban ide setup and kiban lsp smoke checks passed\n'
}

run_commit_msg_smoke() {
  local bin_path="$1"
  local good_msg="${work_root}/good-msg.txt"
  local bad_msg="${work_root}/bad-msg.txt"
  printf 'feat(cli): add consumer gate\n' >"$good_msg"
  printf 'bad commit message\n' >"$bad_msg"

  "$bin_path" commit-msg "$good_msg" >/dev/null || fail "kiban commit-msg rejected valid message"
  if "$bin_path" commit-msg "$bad_msg" >/dev/null 2>&1; then
    fail "kiban commit-msg accepted invalid message"
  fi
  printf 'ok: kiban commit-msg smoke check passed\n'
}

run_regression_fixture() {
  local bin_path="$1"
  local src="${fixtures_dir}/seeded-regression"
  local dst="${work_root}/regression"
  local xdg="${work_root}/xdg-regression"
  local baseline_before baseline_after check_out rule status

  if [ ! -d "$src" ]; then
    fail "missing seeded regression fixture ${src}"
  fi
  cp -R "$src" "$dst"
  make_sandbox_env "$xdg"
  init_git_repo "$dst"
  baseline_before="$(cat "${dst}/.kiban/baseline.toml")"

  set +e
  check_out="$(XDG_CACHE_HOME="${xdg}/cache" XDG_CONFIG_HOME="${xdg}/config" \
    XDG_DATA_HOME="${xdg}/data" XDG_STATE_HOME="${xdg}/state" \
    "$bin_path" check --dir "$dst" --format json)"
  status=$?
  set -e

  if [ "$status" -eq 0 ]; then
    fail "candidate binary exited 0 on seeded-regression fixture"
  fi

  baseline_after="$(cat "${dst}/.kiban/baseline.toml")"
  if [ "$baseline_before" != "$baseline_after" ]; then
    fail "kiban check mutated .kiban/baseline.toml"
  fi

  for rule in rust/no-escaped-quote rust/structure workflow/pins mise/no-nested-mise specs/budget; do
    if ! printf '%s' "$check_out" | jq -e --arg rule "$rule" '.diagnostics[] | select(.rule_id == $rule)' >/dev/null; then
      printf '%s\n' "$check_out" >&2
      fail "candidate binary missed seeded regression rule ${rule}"
    fi
  done
  printf 'ok: seeded regression fixture failed with all expected rules\n'
}

check_banned_crates

if [ -n "${KIBAN_BIN:-}" ]; then
  kiban_bin="$KIBAN_BIN"
else
  cargo build --locked --release -p kiban
  kiban_bin="${repo_root}/target/release/kiban"
fi

if [ ! -x "$kiban_bin" ]; then
  fail "candidate binary is missing or not executable: ${kiban_bin}"
fi

if [ "$skip_size_check" != "1" ]; then
  check_binary_size "$kiban_bin"
fi

run_clean_fixture "rust-workspace" "$kiban_bin"
run_clean_fixture "shell-and-nix" "$kiban_bin"
run_ide_and_lsp_smoke "$kiban_bin"
run_commit_msg_smoke "$kiban_bin"
run_regression_fixture "$kiban_bin"
printf 'ok: all consumer release gate checks passed\n'
