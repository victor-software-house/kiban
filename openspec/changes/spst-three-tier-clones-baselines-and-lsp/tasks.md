# Tasks

## 1. Five-Space Norms and Noise Guards

- [ ] 1.1 Swap flat renaming in [extract.rs][extract-rs] for Scope-Partitioned Parameterized Syntax Tree (SPST) five-space norms (`Value`, `Member`, `Label`, `Type`, `SelfName`).
  Add `O(N)` Baker renaming over the lowest common ancestor and tunable callee keeping or skeleton mode.
  Verify golden tests keep distinct callees apart while matching renamed and recursive twins.
- [ ] 1.2 Add tunable algebraic rules for commutative and mirrored ops plus noise guards.
  Cover zero-weight delimiters, class-body window skips, Swift stored-prop and dual-label param guards, and constructor or docstring skips.
  Verify fixture tests pass across Rust, Swift, TypeScript, Go, Nix, Luau, and Bash.

## 2. Three-Tier Clone Checks and Shared-Copy Ranking

- [ ] 2.1 Build Tier-1 `O(N)` prefix-sum token windows (dropping `12`-statement and `256`-block caps) with 64/128-bit keys and exact bijection checks.
  Verify large-block fixtures (`> 300` statements) find exact and renamed clones in linear time.
- [ ] 2.2 Build Tier-2 gapped chains with cross-gap bijection checks and Tier-3 positional multiset checks with tri-state triage.
  Add z-score and repeat ratio (`rnr_min`) filters, maximum spanning tree (MST) groups, and shared-copy rank.
  Verify Type-1, Type-2, and Type-3 corpus tests and speed checks.

## 3. Three-Tier Baselines and `--baseline-from-ref`

- [ ] 3.1 Move baseline checks in [index.rs][index-rs] and `kiban-core` to 3-tier `BLAKE3` hashes (`exact`, `shift_tolerant`, depth-2 AST-shape `structural` with extract tier).
  Add the 5-signal Dice and longest common subsequence (LCS) tiebreak cascade.
  Verify line-shift, rename, move, and tie-break unit tests pass cleanly.
- [ ] 3.2 Build `--baseline-from-ref <git-ref>` with in-RAM git blob reads and temp detached worktrees (`core.hooksPath=/dev/null`, `GIT_LFS_SKIP_SMUDGE=1`, crash-safe cleanup under `panic = "abort"`).
  Verify tests check PR gating and temp worktree cleanup.

## 4. Live Cross-File LSP and `--changed` Scope

- [ ] 4.1 Upgrade [session.rs][session-rs], [convert.rs][convert-rs], and [duplicates.rs][duplicates-rs] with background `kiban-index` warmup and debounced `didChange` peer refresh.
  Add `dup_hash` and `stub_hash` cutoffs, syntax-error peer guards, diff-suppressed peer sends, and LSP 3.17 `DiagnosticRelatedInformation`.
  Verify LSP tests in [lsp_and_ide.rs][lsp-and-ide-rs] cover warmup, debounce, related info, and syntax-error guards.
- [ ] 4.2 Turn on cross-file clone checks for `FileScope::Changed` in [engine.rs][engine-rs] via `kiban-index`.
  Verify `kiban check --changed` spots new clones against unchanged files and skips old clone pairs.

## 5. Bundle Contract and Checks

- [ ] 5.1 Expose all clone, baseline, and LSP knobs in `.kiban/init.luau` and CLI flags.
  Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.

[agents-md]: ../../../AGENTS.md
[convert-rs]: ../../../crates/cli/src/lsp/convert.rs
[duplicates-rs]: ../../../crates/engine/src/engine/duplicates.rs
[engine-rs]: ../../../crates/engine/src/engine.rs
[extract-rs]: ../../../crates/duplicates/src/extract.rs
[index-rs]: ../../../crates/duplicates/src/index.rs
[lsp-and-ide-rs]: ../../../crates/cli/tests/it/lsp_and_ide.rs
[session-rs]: ../../../crates/cli/src/lsp/session.rs
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
