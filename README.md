# kiban

A fast, self-contained repository rule evaluator, Language Server Protocol (LSP) server, and pack runtime in Rust.
Its name comes from the Japanese 基盤 ("foundation, bedrock").

## Overview

`kiban` evaluates structural code rules, document policies, file-size limits, specification budgets, and Git hooks in one pass.

- **Single-pass Tree-sitter evaluator:** embeds static C grammars (`rust`, `bash`, `nix`, `toml`, `yaml`, `luau`, `swift`, `go`, `typescript`) and caches parses by file path and BLAKE3 hash.
- **Two-phase sandboxed Luau configuration:** splits repository setup cleanly under `.kiban/` (with `.luaurc` strict mode and `@alias` imports) and runs pure declarative rules natively in Rust before invoking isolated Luau callbacks.
- **Zero-drift editor support (`kiban lsp`):** serves live diagnostics, quick-fixes, suppression checks, and formatting for both in-process rules and `--config` external tool adapters using the exact same merged configuration as the command-line interface (CLI).
- **Global content-addressed pack store:** deduplicates external rule packs in a read-only BLAKE3 store (`$XDG_DATA_HOME/kiban/store/v1/`), with zero pack files copied into repositories and `kiban store prune` for cleanup.

## Status

Version `0.0.0` (initial repository bootstrap; first release will be `0.0.1`).

## License

[MIT](LICENSE)
