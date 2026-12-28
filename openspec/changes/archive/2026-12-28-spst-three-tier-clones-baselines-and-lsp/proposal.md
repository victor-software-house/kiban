# Proposal

## Motivation

`kiban-duplicates` now renames all names in one flat table and drops Type-3 gapped or reordered clones.
In [extract.rs][extract-rs], it caps windows at `MAX_WINDOW_STMTS = 12` and blocks at `MAX_CONTAINER_STMTS = 256`.
It also counts punctuation in token caps and keys `.kiban/baseline.toml` by brittle exact hashes in [index.rs][index-rs].

Meanwhile, [duplicates.rs][duplicates-rs] limits `kiban lsp` buffers to single-file checks.
[convert.rs][convert-rs] omits `DiagnosticRelatedInformation`, and [engine.rs][engine-rs] turns off clone checks under `--changed`.
Whole-repo checks in [the roadmap][roadmap] need Type-1, Type-2, and Type-3 clone checks, steady baselines, and live cross-file editor hits.

## Changes

- Swap flat renaming in `kiban-duplicates` for a Scope-Partitioned Parameterized Syntax Tree (SPST) engine.
  Use five lexical spaces, `O(N)` Baker renaming over the lowest common ancestor, algebraic rules, and noise guards.
- Add full Tier-1 prefix-sum windows, Tier-2 gapped sibling chains, and positional-filtered Tier-3 checks.
  Include tri-state triage, maximum spanning tree (MST) groups, and shared-copy hints.
- Move `.kiban/baseline.toml` matching to a 3-tier shape cascade (`exact`, `shift_tolerant`, depth-2 AST-shape).
  Add a 5-signal Dice and longest common subsequence (LCS) tiebreak plus zero-file `--baseline-from-ref <git-ref>` PR gates.
- Upgrade `kiban lsp` with background `kiban-index` warmup, debounced `didChange` peer refresh on `dup_hash` and `stub_hash` changes, and `DiagnosticRelatedInformation`.
  Add diff-suppressed peer sends and cross-file checks under `kiban check --changed`.

## Capabilities

### New Capabilities

- `clone-detection`: Three-tier SPST clone checks, noise guards, shared-copy hints, 3-tier baselines with Dice-LCS tiebreaks, and `--baseline-from-ref` gates.
- `cross-file-lsp`: Background index warmup, debounced cross-file LSP hits with `DiagnosticRelatedInformation`, syntax-error peer guards, and `--changed` clone checks.

### Modified Capabilities

None.

## Impact

- Catches Type-1, Type-2, and Type-3 clones of any block size with no false hits from callees, punctuation, or boilerplate.
- Keeps baselines steady across line shifts, renames, and moves while adding zero-file PR gates.
- Sends live cross-file clone hits in editors and `--changed` CI runs.
  Every limit, space, and algebraic rule stays tunable in `.kiban/init.luau` and CLI flags.

[convert-rs]: ../../../../crates/cli/src/lsp/convert.rs
[duplicates-rs]: ../../../../crates/engine/src/engine/duplicates.rs
[engine-rs]: ../../../../crates/engine/src/engine.rs
[extract-rs]: ../../../../crates/duplicates/src/extract.rs
[index-rs]: ../../../../crates/duplicates/src/index.rs
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
