# Design: Auto-Detecting Custom Language Server Bridge

## Overview

Slice S8 adds `kiban-lsp-client` (`crates/lsp-client`) as Layer 2 of the two-layer model in the [roadmap][roadmap-adr].
Layer 1 (Tree-sitter `kiban-index`, clones, `kiban-stm`, `kiban-arch`, `kiban-map`) always runs offline in under `100 ms`.

Layer 2 attaches to a warm socket or spawns installed Language Server Protocol (LSP) 3.17 servers only when enabled.
Every server entry, binary path, override list, feature mask, activation mode, socket, and timeout ships sane defaults.
Users customize every option in [.kiban/init.luau][kiban-init] and command-line interface (CLI) flags (`--lsp`, `--no-lsp`, `--deep`).

## Blocking Transport and Size Budget

To honor [AGENTS.md][agents-md] (`<= 3.5 MB` gzip-9, no `tokio`, `reqwest`, or `rustls`), `kiban-lsp-client` uses standard threads, channels, and `serde_json` framing:

1. **Stdio child process:** Starts the server with configured `args`, `env`, and root Uniform Resource Identifier (URI).
   A reader thread parses `Content-Length` framed JSON-RPC 2.0 payloads.
2. **Warm Unix socket (`unix://...`):** Connects to a running multiplexer (`lspmux` or `mcp-mux`) in under `2 ms`, skipping cold compiler startup on short CLI runs.
3. **Loopback Transmission Control Protocol (TCP) (`tcp://127.0.0.1:<port>`):** Connects to a local multiplexer on loopback and blocks remote hosts unless opted in.

Startup and request timers (`startup_timeout_ms`, `request_timeout_ms`) bound every call.
On timeout or exit, `kiban-lsp-client` stops hung children cleanly and falls back to Layer 1 with an evidence note.

## Discovery Order and Override Algebra

`kiban-lsp-client` never downloads or installs external binaries.
Binary lookup follows three steps for each enabled server ID:

1. Explicit `binary.path` in `.kiban/init.luau`.
2. Toolchain or local lookup (`rustup which rust-analyzer` or `node_modules/.bin/<server>` walking up to workspace root).
3. System `PATH` lookup plus a quick `--help` or `--version` liveness probe to reject broken shims and dead links.

### Built-In Registry and `!id` / `...` Overrides

Built-in entries cover `rust-analyzer`, `vtsls`, `tsgo`, `typescript-language-server`, `gopls`, `sourcekit-lsp`, `nixd`, `nil`, `luau-lsp`, `bash-language-server`, `pyright`, and `ty`.
Users edit per-language server lists with simple algebra:

- `"!server-id"` turns off one built-in server without changing other defaults.
- `"..."` expands to all remaining built-in servers in default order.
- Omitting `"..."` replaces defaults with only the listed IDs.
- Custom servers declare `cmd`, `args`, `env`, `socket`, `root_markers`, `initialization_options`, `features`, `offset_encoding`, and timeouts.
  Languages with no bundled grammar can still supply `textDocument/diagnostic` hits.

### Feature Masks and Offset Encoding

Each server declares a `features` mask (`semantic_tokens`, `types`, `references`, `call_hierarchy`, `diagnostics`).
Teams can route types to one server and diagnostics to another, or turn off slow endpoints.
During `initialize`, `kiban-lsp-client` negotiates `positionEncoding` (`utf-8`, `utf-16`, or `utf-32`, default fallback `utf-16`) through one shared span converter.

## Exact Trust Scope and Surface Defaults

Trust and activation rules stay strict and predictable:

1. **Exact workspace trust boundary:**
   - `kiban` runs no background daemon.
   - Manual CLI commands (`kiban check`, `kiban fix`, `kiban refactor`, `kiban preflight`, `kiban mcp`) never prompt for or require workspace trust.
     The user invoked them directly in that folder.
   - Workspace trust via `kiban trust` and `TrustStore` ([trust.rs][trust-rs]) applies only inside `kiban lsp`.
     Editors start `kiban lsp` automatically when opening any cloned directory.
   - Inside an untrusted `kiban lsp` workspace, `kiban-lsp-client` blocks spawning external servers and serves Layer-1 Tree-sitter checks until `kiban trust` runs.
2. **Per-surface defaults (overridable in `.kiban/init.luau` and flags):**
   - **One-shot CLI (`kiban check`, `kiban preflight`):** Default `socket_only` (or `off` with no socket configured).
     Attaches in under `2 ms` when a warm socket listens and never cold-spawns a slow compiler server unless `--lsp`, `--deep`, or `lsp_clients.cli_mode = "auto"` is set.
   - **Long-lived sessions (`kiban lsp`, `kiban mcp`) and `kiban refactor`:** Default `auto`.
     Layer 1 answers right away while `kiban-lsp-client` lazily warms the matching installed server on the first semantic query and degrades cleanly if absent.

## Candidate-Only Semantic Enrichment

`kiban-lsp-client` never runs clone hashing or whole-repo scans over LSP.
It queries servers only for Layer-1 candidate spans:

1. **Clone checks (`kiban-duplicates`):** Queries `textDocument/semanticTokens/full` and `textDocument/definition` on clone groups to verify lexical spaces and trait or method targets.
2. **Refactor types (`kiban refactor`):** Queries `textDocument/hover` and `textDocument/inlayHint` on extracted params and returns so `EditPlan` emits real compilable types.
3. **Outliers and dead code (`kiban-arch`):** Queries `textDocument/references`, `callHierarchy/incomingCalls`, and `callHierarchy/outgoingCalls` to split overloaded callers and raise verified dead symbols to `100%` confidence.
4. **Compiler diagnostics (`kiban-engine`):** Optionally pulls `textDocument/diagnostic` entries into `kiban-core::Diagnostic` with source tags.

[agents-md]: ../../../../AGENTS.md
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[trust-rs]: ../../../../crates/core/src/trust.rs
