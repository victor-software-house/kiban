# Task Queue Suppression Checks

`kiban` validates every `task` link across root ignores, nested `.kibanignore` files, and inline `kiban-disable` comments.
One shared `TaskManifestCache` keeps `kiban check`, `kiban fix`, and `kiban lsp` in sync.

## Local Manifests and Schema

`kiban` reads local YAML or JSON files offline with zero network calls.
The default path is `tasks.yaml`.
When `items_path` is unset, `kiban` reads a top-level `tasks` list or a root list.

Every field name and status list is configurable in `.kiban/init.luau`:

```luau
task_queue {
  enabled = true,
  sources = { "tasks.yaml" },
  schema = {
    items_path = "tasks",
    id_field = "id",
    status_field = "status",
    criteria_field = "acceptance_criteria",
    open_statuses = { "open", "queued", "in_progress", "blocked" },
    closed_statuses = { "done", "closed", "cancelled", "wontfix" },
  },
  on_unknown_task = "error",
  on_closed_task = "error",
  on_missing_removal_criteria = "warn",
  require_task_for_rules = { "arch/*" },
  require_task_on_ignore = false,
  on_missing_source = "error",
}
```

Tasks whose status sits in `closed_statuses` or outside `open_statuses` count as closed.
Inline comments accept both `task:<ID>` and `task=<ID>` before or after `--`.

## Audit Rules

- `kiban/unknown-task`: emitted when a cited task ID is absent from all sources (`on_unknown_task`).
- `kiban/closed-task`: emitted when a cited task is closed so the skip must be removed (`on_closed_task`).
- `kiban/missing-removal-criteria`: emitted when an open task lacks the rule ID, file path, or `removal_criteria_pattern` in its criteria field (`on_missing_removal_criteria`).
- `kiban/missing-task-link`: emitted when an inline disable matches `require_task_for_rules` or an ignore entry has no task link under `require_task_on_ignore`.
- `kiban/missing-task-source`: emitted when a configured manifest file does not exist (`on_missing_source`).
- `kiban/invalid-task-manifest`: emitted when a manifest fails YAML or JSON parsing or misses required fields.

## CLI and Environment Overrides

CLI flags beat environment variables, which beat `.kiban/init.luau`:

- `--task-queue` (`KIBAN_TASK_QUEUE`): turn on task-link checks.
- `--no-task-queue`: turn off task-link checks.
- `--task-source <PATH>` (`KIBAN_TASK_SOURCE`): replace the list of local manifest files (repeatable).

Scoped `--changed` runs check root ignores, changed files, and touched nested ignore folders.

## Phase-2 Resolvers and LSP Parity

Teams tracking tasks outside local files can add a `resolve = function(ctx) ... end` callback in `.kiban/checks/*.luau`.
Each resolver returns `{ id, status, criteria }` rows using Phase-2 `fs`, `json`, `yaml`, or `proc` helpers.

In `kiban lsp`, local manifest checks run offline for every repository.
Editing a task file rebuilds only that file's BLAKE3 entry and refreshes open buffers right away.
Phase-2 `resolve` hooks stay blocked in `kiban lsp` until `kiban trust` runs.
