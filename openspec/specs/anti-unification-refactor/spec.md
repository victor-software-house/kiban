# anti-unification-refactor Specification

## Purpose

Defines cross-file anti-unification refactor planning, 8-bit dataflow capture analysis, and net size-gain checks for extracting shared helpers from clone clusters.

## Requirements

### Requirement: Cross-File Syntax-Tree Anti-Unification

`kiban-duplicates` SHALL compute a Concrete Syntax Tree (CST) anti-unifier across Tier 1, Tier 2, and Tier 3 clone sets.
It SHALL rename inner locals and bind new parameters only when all sites match and no inner local leaks.

#### Scenario: Near-miss sites merge with one parameter

- **WHEN** two functions share a five-line check that differs only in one string
- **THEN** `kiban refactor` builds one shared helper and updates both call sites in an `EditPlan`

#### Scenario: Leaking inner local stops unsafe edit

- **WHEN** a block defines a local that later code reads with no valid return path
- **THEN** anti-unification rejects the edit and returns a `not_applicable_reason` code

### Requirement: Dataflow Matrix, Dead-Write Pruning, and Exit Synthesis

`kiban-duplicates` SHALL classify variables with an 8-bit 69-case dataflow table supporting `best_effort` recovery.
It SHALL prune overwritten outputs and synthesize minimal exits, including six-way Rust `ReturnKind`.

#### Scenario: Overwritten variable drops from return tuple

- **WHEN** a variable written inside a region is overwritten on every path before its next read
- **THEN** dead-write pruning omits it from the helper return signature

#### Scenario: Early Result propagation picks TRY_OPERATOR kind

- **WHEN** a Rust block uses `?` and returns no final value
- **THEN** exit synthesis picks `ReturnKind::TRY_OPERATOR` and emits a `Result<(), E>` helper

### Requirement: Return-on-Investment Gate and Declarative Knobs

`kiban-duplicates` SHALL enforce leaf-compression return on investment (ROI) bounds, parameter caps, and cycle-free module placement.
Every ratio and cap SHALL accept overrides in `.kiban/init.luau` and flags.

#### Scenario: High parameter count fails ROI gate

- **WHEN** a clone needs six parameters above default `max_total_params = 5`
- **THEN** `kiban refactor` emits `not_applicable_reason = "too_many_parameters"` with counts

#### Scenario: Custom Luau ROI multiplier overrides default

- **WHEN** `.kiban/init.luau` sets `refactor.roi_multiplier = 1.25` and `refactor.max_total_params = 7`
- **THEN** `kiban refactor` applies both values without code edits
