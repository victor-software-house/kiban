# Proposal

## Motivation

`kiban` links nine core Tree-sitter grammars to stay under the `3.5 MB` release binary cap in [AGENTS.md][agents].
Slice S8 in the [validation roadmap][roadmap] covers other languages through stdio LSP checks.

Teams using niche languages (like Zig, SQL, Protobuf, or Kotlin) may want fast syntax checks, clone checks, and inline disables.
Linking every grammar into `kiban` would push the binary past its size cap.

Loading user-supplied grammars at run time brings offline checks to any Tree-sitter language while keeping the core binary small.

## Changes

- Add an opt-in Tree-sitter loader in `kiban-syntax` for local shared libraries (`.so`, `.dylib`, `.dll`).
- Check symbol names, optional `sha256` hashes, and Tree-sitter ABI versions before opening a parser.
- Let repos list custom languages in `.kiban/init.luau` (`grammars.dynamic`) with paths, file types, containers, comment prefixes, and delimiters.
- Gate shared library loads inside `kiban lsp` behind `kiban trust`, while manual CLI runs load them unless `--no-dynamic-grammars` is set.
- Emit `on_missing` and `on_abi_mismatch` reports and fall back to `kiban-lsp-client` when set up.

## Capabilities

### New Capabilities

- `dynamic-grammars`: Run-time Tree-sitter loads with ABI checks, hash pins, custom profiles, and LSP trust gates.

### Modified Capabilities

None.
Repos using only the nine bundled grammars never call the dynamic loader.

## Impact

- **Crates:** `kiban-core`, `kiban-syntax`, `kiban-index`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `5 KB` compressed with small OS loader calls and no network fetches.
- **Security:** Never fetches files, checks `sha256` pins, and blocks untrusted loads inside `kiban lsp`.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
