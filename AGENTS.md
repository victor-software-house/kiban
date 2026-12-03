# kiban: contributor and agent guidance

`kiban` is a public, MIT-licensed Rust CLI and Language Server Protocol (LSP) server for repository checks, structural rules, policies, and hooks.

## Core principles

1. **Public repository hygiene:** never mention private repositories, internal hosts, private caches, or private infrastructure in tracked files, commits, or pull requests.
2. **Small, self-contained binary:** target `<= 3.5 MB` compressed (`<= 9 MB` unpacked) stripped link-time-optimized (LTO) releases.
   Avoid `tokio`, `reqwest`, `rustls`, `regorus`, and `wasmtime`.
   Choose hot-path dependencies by measuring stripped release size and wall time.
3. **Zero CLI and editor drift:** any check or tool config that `kiban` owns runs identically in `kiban check`, `kiban fix`, and `kiban lsp`.
   Never shadow fixed repo-root configs required by upstream LSPs that accept no `--config` flag (`tombi.toml`, `Cargo.toml`, `rustfmt.toml`, `clippy.toml`, `deny.toml`).
4. **Workspace trust in `kiban lsp`:** never run repository `.kiban/checks/*.luau` callbacks that request `proc` or `fs` access inside `kiban lsp` until the workspace is explicitly trusted.
5. **Two-phase Luau isolation:** Phase 1 planning runs in a pure, I/O-free sandbox (`10 ms` cap) producing an immutable `Plan`.
   Phase 2 workers re-run compiled chunks under the Phase 1 environment, abort on check-ID drift, and expose disjoint runtime helpers only while invoking callbacks.
6. **Strict, non-mutating checks:** `kiban check` never edits or deletes tracked files.
   Stale entries, loose caps above current counts, entries at or below limit, and empty `.kiban/baseline.toml` files hard-fail unchanged.

## Versioning and releases

- Starts at `0.0.0`; the first release is `0.0.1`.
- Releases publish stripped static archives for `linux-x64-musl`, `linux-arm64-musl`, and `darwin-arm64` with signed `packslip.sigstore.json` bundles, shell usage specs, skills, and `luau-lsp` type files.

## Writing

Use plain technical English across code comments, diagnostics, documentation, commit messages, and pull requests.
Start each Markdown sentence on its own line with no em-dashes and no emojis.
