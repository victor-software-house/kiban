# Tasks

## 1. Config and Parser

- [x] 1.1 Add `ignore.nested_enabled`, `ignore.nested_filename`, `ignore.max_nested_depth`, `ignore.nested_on_unused`, `ignore.nested_on_missing_reason`, and `ignore.nested_metadata_keys` in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` passes config and default tests.
  - 2026-12-28 UTC: Built [policy.rs][policy], [luau_api.rs][luau-api], and [policy_builders.rs][policy-builders]; verified via `MISE_ENV=ci mise run test` on a Linux devbox (`kiban-core` and `kiban-luau` unit tests pass).
- [x] 1.2 Add CLI flags `--nested-ignore`, `--no-nested-ignore`, `--nested-ignore-file`, and `--nested-ignore-max-depth` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` checks flag, env, and Luau override order.
  - 2026-12-28 UTC: Added `NestedIgnoreArgs` in [args.rs][args] flattened across `check`, `fix`, `map`, and `lsp`; verified flag, `KIBAN_*` env, and Luau precedence in [cli/tests.rs][cli-tests] and [nested_ignore.rs][it-nested].
- [x] 1.3 Write the nested ignore file parser in `kiban-engine` for gitignore rules, `!` negation, and `# reason:`, `# task:`, and `# on-unused:` comment blocks with line spans.
  Verify unit tests cover blank-line resets, bad tags, and negation rules.
  - 2026-12-28 UTC: Built [parser.rs][parser] and verified [ignore_eval/tests.rs][ignore-tests] via `MISE_ENV=ci mise run test`.

## 2. IgnoreStack and Audits

- [x] 2.1 Build the `IgnoreStack` walker in `kiban-engine` with deepest-wins order, subtree scope, and safe negation look-ahead.
  Verify tests cover multi-level negation, sibling bounds, and depth caps.
  - 2026-12-28 UTC: Implemented in [stack.rs][stack] and [walk.rs][walk]; verified multi-level negation, sibling bounds, and `max_nested_depth` look-ahead in [ignore_eval/tests.rs][ignore-tests].
- [x] 2.2 Count hits per rule and emit `on_unused_ignore` and `on_missing_reason` errors on full runs while skipping out-of-scope folders on `--changed` runs.
  Verify tests check exact file, line, severity, and `# on-unused:` overrides.
  - 2026-12-28 UTC: Built atomic hit counts and scoped audits in [audit.rs][audit].
    Verified file, line, severity, `# on-unused:`, and `--changed` rules in [ignore_eval/tests.rs][ignore-tests] and [nested_ignore.rs][it-nested].

## 3. Cache and LSP

- [x] 3.1 Cache folder frames in `kiban-index` by `(folder_path, content_hash, parent_hash)` with subtree-only resets.
  Verify cache tests show sibling folders stay cached after one nested edit.
  - 2026-12-28 UTC: Built `IgnoreFrameCache` in [ignore_cache.rs][ignore-cache]; verified [ignore_cache/tests.rs][ignore-cache-tests] and stack reuse in [ignore_eval/tests.rs][ignore-tests].
- [x] 3.2 Hook `IgnoreStack` resets into `kiban lsp` file-change events and test CLI and LSP parity.
  Verify LSP tests update open buffers right after editing `.kibanignore`.
  - 2026-12-28 UTC: Wired `LspIgnoreState` in [lsp/ignore.rs][lsp-ignore] and [lsp/session.rs][lsp-session]; verified live buffer refresh, `.kibanignore` diagnostics, and CLI/LSP parity in [nested_ignore.rs][it-nested].

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [nested-ignore.md][docs-nested], rustdoc, snapshots, and [nested-kibanignore-walking.md][changeset].
    Verified `format`, `lint`, `doc`, `test`, `test:doc`, `check:features`, `check:docs`, `deny`, `deps`, `lint:md`, `lint:typos`, and `specs` (`22/22`) pass on a Linux devbox.

[agents]: ../../../AGENTS.md
[args]: ../../../crates/cli/src/cli/args.rs
[audit]: ../../../crates/engine/src/ignore_eval/audit.rs
[changeset]: ../../../.changeset/nested-kibanignore-walking.md
[cli-tests]: ../../../crates/cli/src/cli/tests.rs
[docs-nested]: ../../../docs/nested-ignore.md
[ignore-cache]: ../../../crates/index/src/ignore_cache.rs
[ignore-cache-tests]: ../../../crates/index/src/ignore_cache/tests.rs
[ignore-tests]: ../../../crates/engine/src/ignore_eval/tests.rs
[it-nested]: ../../../crates/cli/tests/it/nested_ignore.rs
[lsp-ignore]: ../../../crates/cli/src/lsp/ignore.rs
[lsp-session]: ../../../crates/cli/src/lsp/session.rs
[luau-api]: ../../../crates/core/src/luau_api.rs
[parser]: ../../../crates/engine/src/ignore_eval/parser.rs
[policy]: ../../../crates/core/src/plan/policy.rs
[policy-builders]: ../../../crates/luau/src/sandbox/policy_builders.rs
[skill]: ../../../crates/cli/src/cli/skill.rs
[stack]: ../../../crates/engine/src/ignore_eval/stack.rs
[walk]: ../../../crates/engine/src/ignore_eval/walk.rs
