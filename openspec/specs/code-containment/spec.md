# code-containment Specification

## Purpose

Defines copy-containment rules that forbid sensitive tokens, patterns, or duplicated snippets outside designated owning paths.

## Requirements

### Requirement: Zero-Import Protected-Code Containment

`kiban-arch` SHALL run `containment` rules (`code`, `not_in`, `allow`) across Tier 1, Tier 2, and Tier 3 clone matchers.
It SHALL flag copied protected code even when zero import edges exist.

#### Scenario: Copied protected function in blocked path fails check

- **WHEN** code matching `crates/auth/src/verify.rs#verify_token` is copied with renamed locals into `crates/public/src/dup.rs` under `not_in`
- **THEN** `kiban check` reports a containment hit naming both spans

#### Scenario: Explicit allow glob skips approved copy

- **WHEN** a matching copy sits in a path matched by the rule `allow` list
- **THEN** `kiban-arch` skips the containment error for that path

### Requirement: Idle Containment Rule Checks

`kiban-arch` SHALL flag containment rules whose `code` target matches zero symbols or whose `not_in` glob matches zero files at `on_idle`.

#### Scenario: Renamed target symbol triggers idle error

- **WHEN** a rule sets `on_idle = "error"` and its `code` symbol does not exist
- **THEN** `kiban check` fails with an idle-rule error naming the stale target

#### Scenario: Per-rule idle setting overrides global default

- **WHEN** global `containment.on_idle` is `"warn"` and one rule sets `on_idle = "ignore"`
- **THEN** `kiban-arch` skips idle alerts for that rule while warning on others

### Requirement: Configurable Containment Controls

All containment tiers, token weights, similarity cutoffs, allow lists, `because` notes, and severities SHALL accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Rule limits matching to Tier 1 and Tier 2

- **WHEN** a rule sets `tiers = { 1, 2 }` and `min_similarity = 0.90`
- **THEN** `kiban-arch` runs only Tier 1 and Tier 2 matchers at that cutoff

#### Scenario: Containment hit shows rationale note

- **WHEN** a rule defines a `because` string and a hit occurs
- **THEN** both CLI and Language Server Protocol (LSP) output include that `because` text
