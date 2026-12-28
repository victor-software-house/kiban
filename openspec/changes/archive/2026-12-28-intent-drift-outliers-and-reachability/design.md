# Design: Intent Drift, Outliers, and Dead-Code Reachability

## Overview

Slice S7 adds statistical intent-drift checks (Plane C) and confidence-scored reachability to `kiban-arch`, plus a shrinkage health score in `kiban-core`.
Every check runs offline on `kiban-index` syntax facts and accepts richer edges when `kiban-lsp-client` (S8) runs.

Per the [roadmap][roadmap-adr], no threshold or penalty is hardcoded.
Every cutoff, weight, pattern, root rule, base score, penalty, and prior ships sane defaults.
Users override any value in [.kiban/init.luau][kiban-init] and flags.
Base packs default these heuristic checks to `warn` before shared templates raise them to `error` in S9.

## Outlier-First Call-Site Clustering

Most usage tools list common idioms and hide rare cases at the bottom.
`kiban-arch` flips that goal to flag rare outliers that break a strong repo norm.

1. **Context bag per call site:**
   - Collect a multiset of syntax tags at each call site: `USAGE:` role, `CONTEXT:` enclosing block, and Tree-sitter field IDs.
   - Add parent, grandparent, prev sibling, and next sibling kinds plus error, lock, retry, or timeout wrappers.
2. **Inverse Document Frequency (IDF) weights:**
   - Weight each tag by its IDF across all call sites of that symbol so common wrappers do not hide real guards.
3. **Complete-linkage Jaccard clustering:**
   - Run an `O(1)` cardinality check (`min(c1, c2) < max(c1, c2) * tau`, `1e-4` epsilon) to skip distant pairs fast.
   - Cluster sites with complete-linkage Jaccard distance at `distance_threshold` so every pair in a group meets the floor.
4. **Outlier reporting:**
   - Check symbols with at least `min_sites` callers (default `5`) where one group has at least `dominant_ratio` (default `0.80`).
   - Flag each rare outlier with its missing tags and peer spans.

## Plane C: Resource Footprints and Cross-Path Drift

Call-site clustering checks one callee at a time.
Plane C checks shared side effects and parallel paths across functions and files.

1. **Polyglot resource tags:**
   - Built-in Tree-sitter rules tag `table:*`, `cache:*`, `http:*`, `queue:*`, `fs:*`, and `effect:*`.
   - Repos add custom extractors in `.kiban/init.luau` with `kiban-stm` patterns or node predicates.
2. **Rarity-weighted clusters:**
   - Group functions that touch shared resources and rank them by `(rarity ^ 2) * cluster_size * breadth * file_factor * (1 + name_similarity * boost)`.
   - Run two-stage abstract syntax tree (AST) checks on top groups to drop accidental string matches.
3. **Cross-path symmetry rules:**
   - **`AxisCoverage`:** Across `k` peer handlers in a resource group or switch table, check axes like auth, logging, metrics, and validation, ranking missing axes by `(k - 1) / k`.
   - **Sibling `n - 1` drift:** Flag when `n - 1` of `n` sibling calls, struct literals, or option maps share a field or guard that one sibling skips.
   - **Paired writes:** Check that paired writes update together on every normal exit path.
   - **Cache invalidation symmetry:** Match segment-bounded `prefix:*` cache keys and flag write paths that skip the paired cache purge.

## Dual-Root Reachability and Confidence Scoring

Dead-code checks keep false alerts low by pairing dual Breadth-First Search (BFS) with clear score math.

1. **Five-source root discovery:**
   - Seed roots from (1) binary and `main` entries, (2) public exports, and (3) tests and test runners.
   - Also seed from (4) manifest, build-script, and command handlers, plus (5) `.kiban/init.luau` `reachability.roots` globs.
2. **Dual BFS over a closed-world graph:**
   - Walk the test-inclusive symbol graph twice: from `Roots::Everything` and from `Roots::ProductionOnly`.
   - Split unreached items into `Unused` (missed by both), `UsedOnlyByTests` (only tests), and `OrphanedModule` (whole file).
3. **Base scores and 15 evidence penalties:**
   - Start from five base scores: private function `100`, private type or const `95`, internal item `90`, unused param `85`, and orphaned module `70`.
   - Subtract 15 configurable penalties for weak proof: reflection, macro or Foreign Function Interface (FFI) tags, public exports, address-taken functions, and trait methods.
   - Also penalize unkeyed struct literals, `pad*` fields, enum peers, stub or `panic` bodies, dynamic imports, parse-error peers, generated files, reflection tags, `cfg` flags, and partial runs.
   - Hide hits below `min_confidence` (default `80`) and show score math in `--explain`, JSON, and Static Analysis Results Interchange Format (SARIF) output.
   - Report degraded coverage honestly under `--require-evidence`.
4. **Dual unused-parameter fixes:**
   - Offer a safe local `_`-prefix rename `EditPlan` by default and an explicit cross-caller removal `EditPlan` for closed-world private helpers.

## Bayesian Shrinkage Health Score

Tiny repos swing sharply on one warning.
`kiban-core` computes a stable score across active pillars (lint, clones, architecture, drift, reachability):

1. Shrink raw finding density with a Bayesian prior `PRIOR_LINES` (default `2000` lines, configurable).
2. Map each shrunk pillar density to `[0.0, 100.0]` via exponential half-life decay.
3. Combine pillars with a coverage-weighted geometric mean using configured weights and real evidence coverage.

[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
