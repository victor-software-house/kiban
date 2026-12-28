# Proposal

## Motivation

The stripped release binary is now `3.51 MB` gzip-9 in [Cargo.toml][cargo-toml].
That sits above the `3.5 MB` cap in [AGENTS.md][agents-md].
Slices S1 through S9 add new crates, so we must free binary size first.

A self-audit of `kiban` also found eight helper copies across crates.
Those helpers are `parent_dir`, `is_test_path` and `is_test_file_path`, `atomic_write` and `atomic_write_text`, `is_executable_file`, `compile_glob_set`, `percent_decode`, `read_string_list`, and `yaml_to_json`.
[README.md][readme-md] also has a stale version line.

## Changes

- Profile the release binary by crate, symbol, and section to find the top size costs.
- Trim `regex-syntax` features in [Cargo.toml][cargo-toml] from full `unicode` to only the char classes rules need.
- Swap `lsp-types` for small typed Language Server Protocol (LSP) 3.17 structs covering only methods `kiban lsp` serves.
- Audit vendored Luau build flags and the nine static Tree-sitter grammars to strip unused tables and note feature gates.
- Use `ctl-core` macros (`skill!`, `topic!`, `doc!`) in [skill.rs][skill-rs] and drop hand-built string glue.
- Move the eight helper copies across `crates/` into one shared module each with zero extra copies.
- Add a release binary-size budget check in CI, and fix the stale version line in [README.md][readme-md].

## Capabilities

### New Capabilities

- `binary-size-budget`: Tunable release binary-size caps, clear size-drift reports, small LSP 3.17 structs, and one home per shared helper.

### Modified Capabilities

None.

## Impact

- Frees compressed and unpacked space before [the roadmap][roadmap] slices S1 through S9 add crates.
- Cuts eight helper copies across crates and checks release size caps in CI.
- Keeps all CLI flags, rule results, and LSP 3.17 wire support intact for every editor.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[readme-md]: ../../../../README.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill-rs]: ../../../../crates/cli/src/cli/skill.rs
