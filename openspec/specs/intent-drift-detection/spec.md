# intent-drift-detection Specification

## Purpose

Defines outlier-first call-site clustering, resource-group consistency, axis checks, sibling drift diagnostics, and empirical-Bayes shrinkage health scores.

## Requirements

### Requirement: Outlier-First Call-Site Clustering

`kiban-arch` SHALL cluster call sites with inverse document frequency (IDF) feature bags, `O(1)` cardinality pruning, and complete-linkage Jaccard distance.
It SHALL report minority outliers when a dominant cluster meets `min_sites` and `dominant_ratio`.

#### Scenario: Missing timeout guard surfaces as call-site outlier

- **WHEN** nine callers of `http_fetch` use a timeout guard and one caller omits it under `min_sites = 5` and `dominant_ratio = 0.80`
- **THEN** `kiban check` flags the unguarded site and names the dominant wrapper tags

#### Scenario: Split call styles below ratio produce no alert

- **WHEN** ten callers split across three clusters with largest share `0.40`
- **THEN** `kiban-arch` emits zero outlier alerts

### Requirement: Resource Footprints and Cross-Path Drift

`kiban-arch` SHALL extract resource tags across languages and cluster peers with rarity weights and two-stage Abstract Syntax Tree (AST) checks.
It SHALL flag `AxisCoverage`, `n - 1` sibling, paired-write, and `prefix:*` cache drift.

#### Scenario: Parallel handler skipping auth axis is flagged

- **WHEN** four of five handlers touching `table:orders` call an auth check and one skips it
- **THEN** `kiban-arch` flags an `AxisCoverage` gap ranked at `4/5` with peer spans

#### Scenario: Missing cache purge fails check

- **WHEN** a mutation updates `table:users` without purging `cache:user:*` like peer writers
- **THEN** `kiban check` flags cache-symmetry drift citing a peer writer

### Requirement: Declarative Intent-Drift Configuration

Every cluster cutoff, IDF option, resource rule, weight, symmetry rule, and severity SHALL ship `warn` defaults and accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Custom Luau resource rule tags domain queue

- **WHEN** `.kiban/init.luau` adds a `queue:*` rule and one handler skips the retry guard used by four peers
- **THEN** `kiban-arch` tags that queue and flags the outlier handler

#### Scenario: Raising minimum callers skips small-sample alert

- **WHEN** `.kiban/init.luau` sets `intent_drift.min_sites = 12` for a symbol with six callers
- **THEN** `kiban-arch` skips outlier reporting for that symbol
