---
status: accepted
date: "2026-12-03"
---

# Use platform-baseline `git` and 9 static C Tree-sitter grammars

## Context

`kiban` embeds a Luau runtime (`mlua`), Tree-sitter parsers, and a Language Server Protocol (LSP) server in one static binary.
Two hot-path dependency choices needed release measurements before locking crates:

1. Whether to load Tree-sitter grammars via `tree-sitter`'s `wasm` feature (`WasmStore`) or compile static C grammars.
2. Whether to link `gix` (`gix-index` + `gix-discover` or `gix`) or invoke the platform-baseline `git` binary.

## Evidence

Measured on 2026-12-03 in a clean Linux x86_64 release build (`rustc 1.100.0`, `opt-level = "s"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = "symbols"`):

1. **Tree-sitter WebAssembly (WASM) (`tree-sitter/lib/Cargo.toml:49-61`):** enabling `wasm` links `wasmtime-c-api-impl` with `cranelift` and `gc` (`~15–20 MB` binary overhead).
2. **Core binary with all 9 static C grammars (`rust`, `bash`, `nix`, `toml`, `yaml`, `go`, `typescript`, `swift`, `luau`), `mlua 0.12.3` (`luau` vendored), `blake3`, `rayon`, `ignore`, `lsp-server`, `serde`, `serde_json`, and `toml`:**
   - Clean build time: `24.59 s`
   - Stripped unpacked binary: `10,358,912 B` (`9.88 MB`)
   - `gzip -9` archive size: `1,667,089 B` (`1.59 MB`, well under the `3.5 MB` download budget)
   - `git ls-files -z` average over 20 runs on a 300-file repository: `0.436 ms`
3. **`gix-index 0.59.0`:** failed to compile `gix-hash` under `rustc 1.100.0` (`E0004`/`E0308`), while baseline `git` already answered in `0.436 ms` at `0 B` binary cost.

## Decision

1. Compile the 9 core Tree-sitter languages as static C grammars and keep `wasmtime` banned in `deny.toml`.
2. Invoke the platform-baseline `git` binary for repository queries instead of linking `gix` or `git2`.

## Consequences

- Compressed release tarballs stay near `1.6 MB` even with all 9 Tree-sitter languages and the full Luau VM linked in.
- `kiban` keeps full support for Git worktrees, SHA-256 repos, and sparse checkouts with zero extra Git crate build time.
