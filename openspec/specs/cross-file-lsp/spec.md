# cross-file-lsp Specification

## Purpose

Defines live cross-file diagnostics in `kiban lsp` backed by the cached workspace index and incremental buffer overlay updates.

## Requirements

### Requirement: Background index warmup and debounced cross-file LSP refresh

`kiban lsp` SHALL warm `kiban-index` on a worker thread after `initialize` while sending fast single-file hits for open files.
`textDocument/didChange` events SHALL debounce by a tunable delay (default `250 ms` via `.kiban/init.luau` or CLI flag) before running cross-file peer checks.

#### Scenario: Fast single-file hits during background warmup

- **WHEN** an editor opens a file right after `initialize` while the repo index is still warming.
- **THEN** `kiban lsp` sends single-file hits without waiting on warmup, then updates cross-file hits once warmup ends.

#### Scenario: Fast typing merges under debounce window

- **WHEN** an editor sends ten `textDocument/didChange` events within `100 ms` under a `250 ms` debounce delay.
- **THEN** `kiban lsp` runs cross-file peer checks once after edits stop.

### Requirement: Cutoff peer sends and `DiagnosticRelatedInformation`

`kiban lsp` SHALL re-run language clone checks only when `dup_hash` changes and re-check peers only when `stub_hash` changes.
Sent hits SHALL include LSP 3.17 `DiagnosticRelatedInformation` with peer sites and shared-copy hints, and SHALL skip sending unchanged peer hit lists.
Peer checks SHALL pause while the active buffer has syntax errors unless configured otherwise.

#### Scenario: Clone edit sends related info to both peer files

- **WHEN** an open buffer adds a clone matching an unchanged peer file on disk.
- **THEN** `kiban lsp` sends hits with `DiagnosticRelatedInformation` linking the buffer span and the peer file span.

#### Scenario: Syntax error in active buffer avoids peer churn

- **WHEN** a work-in-progress edit leaves an open brace unclosed in the active buffer.
- **THEN** `kiban lsp` sends local syntax hits without clearing or thrashing cross-file hits on healthy peer files.

### Requirement: Cross-file clone checks under `--changed` scope

`kiban check --changed` SHALL check changed files against the repo clone pool in `kiban-index` rather than turning off clone checks.
Hits SHALL report clones between changed files and unchanged files, using active baseline or `--baseline-from-ref` filters like full runs.

#### Scenario: Changed file copying an unchanged module fails check

- **WHEN** a commit edits one file to copy a helper in an unchanged crate and runs `kiban check --changed`.
- **THEN** `kiban` flags the cross-file clone with related info pointing to the unchanged crate.

#### Scenario: Old unchanged clones stay quiet under `--changed`

- **WHEN** two unchanged files already share a clone and a commit edits a third unrelated file.
- **THEN** `kiban check --changed` does not report the unchanged pair.
