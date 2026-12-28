# dynamic-grammars Specification

## Purpose

Load user-provided Tree-sitter grammars at runtime with ABI, symbol, hash, and trust checks.

## Requirements

### Requirement: Dynamic Grammar Loading and ABI Checks

`kiban` SHALL load user-supplied Tree-sitter shared libraries declared in `.kiban/init.luau` or CLI flags.
It SHALL reject bad ABI versions, missing symbols, or hash mismatches with clear diagnostics.

#### Scenario: Valid dynamic grammar parses a custom extension

- **WHEN** `.kiban/init.luau` maps `sql` to a valid local shared library with `extensions = { "sql" }`
- **THEN** `kiban ast query.sql` and `kiban check` parse `query.sql` with that loaded grammar

#### Scenario: Bad ABI fails safely without crashing

- **WHEN** a shared library exports an unsupported ABI version and `grammars.on_abi_mismatch = "error"`
- **THEN** `kiban` skips loading the parser and reports an ABI error naming the language and path

### Requirement: Optional Hash Pinning

`kiban` SHALL check the SHA-256 hash of a dynamic grammar library before loading it whenever `sha256` is set on that entry.

#### Scenario: Matching SHA-256 allows loading

- **WHEN** a grammar entry sets `sha256` equal to the file bytes on disk
- **THEN** `kiban` loads the shared library

#### Scenario: Mismatched SHA-256 blocks loading

- **WHEN** the file bytes on disk do not match the configured `sha256` hash
- **THEN** `kiban` skips the dynamic loader and reports a hash mismatch error

### Requirement: Workspace Trust Boundary in LSP

`kiban lsp` SHALL block dynamic shared library loading in untrusted repos until `kiban trust` runs.
Manual CLI commands SHALL load configured grammars unless `--no-dynamic-grammars` is set.

#### Scenario: Untrusted LSP repo skips dynamic loading

- **WHEN** an editor opens an untrusted repo that declares a dynamic grammar in `.kiban/init.luau`
- **THEN** `kiban lsp` does not open the shared library and reports that trust is needed

#### Scenario: CLI flag turns off dynamic grammars

- **WHEN** a user runs `kiban check --no-dynamic-grammars`
- **THEN** `kiban` skips all dynamic grammar loading for that run

### Requirement: Custom Profiles and Missing-File Handling

`kiban` SHALL apply `statement_containers`, `comment_prefixes`, and `delimiter_kinds` from `.kiban/init.luau` to dynamic languages and SHALL enforce `grammars.on_missing` when a file is absent.

#### Scenario: Custom comment prefix enables inline disables

- **WHEN** a dynamic `sql` grammar sets `comment_prefixes = { "--" }` and a `.sql` file has `-- kiban-disable-next-line sql/select-star -- fixture`
- **THEN** `kiban` parses and applies that inline disable directive

#### Scenario: Missing optional grammar warns and keeps running

- **WHEN** a declared library file is absent on disk and `grammars.on_missing = "warn"`
- **THEN** `kiban check` warns about the missing file and still checks all other languages
