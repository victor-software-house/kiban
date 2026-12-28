# binary-size-budget Specification

## Purpose

Defines release binary size budgets, dependency slimming constraints, and CI size gates keeping the compressed `kiban` binary lean across feature tiers.

## Requirements

### Requirement: Tunable release binary-size caps

The release size gate SHALL check stripped binary unpacked bytes and compressed file bytes against set caps.
Defaults SHALL be `3_500_000` bytes compressed at gzip level `9`, `9_000_000` bytes unpacked, and `0.95` warn ratio.
Repos SHALL override any cap, gzip level, or warn ratio via `.kiban/init.luau` or CLI flags.

#### Scenario: Release binary stays within caps

- **WHEN** the size gate checks a stripped release binary whose gzip-9 file and unpacked size stay under their caps and warn ratio.
- **THEN** the gate exits `0` and prints actual bytes, set caps, and free space left.

#### Scenario: Custom cap in `.kiban/init.luau` or CLI flag

- **WHEN** a repo sets `size_budget.compressed_max_bytes` in `.kiban/init.luau` or passes `--compressed-max-bytes` on the CLI.
- **THEN** the CLI flag beats the Luau value, the Luau value beats the default, and the gate checks that final cap.

### Requirement: Clear size-budget failure reports

When a release binary goes over either byte cap, the size gate SHALL exit non-zero.
It SHALL print actual bytes, cap bytes, extra bytes, and top crates or sections.
When size crosses `warn_ratio` below the cap, the gate SHALL warn and exit `0`.

#### Scenario: Compressed file goes over cap

- **WHEN** the gzip-9 release file goes over `compressed_max_bytes`.
- **THEN** the size gate fails with a non-zero exit code and prints actual bytes, cap bytes, and positive overflow bytes.

#### Scenario: Unpacked binary hits the warn cap

- **WHEN** the unpacked stripped binary exceeds `unpacked_max_bytes * warn_ratio` while staying at or under `unpacked_max_bytes`.
- **THEN** the size gate prints a headroom warning and exits `0`.

### Requirement: Small LSP 3.17 wire match

Swapping broad protocol crates for small LSP 3.17 structs SHALL keep JSON-RPC wire match for every method `kiban lsp` serves.
JSON reads and writes SHALL accept unknown optional fields from editors with no error.

#### Scenario: Editor init and diagnostic round-trip

- **WHEN** an LSP client sends an LSP 3.17 `initialize` call with extra fields followed by `textDocument/didOpen`.
- **THEN** `kiban lsp` replies with a valid `InitializeResult` and sends findings with exact LSP 3.17 range and severity fields.

#### Scenario: Code action and format calls keep JSON schema

- **WHEN** an LSP client calls `textDocument/codeAction` or `textDocument/formatting` on a file with fixable hits.
- **THEN** `kiban lsp` sends valid `WorkspaceEdit` and `TextEdit` JSON that matches saved golden files.

### Requirement: Single shared home for internal helpers

Each shared helper SHALL live in one shared crate export.
This covers `parent_dir`, test-path checks, atomic writes, exec checks, glob compile, percent decode, string list read, and YAML-to-JSON.
No crate SHALL keep a second copy of a merged helper.

#### Scenario: Callers import shared helper

- **WHEN** engine, syntax, duplicates, and CLI crates run atomic writes, glob compile, or test-path checks.
- **THEN** every call site imports the one shared function from its home crate and passes all tests.

#### Scenario: Extra helper copies are gone

- **WHEN** we search the repo for extra copies of the merged helper functions.
- **THEN** only one definition exists for each helper across `crates/`.
