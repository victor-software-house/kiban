# `dead-code-reachability` Specification

## Purpose

Defines dual-graph static and optional semantic reachability analysis, honest partial-evidence reporting, and `--require-evidence` gating for dead-code checks.

## Requirements

### Requirement: Dual-Root Dead-Code Reachability

`kiban-arch` SHALL discover roots from five sources and run dual Breadth-First Search (BFS) (`Roots::Everything` vs `Roots::ProductionOnly`) over a test-inclusive graph.
It SHALL classify unreached items as `Unused`, `UsedOnlyByTests`, or `OrphanedModule`.

#### Scenario: Helper called only in tests gets test-only class

- **WHEN** a prod helper is called in `tests/` with zero paths from prod roots
- **THEN** `kiban arch` reports it as `UsedOnlyByTests` rather than `Unused`

#### Scenario: Unreached file reports one orphaned module

- **WHEN** a source file has zero incoming imports or refs from either root set
- **THEN** `kiban check` emits one `OrphanedModule` finding for that file

### Requirement: Confidence Scoring and Precision Guards

`kiban-arch` SHALL score dead code from five base scores minus 15 configurable penalties, filter by `min_confidence`, and emit dual unused-parameter fixes (`_` prefix and cross-caller removal).

#### Scenario: Trait method penalty suppresses false positive

- **WHEN** a method implements a trait or interface with no direct calls
- **THEN** the conformance penalty drops confidence below `min_confidence = 80`

#### Scenario: Unused private parameter offers two fixes

- **WHEN** a private helper has an unused parameter called from three internal sites
- **THEN** `kiban` offers a default `_`-prefix `EditPlan` and an opt-in cross-caller removal `EditPlan`

### Requirement: Bayesian Shrinkage Health Score and Overrides

`kiban-core` SHALL compute a Bayesian shrinkage health score with `PRIOR_LINES`, half-life decay, and coverage-weighted geometric mean.
All reachability roots, scores, penalties, and priors SHALL accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Bayesian prior steadies small-repo health score

- **WHEN** a 100-line crate has one warning under default `PRIOR_LINES = 2000`
- **THEN** shrinkage blends the density with the prior so scores avoid sharp swings

#### Scenario: Custom root glob keeps plugin entry live

- **WHEN** `.kiban/init.luau` adds a plugin glob to `reachability.roots`
- **THEN** `kiban-arch` seeds BFS from matching symbols and marks their callees live
