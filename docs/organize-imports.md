# Style-preserving import sort

`kiban` sorts leading imports in TypeScript, TSX, Rust, Go, Swift, and Luau.
It keeps blank-line groups, side-effect walls, and comments in place.
It also ranks auto-imports with `kiban-arch` cycle checks so hints skip cyclic barrels.

## Setup

Each option has a default and works in `.kiban/init.luau` via `configure "imports"` or `organize_imports`:

```luau
configure "imports" {
  organize = {
    enabled = true,
    group_strategy = "preserve_blank_lines",
    groups = { "stdlib", "external", "workspace", "relative" },
    sort_mode = "auto",
    default_sort_mode = "lex_insensitive",
    min_sort_confidence = 0.75,
    auto_sort_tiebreak = { "lex_insensitive", "lex_sensitive", "natural", "path_depth" },
    side_effect_boundary = true,
    merge_duplicates = true,
    remove_unused = false,
  },
  auto_import = {
    prefer_direct_over_barrel = true,
    avoid_scc_cycles = true,
    rank_weights = {
      explicit_rule = 1000.0,
      cycle_penalty = 10000.0,
      protected_entrypoint = 500.0,
      direct_over_barrel = 100.0,
      path_depth_penalty = 1.0,
    },
    preferred_paths = {},
    avoided_paths = {},
  },
}
```

### CLI and env flags

CLI flags beat `KIBAN_*` env vars, which beat `.kiban/init.luau`:

| Flag | Env var | Values |
|:--|:--|:--|
| `--organize-imports` | `KIBAN_ORGANIZE_IMPORTS` | boolean flag to turn on import sorting |
| `--import-groups <STRATEGY>` | `KIBAN_IMPORT_GROUPS` | `preserve_blank_lines`, `rules` |
| `--import-sort <MODE>` | `KIBAN_IMPORT_SORT` | `auto`, `lex_sensitive`, `lex_insensitive`, `natural`, `path_depth`, `none` |

## Groups, walls, and comments

With `group_strategy = "preserve_blank_lines"`, blank lines split imports into groups that sort in place.
With `group_strategy = "rules"`, imports split into groups for `stdlib`, `external`, `workspace`, `relative`, or globs.

With `side_effect_boundary = true`, side-effect imports such as `import "./setup"` or Go `_ "pkg"` act as walls.
Comments right above an import move with it, and inline comments stay on that line.
Banners with a blank line below stay pinned at the top of their group.

## Auto sort detection

With `sort_mode = "auto"`, `kiban` scores four sort orders (`lex_sensitive`, `lex_insensitive`, `natural`, `path_depth`).
Each score uses pair counts: `1.0 - inversions / max_inversions`.
If the top score hits `min_sort_confidence`, `kiban` keeps that file's order.
If not, `kiban` falls back to `default_sort_mode`.

## Cycle-safe auto-import rank

`CanonicalExportIndex` in `kiban-arch` walks re-export chains and groups aliases by source module.
For a file `F`, `rank_auto_imports` applies five steps:

1. Check `preferred_paths` and `avoided_paths` globs.
2. Check cycles via `SccReachability` to skip cyclic barrels when a clean path exists.
3. Prefer public entry files set by `kiban-arch` `protected` rules.
4. Prefer direct source files over barrels when `prefer_direct_over_barrel = true`.
5. Pick the shortest relative path, then lexical order.

## CLI and LSP match

`kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`) share one code path.
All three emit minimal, verified `EditPlan` byte edits.
Files that match the active style stay as they are.
