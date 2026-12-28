# Tasks

## 1. Config and CLI

- [x] 1.1 Add `imports.organize` and `imports.auto_import` config types (`enabled`, `group_strategy`, `groups`, `sort_mode`, `default_sort_mode`, `min_sort_confidence`, `side_effect_boundary`, `merge_duplicates`, `remove_unused`, `prefer_direct_over_barrel`, `avoid_scc_cycles`, `rank_weights`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and Luau overrides.
  - 2026-12-28 UTC: Added typed config and validation in [imports.rs][core-imports], [plan.rs][core-plan], [luau_api.rs][luau-api], and [policy_builders.rs][policy-builders].
    Tests in [imports tests][core-imports-tests] and [sandbox tests][luau-sandbox-tests] passed via `cargo test -p kiban-core -p kiban-luau`.
- [x] 1.2 Add CLI flags `--organize-imports`, `--import-groups`, and `--import-sort` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag, env, and config order.
  - 2026-12-28 UTC: Added `OrganizeImportsArgs` in [args.rs][cli-args] and wired precedence across [check.rs][cli-check] and [fix.rs][cli-fix].
    Tests in [organize_imports.rs][it-organize] passed via `cargo test -p kiban-cli`.

## 2. Grouping, Comments, and Sort Scores

- [x] 2.1 Extract leading import runs from syntax trees with blank-line splits, `groups` rules, side-effect fences, and comment attachment.
  Verify unit tests check comment safety and side-effect fences.
  - 2026-12-28 UTC: Added extraction, comment attachment, grouping, and side-effect fences in [extract.rs][engine-extract] and [lang_parse.rs][engine-parse].
    Tests in [engine tests][engine-tests] passed via `cargo test -p kiban-engine`.
- [x] 2.2 Compute normalized inversion sort scores for `lex_sensitive`, `lex_insensitive`, `natural`, and `path_depth`, plus duplicate import merging.
  Verify property tests show running organize twice gives the same bytes.
  - 2026-12-28 UTC: Added inversion scoring, fallback, duplicate merging, and optional unused pruning in [sort.rs][engine-sort] and [merge.rs][engine-merge].
    Idempotency tests in [engine tests][engine-tests] passed via `cargo test -p kiban-engine`.

## 3. Canonical Ranking and Cycle Checks

- [x] 3.1 Build canonical export grouping and auto-import ranking backed by `kiban-arch` strongly connected component reachability and `protected` rules.
  Verify graph tests skip cyclic barrels in favor of acyclic direct imports.
  - 2026-12-28 UTC: Added canonical export resolution in [exports.rs][arch-exports] and cycle-safe `protected` ranking in [auto_import.rs][arch-auto].
    Graph tests in [auto_import tests][arch-auto-tests] passed via `cargo test -p kiban-arch`.
- [x] 3.2 Wire the organizer into `EditPlan` for `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`).
  Verify CLI and LSP tests emit byte-identical edits on every fixture.
  - 2026-12-28 UTC: Wired pure `EditPlan` generation in [imports.rs][engine-imports], [buffer.rs][engine-buffer], [fix.rs][engine-fix], [convert.rs][lsp-convert], and [session.rs][lsp-session].
    Tests in [organize_imports.rs][it-organize] verified byte-identical CLI and LSP edits.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [organize-imports.md][docs-imports], `.changeset/style-preserving-organize-imports.md`, and refreshed snapshots.
    `MISE_ENV=ci mise run verify`, `check:docs`, and `specs` passed cleanly.

[agents]: ../../../../AGENTS.md
[arch-auto]: ../../../../crates/arch/src/graph/auto_import.rs
[arch-auto-tests]: ../../../../crates/arch/src/graph/auto_import/tests.rs
[arch-exports]: ../../../../crates/arch/src/graph/exports.rs
[cli-args]: ../../../../crates/cli/src/cli/args.rs
[cli-check]: ../../../../crates/cli/src/cli/check.rs
[cli-fix]: ../../../../crates/cli/src/cli/fix.rs
[core-imports]: ../../../../crates/core/src/plan/imports.rs
[core-imports-tests]: ../../../../crates/core/src/plan/imports/tests.rs
[core-plan]: ../../../../crates/core/src/plan.rs
[docs-imports]: ../../../../docs/organize-imports.md
[engine-buffer]: ../../../../crates/engine/src/engine/buffer.rs
[engine-extract]: ../../../../crates/engine/src/engine/imports/extract.rs
[engine-fix]: ../../../../crates/engine/src/engine/fix.rs
[engine-imports]: ../../../../crates/engine/src/engine/imports.rs
[engine-merge]: ../../../../crates/engine/src/engine/imports/merge.rs
[engine-parse]: ../../../../crates/engine/src/engine/imports/lang_parse.rs
[engine-sort]: ../../../../crates/engine/src/engine/imports/sort.rs
[engine-tests]: ../../../../crates/engine/src/engine/imports/tests.rs
[it-organize]: ../../../../crates/cli/tests/it/organize_imports.rs
[lsp-convert]: ../../../../crates/cli/src/lsp/convert.rs
[lsp-session]: ../../../../crates/cli/src/lsp/session.rs
[luau-api]: ../../../../crates/core/src/luau_api.rs
[luau-sandbox-tests]: ../../../../crates/luau/src/sandbox/tests.rs
[policy-builders]: ../../../../crates/luau/src/sandbox/policy_builders.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
