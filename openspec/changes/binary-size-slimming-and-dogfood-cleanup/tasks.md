# Tasks

## 1. Base Size Profile

- [x] 1.1 Measure stripped release unpacked bytes, gzip-9 bytes, and per-crate `.text` and `.rodata` symbol sizes on this repo.
  Verify by saving repeatable command output in the change evidence note.
  Baseline on Linux x86-64: `16_057_560` bytes unpacked (`.rodata` `9_953_424`, `.text` `4_555_513`, `.eh_frame` `668_436`) and `3_582_543` bytes gzip-9.
- [x] 1.2 Audit `mlua` Luau build flags and all nine Tree-sitter grammar object sizes in [Cargo.toml][cargo-toml].
  Verify by logging per-grammar and Luau object byte counts.
  Measured static grammars (`9_898_582` B total: Swift `4_120_665`, TypeScript `2_843_749`, Bash `1_332_862`, Rust `1_106_986`, others `509_698`) and Luau (`970_687` B).

## 2. Crate and Grammar Slimming

- [x] 2.1 Trim `regex-syntax` features in [Cargo.toml][cargo-toml] from full `unicode` to only the char classes rules and parsers need.
  Verify `cargo test --workspace` passes and log the gzip-9 byte cut.
  Narrowed `regex-syntax` to `["std", "unicode-perl", "unicode-case"]`; workspace tests pass cleanly.
- [x] 2.2 Swap `lsp-types` for small typed LSP 3.17 structs in `crates/cli/src/lsp/` for all active calls, notices, findings, and edits.
  Verify [lsp_and_ide.rs][lsp-and-ide-rs] and JSON round-trip golden tests pass with `lsp-types` gone from `Cargo.lock`.
  Added [proto.rs][proto-rs] and removed `lsp-types`, `bitflags@1.3.2`, and `fluent-uri` from `Cargo.lock`; all LSP tests pass.
- [x] 2.3 Apply audited Luau and Tree-sitter size cuts while keeping all nine languages and Phase-1/Phase-2 sandbox tests intact.
  Verify `cargo test --workspace` passes and log gzip-9 and unpacked deltas.
  Dropped redundant `mlua` `vendored` feature (removing `lua-src` and `luajit-src`).
  Release binary shrank to `15_758_584` B unpacked (`-298_976` B) and `3_458_819` B gzip-9 (`-123_724` B).

## 3. Macro Use and Helper Cleanup

- [x] 3.1 Move [skill.rs][skill-rs] to `ctl-core` macros (`skill!`, `topic!`, `doc!`, `text!`).
  Verify `kiban skill`, `kiban describe`, and [cli_surface.rs][cli-surface-rs] snapshot tests pass.
  Confirmed [skill.rs][skill-rs] uses `ctl-core` macros with updated `check-size` entry and snapshots.
- [x] 3.2 Merge all eight copied helpers into one shared module each.
  Verify `rg` finds one copy per helper and `cargo test --workspace` passes.
  Moved all eight helpers into `kiban-core`, `kiban-syntax`, and `kiban-engine` ([fs_path.rs][fs-path-rs], [yaml.rs][yaml-rs], [private_io.rs][private-io-rs], [path.rs][path-rs], [files.rs][files-rs]).
- [x] 3.3 Fix the stale `Version 0.0.0` line in [README.md][readme-md] to match crate release metadata.
  Verify [README.md][readme-md] passes markdown and typo checks.
  Updated [README.md][readme-md] and [AGENTS.md][agents-md] to reflect `0.0.4` and changeset releases.

## 4. Tunable Binary-Size Budget Gate

- [x] 4.1 Build the tunable release binary-size check with `.kiban/init.luau` `size_budget` settings and CLI flags.
  Verify unit and end-to-end tests cover pass, warn-ratio, over-cap failure, and CLI-over-Luau order.
  Implemented `kiban check-size` in [size_budget.rs][size-budget-rs] with unit tests and [size_budget.rs][size-budget-it].
- [x] 4.2 Wire the size gate into CI release checks and confirm the slimmed binary meets budget.
  Verify exit `0` and steady speed.
  Added [size.sh][size-sh] and [init.luau][init-luau] `size_budget`.
  Gzip-9 is `3_458_819` B (`41_181` B under cap); cold check is `79 ms` (down from `135 ms`).

## 5. Bundle Contract and Checks

- [x] 5.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], matching `docs/` pages, rustdoc on new or changed public items, and a `.changeset/` note.
  Verify `mise run verify` passes with zero warnings or errors.
  Updated `SkillDoc`, `CommandMeta`, snapshots, rustdoc, and [s0 changeset][s0-changeset]; full offline verification passes cleanly.

[agents-md]: ../../../AGENTS.md
[cargo-toml]: ../../../Cargo.toml
[cli-surface-rs]: ../../../crates/cli/tests/it/cli_surface.rs
[files-rs]: ../../../crates/engine/src/files.rs
[fs-path-rs]: ../../../crates/core/src/fs_path.rs
[init-luau]: ../../../.kiban/init.luau
[lsp-and-ide-rs]: ../../../crates/cli/tests/it/lsp_and_ide.rs
[path-rs]: ../../../crates/syntax/src/path.rs
[private-io-rs]: ../../../crates/core/src/private_io.rs
[proto-rs]: ../../../crates/cli/src/lsp/proto.rs
[readme-md]: ../../../README.md
[s0-changeset]: ../../../.changeset/s0-binary-slimming-and-size-budget.md
[size-budget-it]: ../../../crates/cli/tests/it/size_budget.rs
[size-budget-rs]: ../../../crates/cli/src/cli/size_budget.rs
[size-sh]: ../../../mise-tasks/check/size.sh
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
[yaml-rs]: ../../../crates/core/src/yaml.rs
