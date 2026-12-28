# Tasks

## 1. Crate Bootstrap and Blocking Transport

- [x] 1.1 Add `crates/lsp-client` (`kiban-lsp-client`) to [Cargo.toml][cargo-toml] with blocking stdio, `unix://`, and loopback `tcp://127.0.0.1:...` JSON-RPC 2.0 transport and bounded timers.
  Verify tests cover framing, timeouts, and `utf-8`/`utf-16`/`utf-32` spans with zero async runtimes.
- [x] 1.2 Build the built-in registry, ordered lookup (`binary.path`, toolchain/local, `PATH` plus `--help`/`--version` probe), `!id`/`...` overrides, custom servers, and `features` masks in `kiban-luau` and `kiban-lsp-client`.
  Verify lookup and override tests pass in [.kiban/init.luau][kiban-init] with zero binary downloads.

## 2. Trust Scope and Surface Modes

- [x] 2.1 Implement default `socket_only`/`off` for `kiban check` and `kiban preflight` (`--lsp`, `--no-lsp`, `--deep`, Luau overrides) and lazy `auto` for `kiban lsp`, `kiban mcp`, and `kiban refactor`.
  Verify tests confirm zero cold spawns on default `kiban check` and sub-2 ms mock Unix socket attach.
- [x] 2.2 Gate spawning on `TrustStore` ([trust.rs][trust-rs]) only inside `kiban lsp` while keeping manual CLI runs free of trust checks.
  Verify tests block untrusted `kiban lsp` spawns while manual runs work cleanly.

## 3. Candidate-Only Semantic Checks

- [x] 3.1 Wire `semanticTokens/full`, `definition`, `hover`, and `inlayHint` into `kiban-duplicates` clone checks and `EditPlan` type output.
  Verify mock stdio Language Server Protocol (LSP) tests pass with concrete types and Layer-1 fallback.
- [x] 3.2 Wire `references`, `callHierarchy/{incoming,outgoing}Calls`, and `textDocument/diagnostic` into `kiban-arch` and `kiban-engine` with evidence-report logging.
  Verify mock LSP tests and optional live `rust-analyzer`/`gopls`/`vtsls` smoke tests pass.

## 4. Bundle Contract

- [x] 4.1 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, `kiban-lsp-client` rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[trust-rs]: ../../../../crates/core/src/trust.rs
