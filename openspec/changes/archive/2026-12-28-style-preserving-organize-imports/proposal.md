# Proposal

## Motivation

Slice S4 in the [validation roadmap][roadmap] adds `EditPlan`.
Slice S5 adds Kosaraju strongly connected component (SCC) checks in `kiban-arch`.
Over time, import blocks grow noisy, unsorted, and duplicated.

Rigid sorters break intentional blank-line groups and side-effect order.
Naive auto-import pickers also choose barrel files that form module cycles.

## Changes

- Add `organize-imports` to emit pure `EditPlan` diffs in `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`).
- Keep blank-line import groups and side-effect barriers by default, with optional group rules in `.kiban/init.luau`.
- Detect each file's sort order from a normalized inversion sort score under `sort_mode = "auto"`, or fall back to a default comparator.
- Merge duplicate imports, keep attached comments, and drop unused bindings only when turned on.
- Rank auto-import paths canonically using `kiban-arch` SCC reachability so suggestions skip cyclic barrel files.

## Capabilities

### New Capabilities

- `organize-imports`: Style-aware import grouping, sort-order detection, merging, and cycle-safe auto-import ranking.

### Modified Capabilities

None.
This change builds on `EditPlan` and `kiban-arch` without changing other code formatters.

## Impact

- **Crates:** `kiban-core`, `kiban-syntax`, `kiban-arch`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `7 KB` compressed by reusing syntax trees and `kiban-arch` SCC graphs.
- **Safety:** Treats side-effect imports as barriers, keeps comments attached, and previews diffs before writing.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
