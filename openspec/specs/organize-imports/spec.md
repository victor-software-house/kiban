# organize-imports Specification

## Purpose

Sort and clean imports while preserving local style, blank-line groups, and cycle-safe paths.

## Requirements

### Requirement: Blank-Line Groups and Side-Effect Fences

`kiban` SHALL keep blank-line import groups separate under `group_strategy = "preserve_blank_lines"`.
When `side_effect_boundary` is true, `kiban` SHALL keep side-effect imports as fixed ordering fences.

#### Scenario: Blank-line groups sort on their own

- **WHEN** a TypeScript file has two import groups split by a blank line under `group_strategy = "preserve_blank_lines"`
- **THEN** `kiban` sorts items inside each group and keeps both groups apart

#### Scenario: Side-effect import blocks moves across it

- **WHEN** a file has `import "./setup"` between two regular imports with `side_effect_boundary = true`
- **THEN** `kiban` never moves any import from below `import "./setup"` above it

### Requirement: Statistical Sort-Order Detection

`kiban` SHALL rank each sort order by normalized inversion count under `sort_mode = "auto"`.
It SHALL use the top order when its score meets `min_sort_confidence`, and SHALL use `default_sort_mode` otherwise.

#### Scenario: Case-sensitive file keeps its sort order

- **WHEN** a file scores `0.90` under `lex_sensitive` and `min_sort_confidence` is `0.75`
- **THEN** `kiban` sorts imports in that file using `lex_sensitive`

#### Scenario: Unsorted file uses the configured fallback

- **WHEN** a file scores below `min_sort_confidence` on every comparator
- **THEN** `kiban` applies `default_sort_mode` from `.kiban/init.luau`

### Requirement: Cycle-Safe Canonical Auto-Import Ranking

`kiban` SHALL group re-exported aliases by their canonical symbol.
It SHALL query `kiban-arch` strongly connected components to avoid barrel imports that create a cycle with the importing file.

#### Scenario: Cyclic barrel skipped for a direct module

- **WHEN** `a.ts` needs `Helper` from `b.ts`, and barrel `index.ts` re-exports `Helper` while importing `a.ts`
- **THEN** the ranker skips `index.ts` and picks `./b`

#### Scenario: Protected boundary picks the public entrypoint

- **WHEN** a package marks `internal/b.ts` as `protected` and `index.ts` does not reach the importing file
- **THEN** the ranker picks `index.ts`

### Requirement: Configurable Options and CLI-LSP Parity

`kiban` SHALL expose all group, sort, merge, unused-removal, and rank options in `.kiban/init.luau` and CLI flags.
`kiban check`, `kiban fix`, and `kiban lsp` SHALL emit the same `EditPlan`.

#### Scenario: Duplicate imports merge the same way

- **WHEN** a file imports two names from the same path on two lines with `merge_duplicates = true`
- **THEN** `kiban fix` and `kiban lsp` `source.organizeImports` emit the same merged edit

#### Scenario: CLI flag overrides Luau sort mode

- **WHEN** `.kiban/init.luau` sets `sort_mode = "auto"` and a user runs `kiban fix --import-sort natural`
- **THEN** `kiban` sorts imports in natural order for that run
