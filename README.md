# kiban

A fast, self-contained Rust rule engine, Language Server Protocol (LSP) server, and pack runtime.
The name comes from Japanese 基盤 ("foundation, bedrock").

## Overview

`kiban` checks code rules, doc policies, file limits, spec budgets, and Git hooks in one pass.

- **Single-pass Tree-sitter engine:** builds in static C grammars (`rust`, `bash`, `nix`, `toml`, `yaml`, `luau`, `swift`, `go`, `typescript`, `python`) and caches parses by path and BLAKE3 hash.
- **Two-phase Luau setup:** splits repo config under `.kiban/` with `.luaurc` strict mode and `@alias` imports.
  Pure rules run in Rust; custom checks run in isolated Luau workers.
- **Zero-drift editor server (`kiban lsp`):** serves live checks, fixes, ignore lints, and formatting for in-process rules and `--config` tool adapters.
  Both CLI and editor share the same merged config.
- **Global pack store:** keeps external rule packs once in a read-only BLAKE3 store (`$XDG_DATA_HOME/kiban/store/v1/`).
  No pack files are copied into repos, and `kiban store prune` drops unused packs.

## Status

Pre-1.0 active development on the `0.1.0-rc` release train.
See `Cargo.toml` for the current workspace version.

## License

[MIT](LICENSE)
