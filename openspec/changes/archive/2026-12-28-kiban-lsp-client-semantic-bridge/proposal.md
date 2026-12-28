# Proposal

## Motivation

Tree-sitter gives `kiban` fast offline checks, clone scans, and module graphs.
Some tasks still gain from compiler types, trait lookup, and exact cross-module refs.

Building language type-checkers inside `kiban` breaks the `3.5 MB` size cap and duplicates installed servers.
The [roadmap][roadmap-adr] puts a socket-aware Language Server Protocol (LSP) 3.17 bridge in slice S8 as `kiban-lsp-client`.

## Changes

- Add `kiban-lsp-client` to [Cargo.toml][cargo-toml] with blocking stdio, Unix socket, and loopback Transmission Control Protocol (TCP) JSON-RPC 2.0 transport.
- Add a built-in server list (`rust-analyzer`, `vtsls`, `tsgo`, `typescript-language-server`, `gopls`, `sourcekit-lsp`, `nixd`, `nil`, `luau-lsp`, `bash-language-server`, `pyright`, `ty`).
  Find binaries in order (`binary.path`, toolchain or `node_modules/.bin`, `PATH` with `--help`/`--version` probe) and never download binaries.
- Support `!id` and `...` overrides, custom stdio or warm socket (`unix://`, `tcp://127.0.0.1:...`) entries, `features` masks, `OffsetEncoding` (`utf-8`, `utf-16`, `utf-32`), and timeouts in [.kiban/init.luau][kiban-init].
- Enforce exact trust rules.
  Manual CLI runs never need workspace trust; `kiban trust` ([trust.rs][trust-rs]) applies only inside `kiban lsp`.
  One-shot CLI (`kiban check`, `kiban preflight`) defaults to `socket_only`/`off`, while `kiban lsp`, `kiban mcp`, and `kiban refactor` default to `auto`.
- Query servers only on Layer-1 hits (`semanticTokens/full`, `definition`, `hover`, `inlayHint`, `references`, `callHierarchy`, `textDocument/diagnostic`) for `kiban-duplicates`, `kiban-arch`, and `kiban-map`.

## Capabilities

### New Capabilities

- `lsp-client-bridge`: Auto-detected and custom LSP 3.17 bridge with warm sockets, `!id`/`...` overrides, feature masks, surface modes, `kiban lsp`-only trust, and candidate-only queries.

### Modified Capabilities

None.

## Impact

- Adds `crates/lsp-client` (`kiban-lsp-client`) at roughly `14 KB` gzip-9 with zero `tokio`, `reqwest`, or `rustls`.
- Enriches `kiban-duplicates`, `kiban-arch`, `kiban-map`, `kiban-engine`, and `kiban-cli` while keeping offline Layer-1 runs unchanged.
- Updates [skill.rs][cli-skill], `CommandMeta`, [AGENTS.md][agents-md], `docs/`, rustdoc, and `.changeset/` in lockstep.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[trust-rs]: ../../../../crates/core/src/trust.rs
