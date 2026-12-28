# architecture-boundaries Specification

## Purpose

Defines declarative and observed architecture layer rules, cycle detection, and cycle-breaker ranking.
Also covers Cargo feature cycle checks, dependency structure matrices, diff guards, and line-anchor checks.

## Requirements

### Requirement: Polyglot Module Graph and Boundary Contracts

`kiban-arch` SHALL build module graphs for Rust, TypeScript, JavaScript, Go, Swift, Nix, Shell, and Luau.
It SHALL enforce `.kiban/init.luau` rules for `layers`, `forbidden`, `independence`, `$1` slices, `protected`, `required`, and Stable Dependencies Principle (SDP) checks.

#### Scenario: Forbidden upward layer import fails check

- **WHEN** a lower-layer module imports a symbol from an upper layer in `architecture.layers`
- **THEN** `kiban check` reports the source, target, import span, and `because` note

#### Scenario: Stale import waiver fails audit

- **WHEN** an `ignore_imports` waiver matches zero edges in the current graph
- **THEN** `kiban check` reports a stale waiver at `on_stale_waiver`

#### Scenario: Slice rule blocks cross-feature imports

- **WHEN** an `independence` rule uses `$1` and `src/features/billing/mod.rs` imports `src/features/auth/internal.rs`
- **THEN** `kiban-arch` reports a slice violation between `billing` and `auth`

### Requirement: Iterative Kosaraju Cycle Detection and Breakers

`kiban-arch` SHALL find module cycles and transitive Cargo `[features]` loops via an iterative Kosaraju strongly connected component (SCC) pass.
It SHALL nominate minimum-cut edges to break each cycle and block prod crates from turning on test features.

#### Scenario: Multi-module cycle reports minimum-cut breaker

- **WHEN** three modules form a loop with five forward edges and one reverse edge
- **THEN** `kiban arch` reports the SCC and picks the single reverse edge as the breaker

#### Scenario: Transitive Cargo feature cycle is caught

- **WHEN** Cargo feature `a` turns on `b` and `b` turns on `a` across crates
- **THEN** `kiban check` reports the full transitive feature cycle

#### Scenario: Prod crate turning on test feature fails check

- **WHEN** a prod `Cargo.toml` edge turns on a feature matching `test_feature_patterns`
- **THEN** `kiban check` flags that manifest edge

### Requirement: Observed Boundaries and Diff Guards

`kiban-arch` SHALL flag first-ever directory or crate crossings and diff regressions during `--changed` and `--baseline-from-ref` runs.

#### Scenario: Unconfigured repo flags first-ever crossing

- **WHEN** a branch adds the first import from `src/api/` to `src/db/` against `main`
- **THEN** `kiban check --baseline-from-ref main` reports an `arch/observed-boundary` finding

#### Scenario: Added disable directive triggers diff guard

- **WHEN** a diff adds a new inline disable or weakens a `.kiban/init.luau` rule level
- **THEN** `kiban check --changed` flags the added hunk

### Requirement: Evidence Honesty and Dependency Matrix

`kiban-arch` SHALL report presence and absence coverage separately and fail under `--require-evidence` when coverage drops.
It SHALL emit a Dependency Structure Matrix (DSM) in `json`, `ascii`, and `html`.

#### Scenario: Syntax error fails strict evidence mode

- **WHEN** a workspace file has a parse error and the user runs `kiban arch --require-evidence`
- **THEN** `kiban arch` lists the degraded checks and exits non-zero

#### Scenario: DSM groups cyclic nodes into one SCC block

- **WHEN** the user runs `kiban arch dsm --format ascii` on a workspace with one cycle
- **THEN** `kiban arch dsm` places cyclic modules together and prints stable output

### Requirement: Markdown Relative Line-Anchor Checks

`kiban-arch` SHALL check that relative Markdown `#L<line>` and `#L<start>-L<end>` links point to real files within line bounds.

#### Scenario: Out-of-bounds line link fails check

- **WHEN** a spec links to `../../../Cargo.toml#L9999` past the end of the file
- **THEN** `kiban check` reports a broken line link with the real line count

#### Scenario: Valid line range passes check

- **WHEN** a Markdown file links to an existing file with `#L1-L20` inside bounds
- **THEN** the line-anchor check passes with zero findings

### Requirement: Declarative Architecture Configuration

Every cap, coupling limit, cycle-breaker weight, observed depth, diff guard, and evidence mode SHALL ship sane defaults and accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Custom fan-out cap overrides default

- **WHEN** `.kiban/init.luau` raises `max_fan_out` for a facade glob
- **THEN** `kiban-arch` applies that cap only to matching files

#### Scenario: Policy test examples check rule logic

- **WHEN** a rule declares `examples = { allow = {...}, deny = {...} }` and a `deny` edge passes
- **THEN** `kiban check` fails config load with the mismatched edge
