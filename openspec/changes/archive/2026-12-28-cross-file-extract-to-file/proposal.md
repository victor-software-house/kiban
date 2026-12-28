# Proposal

## Motivation

Slice S4 in the [validation roadmap][roadmap] adds `EditPlan`, slice S5 adds `kiban-arch`, and slice S8 adds `kiban-lsp-client`.
As code grows, files get too large and teams split top-level items into new sibling files.
Moving code by hand takes time because authors must sort imports, copy file headers, fix callers, and avoid new module cycles.

## Changes

- Add `extract-to-file` to move top-level items into a new or existing file and return a pure multi-file `EditPlan`.
- Split source imports into three sets (moved-only, shared, and kept) based on symbol use in moved and kept code.
- Copy matching file headers (license text, build tags, and pragmas) when creating a new target file.
- Update visibility, caller imports, or origin re-exports based on config, and check the move against `kiban-arch` cycle and boundary rules.
- Add `kiban refactor extract-file` for CLI preview and apply, plus a lazy code action in `kiban lsp`.

## Capabilities

### New Capabilities

- `extract-to-file`: Cross-file item moves with import splitting, header copying, visibility updates, and boundary checks.

### Modified Capabilities

None.
This change builds on `EditPlan`, `kiban-arch`, and `kiban-lsp-client` without changing single-file lint rules.

## Impact

- **Crates:** `kiban-core`, `kiban-index`, `kiban-arch`, `kiban-luau`, `kiban-engine`, `kiban-lsp-client`, and `kiban-cli`.
- **Binary size:** Adds under `8 KB` compressed by reusing syntax trees, `kiban-arch`, and `EditPlan`.
- **Safety:** Previews diffs by default, checks content hashes before writing, and blocks unsafe moves with clear reasons.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
