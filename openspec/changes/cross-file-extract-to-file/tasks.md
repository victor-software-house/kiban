# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `refactor.extract_to_file` config types (`preserve_headers`, `header_patterns`, `reexport_at_origin`, `visibility_promotion`, `update_callers`, `enforce_boundaries`, `allow_existing_target`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and Luau overrides.
- [ ] 1.2 Add `kiban refactor extract-file` flags (`--source`, `--symbol`, `--target`, `--preserve-headers`, `--no-preserve-headers`, `--reexport`, `--update-callers`, `--allow-boundary-violation`, `--apply`) in `kiban-cli`.
  Verify `cargo test -p kiban-cli` tests flag parsing and dry-run defaults.

## 2. Imports and Headers

- [ ] 2.1 Build cross-item reference scans and three-way import splitting (`adds`, `deletes`, `retained`) with target deduplication.
  Verify fixture tests cover moved-only, shared, kept-only, and existing-target moves in Rust, TypeScript, and Go.
- [ ] 2.2 Build leading header extraction for `header_patterns` (license lines, build tags, and pragmas).
  Verify unit tests check header copying and `--no-preserve-headers`.

## 3. Visibility, Boundaries, and LSP

- [ ] 3.1 Build visibility widening, parent `mod` wiring, origin re-exports, and caller import updates in one `EditPlan`.
  Verify multi-file tests show emitted edits compile in fixture repos.
- [ ] 3.2 Hook `kiban-arch` cycle and boundary checks plus optional `kiban-lsp-client` checks into the planner.
  Verify tests block broken layer moves and raise confidence with an active LSP.
- [ ] 3.3 Expose `extract-to-file` as a lazy code action in `kiban lsp`.
  Verify LSP tests resolve and return the multi-file edit.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
