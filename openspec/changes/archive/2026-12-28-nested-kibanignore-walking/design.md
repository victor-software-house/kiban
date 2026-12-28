# Design

## Context

The [validation roadmap][roadmap] queues nested ignore walking as follow-up F1 after slice S1.
One root `ignore` list works well for small repos.
In large monorepos, teams need local ignore rules beside fixtures and generated code without editing one root file on every change.

## Goals and Non-Goals

**Goals:**

- Walk nested ignore files with deepest-wins gitignore rules in `kiban check`, `kiban fix`, `kiban map`, and `kiban lsp`.
- Run `on_unused_ignore` and `on_missing_reason` checks on nested files with exact file and line reports.
- Make every file name, depth cap, comment key, and severity rule tunable in `.kiban/init.luau` and CLI flags.
- Keep LSP updates fast by clearing only the edited folder and its child folders.

**Non-Goals:**

- Changing how git reads `.gitignore` files.
- Running scripts inside nested ignore files.

## Config Surface

Every setting ships a default and accepts overrides in `.kiban/init.luau` and CLI flags:

- `ignore.nested_enabled`: bool, default `true` once turned on; flags `--nested-ignore` and `--no-nested-ignore`.
- `ignore.nested_filename`: string, default `".kibanignore"`; flag `--nested-ignore-file <name>`.
- `ignore.max_nested_depth`: optional int, default unlimited; flag `--nested-ignore-max-depth <n>`.
- `ignore.nested_on_unused` and `ignore.nested_on_missing_reason`: `"ignore" | "warn" | "error"`, drawn from root settings by default.
- `ignore.nested_metadata_keys`: list of comment tags, defaulting to `reason`, `task`, and `on-unused`.

## Design

### Folder Stack and Order

When walking a repo, `kiban-engine` builds a chain of `IgnoreStack` frames.
Each folder frame points to its parent frame.
The root frame stores the compiled rules from `.kiban/init.luau` and built-in generated-file patterns.
When the walker enters a folder with a nested ignore file, it parses that file and pushes a child frame scoped to that folder.

Path checks scan frames from deepest folder up to the root.
Inside each file, later rules beat earlier rules, matching how gitignore works.
A `!pattern` rule in a child file can bring back a path that a parent or root rule excluded.

To let child negations work inside an ignored folder, the walker checks for deeper ignore files before pruning a folder.
Setting `ignore.max_nested_depth` bounds how deep this look-ahead goes on large trees.

### Comment Tags and Audits

Nested ignore files use line-based gitignore syntax with comment tags right above a rule block:

- `# reason: <text>` explains why the repo skips those paths.
- `# task: <ID>` links the rule to a tracked task.
- `# on-unused: ignore|warn|error` sets the unused-rule level for the next block.

The parser attaches contiguous tag lines to the next rule block and resets tags on a blank line.
Each compiled rule keeps an atomic hit counter during a run.

After a full repo scan, `kiban-engine` checks every rule with zero hits against its `on_unused` level.
Each finding points to the exact nested file and line.
Scoped runs (`--changed` or explicit file paths) skip unused-rule errors for folders outside the active file set.

### Cache and LSP Parity

`kiban-index` caches each folder frame by `(folder_path, content_hash, parent_hash)`.
When `kiban lsp` sees an edit to a nested ignore file, it drops only that folder frame and its child frames.
Sibling packages stay cached.

`kiban check`, `kiban fix`, `kiban map`, and `kiban lsp` all call the same `IgnoreStack` resolver.
CLI and editor checks always return the same result.

## Risks and Trade-Offs

- **Pruned folders:** Checking for child ignore files before pruning adds a small stat cost on ignored folders.
  Teams can set `ignore.max_nested_depth` to cap that cost.
- **Hidden skips:** Setting `on_missing_reason = "error"` stops local ignore files from hiding real bugs.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
