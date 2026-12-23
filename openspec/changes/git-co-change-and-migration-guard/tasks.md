# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `history.co_change`, `history.migrations`, and `history.on_shallow_history` config types (`window_commits`, `min_history_commits`, `max_files_per_commit`, `min_co_change_count`, `min_confidence`, `decay_half_life_commits`, `ignore_paths`, `allow_pairs`, `rules`, `heuristic_enabled`, `heuristic_window_commits`, `min_migrated_sites`, `max_remaining_report`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults, bounds, and Luau overrides.
- [ ] 1.2 Add CLI flags `--co-change`, `--no-co-change`, `--co-change-window`, `--migration-guard`, and `--no-migration-guard` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag, env, and config order.

## 2. Co-Change Miner and Cache

- [ ] 2.1 Build streaming git log parsing (`--no-merges --name-only -n`), `max_files_per_commit` skipping, recency decay, and deleted-file pruning in `kiban-arch`.
  Verify temp-repo tests check support counts, confidence ratios, and bulk-commit skips.
- [ ] 2.2 Cache sparse pair maps in `.kiban/cache/` by `(HEAD_hash, config_hash)` with `allow_pairs` and `ignore_paths` filters.
  Verify cache tests skip `git log` on repeat runs at the same `HEAD` and reset on new commits or config edits.

## 3. Migration Guard and Shallow Clones

- [ ] 3.1 Build declarative `history.migrations.rules` checks and heuristic call-replacement scans using `kiban-index` references.
  Verify tests report exact remaining straggler call sites in both modes.
- [ ] 3.2 Detect shallow clones and short histories to emit `EvidenceStatus::DegradedHistory`, `on_shallow_history`, and `--require-evidence` failures.
  Verify fixture tests run on shallow (`--depth 1`) and full temp git repos.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
