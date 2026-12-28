# Nested Ignore Files

`kiban` walks `.kibanignore` files per folder in `kiban check`, `kiban fix`, `kiban map`, and `kiban lsp`.
One shared `IgnoreStack` keeps CLI commands and the language server in sync.

## Precedence and Scoping

Root rules from `.kiban/init.luau` and `repo.generated` form the base frame.
Each nested ignore file adds a child frame scoped strictly to its own folder and descendants.

Rules inside one file apply from top to bottom, so later lines win.
Across folders, deeper files win over parent and root rules, and `!` re-includes paths excluded above.

Before pruning an ignored folder during a directory walk, `kiban` checks whether a deeper ignore file within `max_nested_depth` contains a `!` negation rule.
Teams on very large trees can set `max_nested_depth` to cap look-ahead traversal cost.

## Comment Metadata Tags and Audits

Nested ignore files use line-based gitignore syntax with contiguous comment tags directly above a rule block:

```gitignore
# reason: generated parser fixtures
# task: ENG-42
# on-unused: warn
generated/**
!generated/valid.rs
```

Contiguous tag lines attach to every rule in the immediately following block.
A blank line or a new comment block after rules resets pending tags.
Full repository runs enforce `on_unused_ignore` and `on_missing_reason` with exact file and line spans.
Scoped runs (`--changed`) skip unused-rule diagnostics and limit missing-reason and bad-tag diagnostics to folders touched by active paths.

## Configuration and CLI Overrides

Every setting ships a default and accepts overrides in `.kiban/init.luau`, environment variables, and CLI flags:

```luau
ignore {
  nested_enabled = true,
  nested_filename = ".kibanignore",
  max_nested_depth = 6,
  nested_on_unused = "error",
  nested_on_missing_reason = "error",
  nested_metadata_keys = { "reason", "task", "on-unused" },
  on_unused_ignore = "warn",
  on_missing_reason = "warn",
  { paths = { "fixtures/**" }, reason = "test fixtures" },
}
```

CLI flags beat environment variables, which beat `.kiban/init.luau`:

- `--nested-ignore` (`KIBAN_NESTED_IGNORE`): enable nested ignore walking.
- `--no-nested-ignore`: disable nested ignore walking and apply only root rules.
- `--nested-ignore-file <NAME>` (`KIBAN_NESTED_IGNORE_FILE`): override the nested ignore filename.
- `--nested-ignore-max-depth <N>` (`KIBAN_NESTED_IGNORE_MAX_DEPTH`): cap directory depth below the repository root.

## Subtree Cache and LSP Parity

`kiban-index` caches compiled folder frames by `(folder_path, content_hash, parent_hash)`.
When a nested ignore file changes in `kiban lsp`, `kiban` drops only that folder and its descendants.
It then publishes tag or missing-reason findings on the ignore file and re-checks open buffers in that subtree without touching sibling folders.
