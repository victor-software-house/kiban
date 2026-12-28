# Proposal

## Motivation

Boundary rules and clone checks still miss subtle bugs.
One caller drops a timeout or lock used by ninety percent of peers.
A new handler skips an auth check or cache purge, or dead code piles up behind tests.

Naive dead-code tools flood teams with false alerts on trait methods, foreign exports, and small crates.
The [roadmap][roadmap-adr] puts outlier drift, resource checks, dual Breadth-First Search (BFS) reachability, and health scores in slice S7.

## Changes

- Add outlier-first complete-linkage Jaccard call-site checks to `kiban-arch` using frequency-based weights and `O(1)` size pruning.
- Add Plane C resource tags (`table:*`, `cache:*`, `http:*`, `queue:*`, `fs:*`, `effect:*`) and rare-tag clusters with two-stage Abstract Syntax Tree (AST) checks.
- Add `AxisCoverage` (`(k - 1) / k`), intra-function `n - 1` sibling drift, paired-write checks, and `prefix:*` cache purge symmetry.
- Add five-source roots and dual-BFS walks (`Roots::Everything` vs `Roots::ProductionOnly`) for `Unused`, `UsedOnlyByTests`, and `OrphanedModule`.
- Add five base scores, 15 inspectable penalties, trait and foreign-export guards, and dual unused-param fixes (`_` prefix vs caller trim).
- Add a Bayesian health score (`PRIOR_LINES = 2000`, half-life decay, coverage geometric mean) in `kiban-core`.
- Expose every cutoff, weight, penalty, tag rule, root glob, and prior in [.kiban/init.luau][kiban-init] and flags, defaulting to `warn`.

## Capabilities

### New Capabilities

- `intent-drift-detection`: Outlier-first frequency-weighted Jaccard call clustering, resource tags, `AxisCoverage`, `n - 1` drift, paired writes, and cache symmetry.
- `dead-code-reachability`: Five-source roots, dual-BFS walks (`Unused`, `UsedOnlyByTests`, `OrphanedModule`), open penalties, dual param fixes, and Bayesian health scores.

### Modified Capabilities

None.

## Impact

- Extends `kiban-arch`, `kiban-core`, `kiban-luau`, `kiban-engine`, and `kiban-cli` with zero external graph or math crates.
- Surfaces findings across `kiban check`, `kiban arch`, `kiban lsp`, and `kiban mcp`.
- Updates [skill.rs][cli-skill], `CommandMeta`, [AGENTS.md][agents-md], `docs/`, rustdoc, and `.changeset/` in lockstep under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
