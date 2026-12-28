# Proposal

## Motivation

Slice S1 in the [validation roadmap][roadmap] lets `ignore` entries and inline `kiban-disable` lines cite a `task = "<ID>"` link.
When no check verifies those links, teams close tasks while leaving old suppressions in the code forever.
Checking every cited task ID against the repo's task queue turns temporary skips into enforceable rules.

## Changes

- Add a task-queue validator in `kiban-engine` that checks every `task` ID across `.kiban/init.luau`, nested ignore files, and inline `kiban-disable` lines.
- Read local YAML or JSON task files (default `tasks.yaml`) offline with zero network calls in Phase 1.
- Enforce configurable gates for unknown task IDs (`on_unknown_task`), closed tasks with live skips (`on_closed_task`), missing removal notes (`on_missing_removal_criteria`), and rules that require a task link (`require_task_for_rules`).
- Support an optional Phase-2 Luau resolver (gated by `kiban trust` in `kiban lsp`) so teams can plug in local tracker snapshots.
- Cache parsed task manifests by content hash so `kiban check`, `kiban fix`, and `kiban lsp` refresh right after `tasks.yaml` edits.

## Capabilities

### New Capabilities

- `task-queue-suppression`: Validation of suppression `task` links against local task files or Phase-2 resolvers in CLI and LSP.

### Modified Capabilities

None.
Repos that do not turn on `task_queue` keep their existing S1 ignore and disable behaviour.

## Impact

- **Crates:** `kiban-core`, `kiban-index`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `4 KB` compressed by reusing existing YAML and JSON parsers.
- **Parity:** Runs offline in local dev, pre-push hooks, CI, and `kiban lsp` with identical results.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
