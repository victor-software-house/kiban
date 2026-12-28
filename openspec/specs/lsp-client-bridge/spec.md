# lsp-client-bridge Specification

## Purpose

Defines the optional external Language Server Protocol (LSP) client bridge (`kiban-lsp-client`) with auto-detection, warm socket attachment, override controls, feature masks, and hit-only semantic queries.

## Requirements

### Requirement: Registry Discovery and Override Algebra

`kiban-lsp-client` SHALL resolve binaries in order (`binary.path`, toolchain or local lookup, `PATH` with liveness probe) and never auto-download servers.
It SHALL support `!id` and `...` overrides, custom servers, `features` masks, and negotiated `OffsetEncoding` in `.kiban/init.luau`.

#### Scenario: Negation disables one default while keeping others

- **WHEN** `.kiban/init.luau` sets `language_servers = { "!tsgo", "custom-ts", "..." }`
- **THEN** `kiban-lsp-client` disables `tsgo`, adds `custom-ts`, and keeps all other defaults in order

#### Scenario: Broken `PATH` shim degrades to next option

- **WHEN** a server binary on `PATH` fails its `--help` liveness probe
- **THEN** `kiban-lsp-client` skips that binary and falls back to the next server or Layer 1

### Requirement: Exact Workspace Trust Scope

Manual command-line interface (CLI) runs (`kiban check`, `kiban fix`, `kiban refactor`, `kiban preflight`, `kiban mcp`) SHALL never require workspace trust.
Workspace trust via `kiban trust` SHALL apply only inside `kiban lsp`.

#### Scenario: Untrusted repo in kiban lsp blocks server spawn

- **WHEN** an editor opens an untrusted repo running `kiban lsp`
- **THEN** `kiban-lsp-client` skips spawning external servers and serves Layer-1 Tree-sitter checks until `kiban trust` runs

#### Scenario: Manual CLI refactor runs with no trust prompt

- **WHEN** a user runs `kiban refactor` or `kiban check --lsp` without a `TrustStore` entry
- **THEN** `kiban-lsp-client` proceeds at once with no trust prompt

### Requirement: Surface Defaults and Warm Multiplexed Sockets

One-shot CLI runs (`kiban check`, `kiban preflight`) SHALL default to `socket_only`/`off` and attach to warm `unix://` or `tcp://127.0.0.1:...` sockets without cold-spawning unless `--lsp`, `--deep`, or `.kiban/init.luau` opts in.
`kiban lsp`, `kiban mcp`, and `kiban refactor` SHALL default to lazy `auto`.

#### Scenario: One-shot check attaches to warm socket

- **WHEN** a configured `unix://` multiplexer socket listens during `kiban check`
- **THEN** `kiban-lsp-client` attaches to that socket without spawning a child server

#### Scenario: One-shot check skips cold spawn when idle

- **WHEN** no warm socket listens and the user runs `kiban check` without `--lsp` or `--deep`
- **THEN** `kiban check` finishes on Layer-1 Tree-sitter checks without spawning a stdio server

### Requirement: Candidate-Only Semantic Enrichment

`kiban-lsp-client` SHALL send bounded Language Server Protocol (LSP) 3.17 queries (`semanticTokens/full`, `definition`, `hover`, `inlayHint`, `references`, `callHierarchy`, `textDocument/diagnostic`) only on Layer-1 candidate hits and fall back cleanly on timeout.

#### Scenario: Hover fills real types in EditPlan

- **WHEN** `kiban refactor` extracts a Rust clone group with `rust-analyzer` active
- **THEN** `kiban-lsp-client` queries `hover` on candidate params and emits concrete Rust types in `EditPlan`

#### Scenario: Request timeout degrades with evidence note

- **WHEN** a server exceeds `request_timeout_ms` on a reachability candidate
- **THEN** `kiban-lsp-client` stops waiting, keeps Layer-1 scores, and logs the timeout in the evidence report
