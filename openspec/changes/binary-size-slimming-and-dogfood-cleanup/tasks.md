# Tasks

## 1. Base Size Profile

- [ ] 1.1 Measure stripped release unpacked bytes, gzip-9 bytes, and per-crate `.text` and `.rodata` symbol sizes on this repo.
  Verify by saving repeatable command output in the change evidence note.
- [ ] 1.2 Audit `mlua` Luau build flags and all nine Tree-sitter grammar object sizes in [Cargo.toml][cargo-toml].
  Verify by logging per-grammar and Luau object byte counts.

## 2. Crate and Grammar Slimming

- [ ] 2.1 Trim `regex-syntax` features in [Cargo.toml][cargo-toml] from full `unicode` to only the char classes rules and parsers need.
  Verify `cargo test --workspace` passes and log the gzip-9 byte cut.
- [ ] 2.2 Swap `lsp-types` for small typed LSP 3.17 structs in `crates/cli/src/lsp/` for all active calls, notices, findings, and edits.
  Verify [lsp_and_ide.rs][lsp-and-ide-rs] and JSON round-trip golden tests pass with `lsp-types` gone from `Cargo.lock`.
- [ ] 2.3 Apply audited Luau and Tree-sitter size cuts while keeping all nine languages and Phase-1/Phase-2 sandbox tests intact.
  Verify `cargo test --workspace` passes and log gzip-9 and unpacked deltas.

## 3. Macro Use and Helper Cleanup

- [ ] 3.1 Move [skill.rs][skill-rs] to `ctl-core` macros (`skill!`, `topic!`, `doc!`, `text!`).
  Verify `kiban skill`, `kiban describe`, and [cli_surface.rs][cli-surface-rs] snapshot tests pass.
- [ ] 3.2 Merge `parent_dir`, `is_test_path`/`is_test_file_path`, `atomic_write`/`atomic_write_text`, `is_executable_file`, `compile_glob_set`, `percent_decode`, `read_string_list`, and `yaml_to_json` into one shared module each.
  Verify `rg` finds one copy per helper and `cargo test --workspace` passes.
- [ ] 3.3 Fix the stale `Version 0.0.0` line in [README.md][readme-md] to match crate release metadata.
  Verify [README.md][readme-md] passes markdown and typo checks.

## 4. Tunable Binary-Size Budget Gate

- [ ] 4.1 Build the tunable release binary-size check with `.kiban/init.luau` `size_budget` settings and CLI flags (`--compressed-max-bytes`, `--unpacked-max-bytes`, `--compression-level`, `--warn-ratio`).
  Verify unit and end-to-end tests cover pass, warn-ratio, over-cap failure, and CLI-over-Luau order.
- [ ] 4.2 Wire the size gate into CI release checks and confirm the slimmed binary sits well below `3.5 MB` gzip-9 and `9 MB` unpacked.
  Verify the check exits `0` and speed checks stay within baseline noise.

## 5. Bundle Contract and Checks

- [ ] 5.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], matching `docs/` pages, rustdoc on new or changed public items, and a `.changeset/` note.
  Verify `mise run verify` passes with zero warnings or errors.

[agents-md]: ../../../AGENTS.md
[cargo-toml]: ../../../Cargo.toml
[cli-surface-rs]: ../../../crates/cli/tests/it/cli_surface.rs
[lsp-and-ide-rs]: ../../../crates/cli/tests/it/lsp_and_ide.rs
[readme-md]: ../../../README.md
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
