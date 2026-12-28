# Design

## Context

The [validation roadmap][roadmap] queues task-queue suppression checks as follow-up F6 after slice S1 adds `task = "<ID>"` links to ignores and inline disables.
Unchecked task links rot as soon as teams finish the linked work.
Validating each link against the repo's task queue ensures expired suppressions fail builds until removed.

## Goals and Non-Goals

**Goals:**

- Check every `task` ID in `.kiban/init.luau`, nested ignore files, and inline `kiban-disable` lines against local task manifests.
- Flag unknown task IDs, closed tasks with active skips, and optionally missing removal notes in the task text.
- Make every file path, field name, status set, regex pattern, and severity rule tunable in `.kiban/init.luau` and CLI flags.
- Run the exact same check in `kiban check`, `kiban fix`, and `kiban lsp` with content-hash caching.

**Non-Goals:**

- Making HTTP calls to remote trackers inside Phase 1.
- Editing or closing items inside `tasks.yaml`.

## Config Surface

Every setting ships a default and accepts overrides in `.kiban/init.luau` under `task_queue` and via CLI flags:

- `task_queue.enabled`: bool, default `false` unless `sources` is set; flags `--task-queue` and `--no-task-queue`.
- `task_queue.sources`: list of local YAML or JSON paths, default `{ "tasks.yaml" }`; repeatable flag `--task-source <path>`.
- `task_queue.schema`:
  - `items_path`: dot-path to the task list, default `"tasks"` or root list.
  - `id_field` (default `"id"`), `status_field` (default `"status"`), `criteria_field` (default `"acceptance_criteria"`).
  - `open_statuses`: default `{ "open", "queued", "in_progress", "blocked" }`.
  - `closed_statuses`: default `{ "done", "closed", "cancelled", "wontfix" }`.
- `task_queue.on_unknown_task` and `task_queue.on_closed_task`: `"error" | "warn" | "ignore"`, default `"error"`.
- `task_queue.on_missing_removal_criteria`: `"ignore" | "warn" | "error"`, default `"ignore"`.
- `task_queue.removal_criteria_pattern`: optional regex checked against the task criteria text, defaulting to the rule ID or file path.
- `task_queue.require_task_for_rules`: list of rule IDs or globs requiring a `task` link, plus `require_task_on_ignore` (bool, default `false`).
- `task_queue.on_missing_source`: `"warn" | "error" | "ignore"`, default `"error"` when enabled.

## Design

### Manifest Loader and Task Index

`kiban-engine` reads each configured YAML or JSON manifest with the existing workspace parsers.
It projects records into a compact `TaskIndex` map (`id -> { status, is_open, criteria_text, source_path, line }`).

Each manifest caches by its BLAKE3 content hash.
When `tasks.yaml` changes on disk or in `kiban lsp`, `kiban` rebuilds only that file's index and re-checks buffers citing tasks from it.

### Suppression Audit Pass

During a check, `kiban-engine` gathers every active suppression:

1. Root `.kiban/init.luau` `ignore` entries with `task = "<ID>"` (or missing `task` under `require_task_on_ignore`).
2. Nested ignore entries with `# task: <ID>` when F1 is on.
3. Inline `kiban-disable` and `kiban-disable-next-line` lines with `task:<ID>` or `task=<ID>` (or matching `require_task_for_rules`).

For each task ID, the validator queries `TaskIndex`:

- An unknown ID emits `on_unknown_task` at the suppression site.
- A status in `closed_statuses` (or outside `open_statuses`) emits `on_closed_task` telling the author to drop the old skip.
- When `on_missing_removal_criteria` is active, the check tests `criteria_text` against `removal_criteria_pattern`.

### Optional Phase-2 Resolver

Teams tracking work outside local files can add a Phase-2 `.kiban/checks/*.luau` resolver that returns `{ id, status, criteria }` rows from a local cache or command.
Following [AGENTS.md][agents], Phase-2 hooks stay blocked inside `kiban lsp` until `kiban trust` runs.

## Risks and Trade-Offs

- **Different schemas:** Configurable `items_path`, field names, and status sets adapt to many task file layouts with no hardcoded format.
- **Scoped checks:** `--changed` checks only task links inside changed files and root config.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
