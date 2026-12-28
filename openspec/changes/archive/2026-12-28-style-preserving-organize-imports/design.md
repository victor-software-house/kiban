# Design

## Context

The [validation roadmap][roadmap] queues import organization and cycle-safe auto-import ranking as follow-up F3 after `EditPlan` (S4) and `kiban-arch` (S5).
Standard sorters enforce one fixed order and ignore module cycles.
Keeping blank-line groups, inferring file sort style, and checking strongly connected component (SCC) graphs keeps imports clean without fighting repo style.

## Goals and Non-Goals

**Goals:**

- Sort and merge imports across supported languages while keeping blank-line groups and attached comments.
- Infer a file's sort order from its existing imports under `"auto"` mode, or use a fallback order when unsorted.
- Rank auto-import paths canonically while skipping barrel re-exports that create an import cycle.
- Expose every group rule, sort mode, confidence threshold, side-effect barrier, and rank weight in `.kiban/init.luau` and CLI flags.

**Non-Goals:**

- Reformatting code or line wrapping outside import blocks.
- Expanding macros to find dynamic imports without `kiban-lsp-client`.

## Config Surface

Every setting ships a default and accepts overrides in `.kiban/init.luau` under `imports.organize` and via CLI flags:

- `enabled`: bool, default `false` until turned on by a repo or pack; flag `--organize-imports`.
- `group_strategy`: `"preserve_blank_lines" | "rules"`, default `"preserve_blank_lines"`; flag `--import-groups`.
- `groups`: ordered list of path matchers (stdlib, external, workspace, relative) used under `"rules"` mode.
- `sort_mode`: `"auto" | "lex_sensitive" | "lex_insensitive" | "natural" | "path_depth" | "none"`, default `"auto"`; flag `--import-sort`.
- `default_sort_mode`: fallback order when `"auto"` scores below threshold, default `"lex_insensitive"`.
- `min_sort_confidence`: float in `[0.5, 1.0]`, default `0.75`.
- `side_effect_boundary`: bool, default `true`, stopping imports from crossing side-effect lines like `import "./setup"`.
- `merge_duplicates` and `remove_unused`: bools defaulting to `true` and `false`.
- `auto_import`: `prefer_direct_over_barrel` (default `true`), `avoid_scc_cycles` (default `true`), `rank_weights`, and path preference globs.

## Design

### Blank-Line Groups and Side-Effect Fences

The parser scans leading imports into contiguous runs.
Under `"preserve_blank_lines"`, each blank line splits the run into separate groups.
Under `"rules"`, each import maps to the first matching rule in `groups`, with unmatched imports in a tail group.

When `side_effect_boundary = true`, each side-effect import acts as a fixed fence.
No import moves across a side-effect line during sorting or merging.
Leading comments stay attached to the next import, and trailing comments move with their own line.

### Statistical Sort-Order Detection

Under `sort_mode = "auto"`, `kiban` scores four comparators (`lex_sensitive`, `lex_insensitive`, `natural`, `path_depth`) for each group that has two or more items.
For a group of `n` items, the sort score equals `1.0 - (inversions / max_inversions)` where `max_inversions = n * (n - 1) / 2`.

Combining pair-weighted scores across the file gives a confidence score for each comparator.
If the top comparator meets `min_sort_confidence`, `kiban` uses it for that file.
Otherwise, `kiban` falls back to `default_sort_mode`.
Ties break using a configurable `auto_sort_tiebreak` order.

### Canonical Grouping and Cycle-Safe Ranking

When picking an import path for a symbol, `kiban` walks re-export chains in `kiban-index` and `kiban-arch` to group aliases by their declaring symbol.
For an importing file `F`, the ranker applies a configurable cascade:

1. Explicit path rules from `.kiban/init.luau`.
2. Cycle check: query `kiban-arch`'s Kosaraju SCC graph and skip or penalize any barrel `M` that can reach `F`.
3. Public package entrypoints required by `kiban-arch` `protected` rules.
4. Direct declaring module over a barrel file when `prefer_direct_over_barrel` is true.
5. Shortest relative module path, then lexical order.

### EditPlan and LSP Parity

The organizer emits a minimal `EditPlan` changing only modified import spans.
Files that are already organized stay unchanged.
`kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`) all call the same engine.

## Risks and Trade-Offs

- **Section banner comments:** Comments separated from imports by a blank line stay pinned to the top of their group.
  Comments right above one import move with that import.
- **Unused imports:** Unused removal stays off by default (`remove_unused = false`) unless verified by `kiban-lsp-client` or offline indexes.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
