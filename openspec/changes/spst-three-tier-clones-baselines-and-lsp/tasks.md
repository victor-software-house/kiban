# Tasks

## 1. Five-Space Norms and Noise Guards

- [x] 1.1 Swap flat renaming in [extract.rs][extract-rs] for Scope-Partitioned Parameterized Syntax Tree (SPST) five-space norms (`Local`, `Member`, `Label`, `TypeName`, `SelfName`).
  Add `O(N)` Baker renaming over the lowest common ancestor and tunable callee keeping or skeleton mode.
  Verify golden tests keep distinct callees apart while matching renamed and recursive twins.
  - Evidence: Built [spst.rs][spst-rs].
    Added unit tests ([spst-tests][spst-tests]) and CLI tests ([clones-and-lsp][clones-and-lsp]).
- [x] 1.2 Add tunable algebraic rules for commutative and mirrored ops plus noise guards.
  Cover zero-weight delimiters, class-body window skips, Swift stored-prop and dual-label param guards, and constructor or docstring skips.
  Verify fixture tests pass across Rust, Swift, TypeScript, Go, Nix, Luau, and Bash.
  - Evidence: Ran `cargo test --workspace --all-features`.
    All seven language suites pass.

## 2. Three-Tier Clone Checks and Shared-Copy Ranking

- [x] 2.1 Build Tier-1 `O(N)` prefix-sum token windows (dropping `12`-statement and `256`-block caps) with 64/128-bit keys and exact bijection checks.
  Verify large-block fixtures (`> 300` statements) find exact and renamed clones in linear time.
  - Evidence: Rebuilt [extract.rs][extract-rs] with prefix-sum windows.
    Tested big blocks in [clones-and-lsp][clones-and-lsp].
- [x] 2.2 Build Tier-2 gapped chains with cross-gap bijection checks and Tier-3 positional multiset checks with tri-state triage.
  Add z-score and repeat ratio (`rnr_min`) filters, maximum spanning tree (MST) groups, and shared-copy rank.
  Verify Type-1, Type-2, and Type-3 corpus tests and speed checks.
  - Evidence: Added Tier-2, Tier-3, repeat checks, MST groups, and copy rank in [tiers.rs][tiers-rs].
    Unit tests live in [tiers-tests][tiers-tests].

## 3. Three-Tier Baselines and `--baseline-from-ref`

- [x] 3.1 Move baseline checks in [index.rs][index-rs] and `kiban-core` to 3-tier `BLAKE3` hashes (`exact`, `shift_tolerant`, depth-2 AST-shape `structural` with extract tier).
  Add the 5-signal Dice and longest common subsequence (LCS) tiebreak cascade.
  Verify line-shift, rename, move, and tie-break unit tests pass cleanly.
  - Evidence: Built `StructuralBaseline` and tiebreaks in [baseline.rs][baseline-rs].
    Unit tests live in [baseline-tests][baseline-tests].
- [x] 3.2 Build `--baseline-from-ref <git-ref>` with in-RAM git blob reads and temp detached worktrees (`core.hooksPath=/dev/null`, `GIT_LFS_SKIP_SMUDGE=1`, crash-safe cleanup under `panic = "abort"`).
  Verify tests check PR gating and temp worktree cleanup.
  - Evidence: Built `TempRefWorktree` and blob reads in [baseline-ref][baseline-ref].
    Wired `--baseline-from-ref` into `kiban check`.

## 4. Live Cross-File LSP and `--changed` Scope

- [x] 4.1 Upgrade [session.rs][session-rs], [convert.rs][convert-rs], and [duplicates.rs][duplicates-rs] with background `kiban-index` warmup and debounced `didChange` peer refresh.
  Add `dup_hash` and `stub_hash` cutoffs, syntax-error peer guards, diff-suppressed peer sends, and LSP 3.17 `DiagnosticRelatedInformation`.
  Verify LSP tests in [clones-and-lsp][clones-and-lsp] cover warmup, debounce, related info, and syntax-error guards.
  - Evidence: Built warmup in [workspace.rs][workspace-rs] and peer refresh in [session.rs][session-rs].
    Added related spans in [convert.rs][convert-rs].
- [x] 4.2 Turn on cross-file clone checks for `FileScope::Changed` in [engine.rs][engine-rs] via `kiban-index`.
  Verify `kiban check --changed` spots new clones against unchanged files and skips old clone pairs.
  - Evidence: Loaded unchanged fragments in [engine.rs][engine-rs].
    Verified `--changed` runs in [clones-and-lsp][clones-and-lsp].

## 5. Bundle Contract and Checks

- [x] 5.1 Expose all clone, baseline, and LSP knobs in `.kiban/init.luau` and CLI flags.
  Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.
  - Evidence: Updated flags, `SkillDoc`, snapshots, docs, and [s2-changeset][s2-changeset].
    All 220 integration, unit, alloc, and doc tests pass.

[agents-md]: ../../../AGENTS.md
[baseline-ref]: ../../../crates/engine/src/baseline_ref.rs
[baseline-rs]: ../../../crates/core/src/plan/baseline.rs
[baseline-tests]: ../../../crates/core/src/plan/baseline/tests.rs
[clones-and-lsp]: ../../../crates/cli/tests/it/clones_and_lsp.rs
[convert-rs]: ../../../crates/cli/src/lsp/convert.rs
[duplicates-rs]: ../../../crates/engine/src/engine/duplicates.rs
[engine-rs]: ../../../crates/engine/src/engine.rs
[extract-rs]: ../../../crates/duplicates/src/extract.rs
[index-rs]: ../../../crates/duplicates/src/index.rs
[s2-changeset]: ../../../.changeset/s2-spst-clones-baselines-lsp.md
[session-rs]: ../../../crates/cli/src/lsp/session.rs
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
[spst-rs]: ../../../crates/duplicates/src/spst.rs
[spst-tests]: ../../../crates/duplicates/src/spst/tests.rs
[tiers-rs]: ../../../crates/duplicates/src/tiers.rs
[tiers-tests]: ../../../crates/duplicates/src/tiers/tests.rs
[workspace-rs]: ../../../crates/cli/src/lsp/workspace.rs
