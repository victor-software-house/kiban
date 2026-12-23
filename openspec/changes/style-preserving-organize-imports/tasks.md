# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `imports.organize` and `imports.auto_import` config types (`enabled`, `group_strategy`, `groups`, `sort_mode`, `default_sort_mode`, `min_sort_confidence`, `side_effect_boundary`, `merge_duplicates`, `remove_unused`, `prefer_direct_over_barrel`, `avoid_scc_cycles`, `rank_weights`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and Luau overrides.
- [ ] 1.2 Add CLI flags `--organize-imports`, `--import-groups`, and `--import-sort` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag, env, and config order.

## 2. Grouping, Comments, and Sort Scores

- [ ] 2.1 Extract leading import runs from syntax trees with blank-line splits, `groups` rules, side-effect fences, and comment attachment.
  Verify unit tests check comment safety and side-effect fences.
- [ ] 2.2 Compute normalized inversion sort scores for `lex_sensitive`, `lex_insensitive`, `natural`, and `path_depth`, plus duplicate import merging.
  Verify property tests show running organize twice gives the same bytes.

## 3. Canonical Ranking and Cycle Checks

- [ ] 3.1 Build canonical export grouping and auto-import ranking backed by `kiban-arch` strongly connected component reachability and `protected` rules.
  Verify graph tests skip cyclic barrels in favor of acyclic direct imports.
- [ ] 3.2 Wire the organizer into `EditPlan` for `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`).
  Verify CLI and LSP tests emit byte-identical edits on every fixture.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
