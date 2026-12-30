# `template-rule-parity` Specification

## Purpose

Defines native `@std/rust` parity with shared repository syntax rules and promotion of verified heuristic packs to error severity.

## Requirements

### Requirement: Complete Pattern Rule Parity

`kiban-engine` and `kiban-stm` SHALL ship all `48` template pattern rule IDs (`27` Rust, `1` Shell, `10` Nix, `10` Swift) in `@std/*` packs.
Each rule SHALL accept `.kiban/init.luau` overrides (`severity`, `allow`, and rule limits) and match legacy `.ast-grep` fixtures.

#### Scenario: Ported Nix and Swift rules match fixtures

- **WHEN** `kiban check` runs on the legacy Nix and Swift `.ast-grep` fixtures
- **THEN** `kiban check` flags every expected span and stays clean on valid files

#### Scenario: Luau override changes ported rule behavior

- **WHEN** `.kiban/init.luau` sets `severity = "warn"`, threshold limits, or an `allow` pattern on a ported Rust rule
- **THEN** `kiban check` and `kiban lsp` apply that override together

#### Scenario: Two-tier Rust hygiene rules report warning and error levels

- **WHEN** a Rust block has two early-return guards or a struct projects two fields under default `@std/rust` settings
- **THEN** `kiban check` reports a `warn` diagnostic, and setting `warn_guards = 0` or `warn_fields = 0` disables the warning tier while preserving the error tier

#### Scenario: Text macro, snapshot assertion, and redundant bok default rules match template defaults

- **WHEN** Rust code calls `format!` inside `text!`/`doc!`/`skill!`/`topic!` or `Text::plain`, binds a mutable `Text`/`Document`/`List` builder, passes `indoc!`/`formatdoc!` directly to test `assert_eq!`, or annotates an `Option<T>` field with plain `#[bok(default)]` without `#[bok(required)]`
- **THEN** `kiban check` reports the matching `rust/*` diagnostic at its default severity and honors `disable`, `severity`, `allow`, and typed `configure` overrides

### Requirement: Full Structure Check Parity

`kiban-engine` SHALL enforce `[test_files]` caps, relative `../` Cargo path dep checks, `.fixture`/`.txt` suffix checks, `musl` allocator guards, `harness = false` `[[test]]` filters, and non-Rust limits.
All limits and allow lists SHALL accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Relative path dep outside workspace fails check

- **WHEN** `Cargo.toml` lists a `../outside-crate` path dep not in `allow_paths`
- **THEN** `kiban check` reports a structure error naming the line and dep key

#### Scenario: Custom test target with harness false passes filter

- **WHEN** `Cargo.toml` declares a `[[test]]` entry with `harness = false`
- **THEN** the structure check filters that target with no false layout error

#### Scenario: Non-Rust file over configured cap fails check

- **WHEN** a Swift or Nix file exceeds its configured line cap in `.kiban/init.luau`
- **THEN** `kiban check` reports the line cap hit and active limit

### Requirement: Strict Profiles and Legacy Cutover

`kiban` SHALL offer strict profiles raising heuristic packs (Tier-3 clones, outliers, resource clusters, `AxisCoverage`, dual breadth-first search (BFS) reachability) and ignore/disable gates to `error`.
This repo SHALL cut over off `.ast-grep/` and `structure-baseline.toml`.

#### Scenario: Strict profile raises heuristic and ignore hits to error

- **WHEN** `.kiban/init.luau` enables the strict profile on a repo with an unbaselined Tier-3 clone or unused ignore
- **THEN** `kiban check` reports both at `error` level and exits non-zero

#### Scenario: Base pack keeps heuristic rules at warn

- **WHEN** a repo uses base `@std/*` packs without the strict profile
- **THEN** heuristic packs report at `warn` level unless raised in `.kiban/init.luau`
