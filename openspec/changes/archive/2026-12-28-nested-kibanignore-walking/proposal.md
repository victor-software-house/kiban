# Proposal

## Motivation

Slice S1 in the [validation roadmap][roadmap] sets one ordered `ignore` list in `.kiban/init.luau`.
Large repos with many teams need local ignore rules next to their code.
Editing one root file for each folder leads to merge conflicts and slows down reviews.

Nested ignore files let folder owners manage local paths while keeping strict audit checks.

## Changes

- Walk nested ignore files in `kiban-engine` and `kiban-index`, using `.kibanignore` by default.
- Apply deepest-wins gitignore rules so child files override or negate parent and root rules.
- Parse `# reason:`, `# task:`, and `# on-unused:` lines and run the root audit gates on them.
- Cache per-folder ignore stacks by path and content hash across `kiban check`, `kiban fix`, `kiban map`, and `kiban lsp`.
- Expose all knobs in `.kiban/init.luau` (`ignore.nested_enabled`, `ignore.nested_filename`, `ignore.max_nested_depth`, and audit defaults) and CLI flags (`--nested-ignore`, `--no-nested-ignore`, `--nested-ignore-file`).

## Capabilities

### New Capabilities

- `nested-ignore-files`: Per-folder ignore file walking, audit checks, and subtree cache resets.

### Modified Capabilities

None.
Repos with no nested ignore files see no change in how root rules run.

## Impact

- **Crates:** `kiban-core`, `kiban-index`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `3 KB` compressed by reusing the existing glob matcher crate.
- **Safety:** Audit checks run the same way on nested files as on `.kiban/init.luau`.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
