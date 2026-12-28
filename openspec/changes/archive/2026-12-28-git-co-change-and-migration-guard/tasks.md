# Tasks

## 1. Config and CLI

- [x] 1.1 Add `history.co_change`, `history.migrations`, and `history.on_shallow_history` config types (`window_commits`, `min_history_commits`, `max_files_per_commit`, `min_co_change_count`, `min_confidence`, `decay_half_life_commits`, `ignore_paths`, `allow_pairs`, `rules`, `heuristic_enabled`, `heuristic_window_commits`, `min_migrated_sites`, `max_remaining_report`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults, bounds, and Luau overrides.
  - 2026-12-28 UTC: Added [history.rs][core-history], `Plan::resolve_history_config`, [plan/tests.rs][core-plan-tests], and [sandbox/tests.rs][luau-sandbox-tests].
    Local static gates passed; `cargo test -p kiban-core -p kiban-luau` runs in CI.
- [x] 1.2 Add CLI flags `--co-change`, `--no-co-change`, `--co-change-window`, `--migration-guard`, and `--no-migration-guard` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag, env, and config order.
  - 2026-12-28 UTC: Added `HistoryGuardArgs` and `--require-evidence` in [args.rs][cli-args], wired [check.rs][cli-check] and [arch.rs][cli-arch].
    Added precedence tests in [cli/tests.rs][cli-tests] and [history_guards.rs][it-history].
    Local static gates passed; `cargo test -p kiban-cli` and snapshots run in CI.

## 2. Co-Change Miner and Cache

- [x] 2.1 Build streaming git log parsing (`--no-merges --name-only -n`), `max_files_per_commit` skipping, recency decay, and deleted-file pruning in `kiban-arch`.
  Verify temp-repo tests check support counts, confidence ratios, and bulk-commit skips.
  - 2026-12-28 UTC: Implemented the streaming miner ([cochange.rs][arch-cochange]) and tests ([history/tests.rs][arch-history-tests]).
    Build and tests run in CI.
- [x] 2.2 Cache sparse pair maps in `.kiban/cache/` by `(HEAD_hash, config_hash)` with `allow_pairs` and `ignore_paths` filters.
  Verify cache tests skip `git log` on repeat runs at the same `HEAD` and reset on new commits or config edits.
  - 2026-12-28 UTC: Implemented the private cache ([cochange.rs][arch-cochange]) and tests ([history/tests.rs][arch-history-tests], [history_guards.rs][it-history]).
    Build and tests run in CI.

## 3. Migration Guard and Shallow Clones

- [x] 3.1 Build declarative `history.migrations.rules` checks and heuristic call-replacement scans using `kiban-index` references.
  Verify tests report exact remaining straggler call sites in both modes.
  - 2026-12-28 UTC: Implemented migration guards ([migrations.rs][arch-migrations]) and tests ([history/tests.rs][arch-history-tests], [history_guards.rs][it-history]).
    Build and tests run in CI.
- [x] 3.2 Detect shallow clones and short histories to emit `EvidenceStatus::DegradedHistory`, `on_shallow_history`, and `--require-evidence` failures.
  Verify fixture tests run on shallow (`--depth 1`) and full temp git repos.
  - 2026-12-28 UTC: Added `EvidenceStatus::DegradedHistory` in [history.rs][core-history], [graph.rs][arch-graph], [cochange.rs][arch-cochange], and [arch.rs][cli-arch].
    Added shallow-clone tests in [history/tests.rs][arch-history-tests] and [history_guards.rs][it-history].
    Build and tests run in CI.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [history-guards.md][history-doc], [examples.luau][luau-examples], rustdoc, and `.changeset/git-co-change-and-migration-guard.md`.
    Local static checks and `mise run specs` passed; `mise run verify` and snapshots run in CI.

[agents]: ../../../../AGENTS.md
[arch-cochange]: ../../../../crates/arch/src/observed/history/cochange.rs
[arch-graph]: ../../../../crates/arch/src/graph.rs
[arch-history-tests]: ../../../../crates/arch/src/observed/history/tests.rs
[arch-migrations]: ../../../../crates/arch/src/observed/history/migrations.rs
[cli-arch]: ../../../../crates/cli/src/commands/arch.rs
[cli-args]: ../../../../crates/cli/src/cli/args.rs
[cli-check]: ../../../../crates/cli/src/cli/check.rs
[cli-tests]: ../../../../crates/cli/src/cli/tests.rs
[core-history]: ../../../../crates/core/src/plan/history.rs
[core-plan-tests]: ../../../../crates/core/src/plan/tests.rs
[history-doc]: ../../../../docs/history-guards.md
[it-history]: ../../../../crates/cli/tests/it/history_guards.rs
[luau-examples]: ../../../../crates/core/src/luau_api/examples.luau
[luau-sandbox-tests]: ../../../../crates/luau/src/sandbox/tests.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
