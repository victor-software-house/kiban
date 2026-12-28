# Design: Binary Size Slimming and Dogfood Cleanup

## Context

`kiban` links nine Tree-sitter C grammars, a vendored Luau VM, `regex-syntax`, and `lsp-types` into one static binary.
[Cargo.toml][cargo-toml] builds release binaries with `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, and `strip = "symbols"`.
That build now yields a `3.51 MB` gzip-9 file.

[AGENTS.md][agents-md] caps the release build at `3.5 MB` compressed and `9 MB` unpacked.
This change (slice S0 in [the roadmap][roadmap]) trims current size, merges helper copies in `kiban`, and adds a tunable size gate.
It lands before later slices add new crates.

## Architecture and Technical Plan

### 1. Repeatable Release Profiling

Before we change any crate, record a base size profile for the stripped release binary on the host target:

- Record exact raw unpacked bytes and gzip-9 bytes.
- Capture per-crate and top-symbol `.text` and `.rodata` sizes with Executable and Linkable Format (ELF) or Mach-O tools (`cargo bloat`, `nm --size-sort`, or `llvm-size`).
- Log grammar object sizes (`tree-sitter-*`) and Luau C++ object sizes apart from Rust code.

Each slimming step logs a before-and-after byte delta so every gain stays clear.

### 2. Crate and Grammar Slimming

Apply four size cuts without changing runtime results:

1. **Trim `regex-syntax` features:** [Cargo.toml][cargo-toml] enables full `unicode` on `regex-syntax`, pulling big script and prop tables into `.rodata`.
   Swap `unicode` for the small set (`unicode-perl`, `unicode-case`, and `unicode-bool` only if tests need it) that matches `regex`.
2. **Small LSP 3.17 structs:** `lsp-types` brings serde code for over one hundred protocol structs.
   [session.rs][session-rs] and [convert.rs][convert-rs] use only `initialize`, `initialized`, `shutdown`, `exit`, `textDocument/didOpen`, `didChange`, `didSave`, `didClose`, `publishDiagnostics`, `codeAction`, `formatting`, and `workspace/didChangeWatchedFiles`.
   Write small typed `serde` structs in `crates/cli/src/lsp/` for that LSP 3.17 set and drop `lsp-types`.
3. **Luau build and stdlib audit:** Check `mlua` features and vendored Luau build flags.
   Keep unused debug hooks, codegen paths, and extra stdlibs off while Phase-1 and Phase-2 sandbox tests still pass.
4. **Tree-sitter grammar audit:** Measure all nine linked grammars in [Cargo.toml][cargo-toml].
   Focus on big parse tables (`tree-sitter-swift`, dual TypeScript and TSX tables in `tree-sitter-typescript`, and overlap with `toml` and `saphyr`).
   Keep all nine languages working while cutting extra parse paths or gating unused symbols.

### 3. `ctl-core` Authoring Macro Adoption

Move [skill.rs][skill-rs] to `ctl-core` macros (`skill!`, `topic!`, `doc!`, `text!`) instead of hand-built string buffers.
This drops extra glue and keeps binary help, `kiban skill`, and `kiban describe` on one doc AST.

### 4. Internal Helper Cleanup

Our self-audit found eight helpers copied across modules.
Move each helper to one shared module and delete all extra copies:

| Concept | Copy Sites | Shared Home |
| --- | --- | --- |
| `parent_dir` | [structure.rs][structure-rs], [manifest.rs][manifest-rs] | `kiban-core` path utils |
| `is_test_path` / `is_test_file_path` | [extract.rs][extract-rs], [rust_scope.rs][rust-scope-rs] | `kiban-syntax` path checks |
| `atomic_write` / `atomic_write_text` | [fix.rs][fix-rs], [ide.rs][ide-rs] | [private_io.rs][private-io-rs] |
| `is_executable_file` | Three sites in `crates/` | `kiban-core` file utils |
| `compile_glob_set` | Two sites in `crates/` | `kiban-core` glob utils |
| `percent_decode` | Two sites in `crates/` | `kiban-core` URI utils |
| `read_string_list` | Two sites in `crates/` | `kiban-core` config utils |
| `yaml_to_json` | Two sites in `crates/` | `kiban-engine` YAML bridge |

Update [README.md][readme-md] so the listed version matches the real crate version instead of `0.0.0`.

### 5. Tunable Binary-Size Budget Gate

Add a release binary-size check that runs both locally and in CI with no hardcoded caps:

- Default caps match [AGENTS.md][agents-md]: `compressed_max_bytes = 3_500_000` (gzip-9) and `unpacked_max_bytes = 9_000_000` (stripped release binary).
- Expose all knobs in `.kiban/init.luau` (`size_budget = { compressed_max_bytes = ..., unpacked_max_bytes = ..., compression_level = 9, warn_ratio = 0.95 }`) and CLI flags (`--compressed-max-bytes`, `--unpacked-max-bytes`, `--compression-level`, `--warn-ratio`).
- Print actual bytes, cap bytes, delta bytes, and top crates on each run or failure.
- Warn when size crosses `warn_ratio` of a cap, and exit non-zero when size goes over a cap.

## Settings (Zero Hardcoded Rules)

| Setting | Default | Override |
| --- | --- | --- |
| `size_budget.compressed_max_bytes` | `3_500_000` | `.kiban/init.luau`, `--compressed-max-bytes` |
| `size_budget.unpacked_max_bytes` | `9_000_000` | `.kiban/init.luau`, `--unpacked-max-bytes` |
| `size_budget.compression_level` | `9` | `.kiban/init.luau`, `--compression-level` |
| `size_budget.warn_ratio` | `0.95` | `.kiban/init.luau`, `--warn-ratio` |

## Risks and Fixes

- **LSP wire drift:** Dropping `lsp-types` could cause camelCase key typos or miss optional client fields.
  Fix this with JSON round-trip golden tests on real LSP 3.17 payloads and full tests in [lsp_and_ide.rs][lsp-and-ide-rs].
- **Regex Unicode miss:** Trimming `regex-syntax` features could break a Unicode class used by a built-in rule.
  Fix this by running full rule parity tests and fuzzing rule patterns after the change.
- **Cold-start speed drop:** Size tuning can trade away CPU speed.
  Fix this by running speed checks before and after each step to keep check times within baseline bounds.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[convert-rs]: ../../../../crates/cli/src/lsp/convert.rs
[extract-rs]: ../../../../crates/duplicates/src/extract.rs
[fix-rs]: ../../../../crates/engine/src/engine/fix.rs
[ide-rs]: ../../../../crates/engine/src/engine/ide.rs
[lsp-and-ide-rs]: ../../../../crates/cli/tests/it/lsp_and_ide.rs
[manifest-rs]: ../../../../crates/engine/src/structure/manifest.rs
[private-io-rs]: ../../../../crates/core/src/private_io.rs
[readme-md]: ../../../../README.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[rust-scope-rs]: ../../../../crates/syntax/src/rust_scope.rs
[session-rs]: ../../../../crates/cli/src/lsp/session.rs
[skill-rs]: ../../../../crates/cli/src/cli/skill.rs
[structure-rs]: ../../../../crates/engine/src/structure.rs
