# scip-artifact-ingestion Specification

## Purpose

Read offline index files, lookup tables, and compiler JSON reports without running a language server.

## Requirements

### Requirement: Streaming Index File Decoding

`kiban` SHALL decode configured `index.scip` files with a streaming wire reader and no protobuf runtime crates.
It SHALL merge definitions, references, and subtype edges into `kiban-index`.

#### Scenario: Index file raises cross-file reference precision

- **WHEN** a user runs `kiban check --scip index.scip` on a repo with a fresh index file
- **THEN** `kiban-index` merges occurrences and `is_implementation` edges into its tables without starting an LSP server

#### Scenario: Unknown protobuf field tags skip cleanly

- **WHEN** an `index.scip` file has newer optional protobuf tags outside `kiban`'s subset
- **THEN** the wire reader skips those tags and decodes the rest of the file with no error

### Requirement: Freshness Checks and Honest Evidence

`kiban` SHALL check artifact freshness against files on disk and SHALL report stale or missing files using `artifacts.on_stale` and `artifacts.on_missing`.
Under `--require-evidence`, `kiban` SHALL exit non-zero when coverage degrades.

#### Scenario: Stale document stays at structural confidence

- **WHEN** a source file changes on disk after `index.scip` was written and `artifacts.on_stale = "warn"`
- **THEN** `kiban` emits a stale-artifact warning and keeps that file at structural confidence

#### Scenario: Strict CI fails on a missing configured artifact

- **WHEN** `.kiban/init.luau` sets `artifacts.scip = { "index.scip" }`, the file is missing, and CI runs `kiban check --require-evidence`
- **THEN** `kiban` exits non-zero and names `index.scip` in a coverage-gap error

### Requirement: Compiler JSON Diagnostic Reading

`kiban` SHALL read compiler JSON diagnostic files via built-in presets or custom field maps and SHALL apply `kiban`'s ignore, baseline, and output pipeline to them.

#### Scenario: Cargo JSON warning filtered by baseline

- **WHEN** a user passes `--compiler-json cargo:target/check.json` and one warning matches `.kiban/baseline.toml`
- **THEN** `kiban check` skips the baselined warning and prints the remaining new warnings

#### Scenario: Custom JSON map configured in Luau

- **WHEN** `.kiban/init.luau` sets a `custom` JSON reader with explicit field pointers and a severity map
- **THEN** `kiban check` maps matching records into diagnostics using those pointers and severities

### Requirement: Declarative Config and Size Caps

`kiban` SHALL expose all artifact paths, reader formats, severity maps, freshness rules, and byte caps in `.kiban/init.luau` and CLI flags.

#### Scenario: Oversized artifact triggers a size error

- **WHEN** an input `index.scip` file is larger than `artifacts.max_artifact_bytes`
- **THEN** `kiban` refuses to load it and emits a clear size-cap error

#### Scenario: CLI flag overrides Luau stale policy

- **WHEN** `.kiban/init.luau` sets `artifacts.on_stale = "warn"` and a user runs `kiban check --on-stale-artifact error`
- **THEN** `kiban` treats stale artifacts as errors for that run
