# Tasks

## 1. Outlier Call-Site Checks

- [x] 1.1 Build call-site bag tags (`USAGE:`, `CONTEXT:`, field IDs, parent, siblings, error/lock/timeout wraps) and Inverse Document Frequency (IDF) weights in `kiban-arch`.
  Verify unit tests assert stable bags and IDF weights across Rust, TypeScript, Go, and Swift.
- [x] 1.2 Build `O(1)` size pruning (`1e-4` epsilon) and complete-linkage Jaccard groups with custom `min_sites`, `dominant_ratio`, and `distance_threshold`.
  Verify corpus tests keep false alerts under 5% at default cutoffs.

## 2. Plane C Resource Tags and Cross-Path Drift

- [x] 2.1 Build built-in and [.kiban/init.luau][kiban-init] tag rules (`table:*`, `cache:*`, `http:*`, `queue:*`, `fs:*`, `effect:*`) and rare-tag groups with two-stage Abstract Syntax Tree (AST) checks.
  Verify tests catch tag groups and skip random strings.
- [x] 2.2 Build `AxisCoverage` (`(k - 1) / k`), `n - 1` sibling drift, paired-write checks, and `prefix:*` cache purge symmetry.
  Verify golden tests pass for all four checks and Luau overrides.

## 3. Dual-Root Reachability and Health Score

- [x] 3.1 Build five-source roots, closed-world walks, and dual Breadth-First Search (BFS) (`Roots::Everything` vs `Roots::ProductionOnly`) for `Unused`, `UsedOnlyByTests`, and `OrphanedModule`.
  Verify tests split all three classes and read custom `reachability.roots`.
- [x] 3.2 Build five base scores, all 15 penalties, `--explain` output, `min_confidence` filters, and dual unused-param `EditPlan` fixes (`_` prefix and caller trim).
  Verify tests cover traits, Foreign Function Interface (FFI) tags, address-taken functions, `pad*`, stubs, and unkeyed literals.
- [x] 3.3 Build the Bayesian health score (`PRIOR_LINES = 2000`, half-life decay, coverage geometric mean) in `kiban-core` and show it in `kiban check` and `kiban arch`.
  Verify tests check smooth growth, small-repo scores, and coverage weights.

## 4. Surfaces and Bundle Contract

- [x] 4.1 Wire drift and dead-code checks into `kiban check`, `kiban arch`, `kiban lsp`, and `kiban mcp` (`kiban_callers` and `kiban_architecture`) at `warn`.
  Verify all four surfaces report exact same hits on shared fixtures.
- [x] 4.2 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, crate rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
