# Design

## Context

The [validation roadmap][roadmap] queues dynamic Tree-sitter grammars as follow-up F5 after `kiban-index` (S1) and `kiban-lsp-client` (S8).
Linking every community grammar into `kiban` would break the `3.5 MB` binary cap in [AGENTS.md][agents].
An opt-in runtime loader lets repos plug in local prebuilt shared libraries and syntax profiles without bloating the release binary.

## Goals and Non-Goals

**Goals:**

- Load user-supplied Tree-sitter shared libraries on Unix (`.so`, `.dylib`) and Windows (`.dll`) with strict ABI checks.
- Declare language profiles in `.kiban/init.luau` so `kiban-index`, `kiban-duplicates`, `kiban-stm`, inline disables, and `kiban ast` support custom languages.
- Require `kiban trust` before loading any dynamic library inside `kiban lsp`, and check optional `sha256` digests everywhere.
- Expose every path, search dir, ABI rule, hash pin, and profile list in `.kiban/init.luau` and CLI flags.

**Non-Goals:**

- Downloading grammars from the network or invoking C compilers at runtime.
- Replacing the nine statically linked default grammars.

## Config Surface

Dynamic grammars stay off until declared in `.kiban/init.luau` under `grammars` or via CLI flags:

- `grammars.search_paths`: ordered list of local folders; repeatable CLI flag `--grammar-dir <dir>`.
- `grammars.dynamic.<lang_id>` tables:
  - `library`: explicit file path, platform path map (`darwin_arm64`, `linux_x64`, `linux_arm64`, `windows_x64`), or filename found in `search_paths`.
  - `symbol`: exported C function name, default `"tree_sitter_<lang_id>"`.
  - `extensions` and `filenames`: path match rules.
  - `sha256`: optional hex hash checked before opening the file.
  - `statement_containers`, `comment_prefixes`, `delimiter_kinds`, and `ignore_node_kinds`: profile lists for clones, templates, and inline disables.
- `grammars.on_missing` and `grammars.on_abi_mismatch`: `"warn" | "error" | "ignore"`, default `"warn"`; flag `--on-missing-grammar`.
- `grammars.disable_dynamic`: bool, default `false`; flag `--no-dynamic-grammars`.

## Design

### Safe Loader and ABI Checks

`kiban-syntax` wraps platform dynamic loading in `DynamicGrammarRegistry`.
The registry stores open handles until process exit so `tree_sitter::Language` pointers stay valid across worker threads.

Before calling `dlopen` or `LoadLibrary`, the loader runs three checks:

1. Find `library` at its explicit path or inside `grammars.search_paths` (never scanning the working dir unless listed).
2. If `sha256` is set, hash the file on disk and stop on any mismatch.
3. Look up the C entry point (`extern "C" fn() -> *const TSLanguage`), check for a non-null pointer, and verify `language.abi_version()` lies inside Tree-sitter's supported ABI range.

Any failure unloads the library and emits a clear report under `on_missing` or `on_abi_mismatch` without crashing.

### Trust Boundary

Shared libraries run native constructor code when opened.
Following [AGENTS.md][agents]:

- Manual CLI runs (`kiban check`, `kiban ast`, `kiban test-rule`) load declared grammars directly unless `--no-dynamic-grammars` is set.
- Inside `kiban lsp` (auto-started when an editor opens a folder), `DynamicGrammarRegistry` checks `TrustStore` first and skips all dynamic loads until the user runs `kiban trust`.

### Shared Profile Wiring

Once loaded, `kiban-syntax` registers the language in a shared `LanguageId` table beside the nine bundled languages.
Custom `statement_containers`, `comment_prefixes`, and `delimiter_kinds` feed directly into `kiban-index`, `kiban-duplicates`, `kiban-stm`, inline disables, and `kiban ast`.
When a dynamic grammar is missing or blocked in an untrusted folder, configured `kiban-lsp-client` checks can still run for those files.

## Risks and Trade-Offs

- **OS and CPU differences:** Prebuilt shared libraries vary by target.
  Platform-keyed `library` maps let one `.kiban/init.luau` work across laptops and CI.
- **Handle lifetime:** Keeping loaded handles open until exit keeps language pointers valid across threads.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
