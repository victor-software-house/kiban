# Tasks

## 1. Config and CLI

- [x] 1.1 Add `refactor.extract_to_file` config types (`preserve_headers`, `header_patterns`, `reexport_at_origin`, `visibility_promotion`, `update_callers`, `enforce_boundaries`, `allow_existing_target`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and Luau overrides.
  Verified 2026-12-28 UTC: added [extract_file.rs][core-extract-file] and [tests.rs][luau-tests]; `MISE_ENV=ci,checks mise run test` passed all config and Luau override tests.
- [x] 1.2 Add `kiban refactor extract-file` flags (`--source`, `--symbol`, `--target`, `--preserve-headers`, `--no-preserve-headers`, `--reexport`, `--update-callers`, `--allow-boundary-violation`, `--apply`) in `kiban-cli`.
  Verify `cargo test -p kiban-cli` tests flag parsing and dry-run defaults.
  Verified 2026-12-28 UTC: added subcommand flags in [args.rs][cli-args], handler in [extract_file.rs][cli-extract-file], and tests in [extract_to_file.rs][it-extract]; `MISE_ENV=ci,checks mise run test` passed.

## 2. Imports and Headers

- [x] 2.1 Build cross-item reference scans and three-way import splitting (`adds`, `deletes`, `retained`) with target deduplication.
  Verify fixture tests cover moved-only, shared, kept-only, and existing-target moves in Rust, TypeScript, and Go.
  Verified 2026-12-28 UTC: added [decls.rs][engine-decls], [imports.rs][engine-imports], [parse.rs][engine-imports-parse], and [tests.rs][engine-tests]; `MISE_ENV=ci,checks mise run test` passed Rust, TypeScript, and Go cases.
- [x] 2.2 Build leading header extraction for `header_patterns` (license lines, build tags, and pragmas).
  Verify unit tests check header copying and `--no-preserve-headers`.
  Verified 2026-12-28 UTC: added [headers.rs][engine-headers] and header tests in [tests.rs][engine-tests] and [extract_to_file.rs][it-extract]; `MISE_ENV=ci,checks mise run test` passed.

## 3. Visibility, Boundaries, and LSP

- [x] 3.1 Build visibility widening, parent `mod` wiring, origin re-exports, and caller import updates in one `EditPlan`.
  Verify multi-file tests show emitted edits compile in fixture repos.
  Verified 2026-12-28 UTC: added [visibility.rs][engine-visibility], [callers.rs][engine-callers], and [extract_file.rs][engine-extract]; `extract_to_file.rs` compiles emitted Rust files with `rustc` under `MISE_ENV=ci,checks mise run test`.
- [x] 3.2 Hook `kiban-arch` cycle and boundary checks plus optional `kiban-lsp-client` checks into the planner.
  Verify tests block broken layer moves and raise confidence with an active LSP.
  Verified 2026-12-28 UTC: added [extract_guard.rs][arch-guard] and LSP enrichment in [extract_file.rs][cli-extract-file]; `MISE_ENV=ci,checks mise run test` passed boundary blocking and LSP confidence tests.
- [x] 3.3 Expose `extract-to-file` as a lazy code action in `kiban lsp`.
  Verify LSP tests resolve and return the multi-file edit.
  Verified 2026-12-28 UTC: added [extract_action.rs][lsp-extract] and wired `codeAction/resolve` in [session.rs][lsp-session]; LSP round-trip test in [extract_to_file.rs][it-extract] passed.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  Verified 2026-12-28 UTC: updated [skill.rs][skill], [AGENTS.md][agents], [extract-to-file.md][doc-extract], and `.changeset/cross-file-extract-to-file.md`; `MISE_ENV=ci,checks mise run verify` and `MISE_ENV=ci,checks mise run specs` passed.

[agents]: ../../../../AGENTS.md
[arch-guard]: ../../../../crates/arch/src/contracts/extract_guard.rs
[cli-args]: ../../../../crates/cli/src/cli/args.rs
[cli-extract-file]: ../../../../crates/cli/src/commands/refactor/extract_file.rs
[core-extract-file]: ../../../../crates/core/src/plan/extract_file.rs
[doc-extract]: ../../../../docs/extract-to-file.md
[engine-callers]: ../../../../crates/engine/src/engine/extract_file/callers.rs
[engine-decls]: ../../../../crates/engine/src/engine/extract_file/decls.rs
[engine-extract]: ../../../../crates/engine/src/engine/extract_file.rs
[engine-headers]: ../../../../crates/engine/src/engine/extract_file/headers.rs
[engine-imports]: ../../../../crates/engine/src/engine/extract_file/imports.rs
[engine-imports-parse]: ../../../../crates/engine/src/engine/extract_file/imports/parse.rs
[engine-tests]: ../../../../crates/engine/src/engine/extract_file/tests.rs
[engine-visibility]: ../../../../crates/engine/src/engine/extract_file/visibility.rs
[it-extract]: ../../../../crates/cli/tests/it/extract_to_file.rs
[lsp-extract]: ../../../../crates/cli/src/lsp/extract_action.rs
[lsp-session]: ../../../../crates/cli/src/lsp/session.rs
[luau-tests]: ../../../../crates/luau/src/sandbox/tests.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
