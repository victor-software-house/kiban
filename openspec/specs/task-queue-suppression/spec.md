# task-queue-suppression Specification

## Purpose

Check task links on ignores and inline disables against local manifests or trusted Luau hooks.

## Requirements

### Requirement: Task Link Checks Against Local Manifests

`kiban` SHALL check every `task` ID in ignore rules and inline disables against local task manifests.
It SHALL report unknown or closed tasks using `on_unknown_task` and `on_closed_task`.

#### Scenario: Closed task fails the check

- **WHEN** `tasks.yaml` marks `T-104` as `done` and `src/parser.rs` still has `// kiban-disable-next-line dup/exact -- task:T-104` under `on_closed_task = "error"`
- **THEN** `kiban check` emits an error at `src/parser.rs` saying `T-104` is closed and the skip must go

#### Scenario: Unknown task ID fails the check

- **WHEN** an ignore rule in `.kiban/init.luau` cites `task = "T-999"`, which is absent from `tasks.yaml`, under `on_unknown_task = "error"`
- **THEN** `kiban check` emits an error at that ignore rule naming `T-999`

### Requirement: Configurable Schema, Statuses, and Removal Notes

`kiban` SHALL read manifest paths, field names, open and closed status lists, mandatory task rules, and removal-note rules from `.kiban/init.luau` and CLI flags.

#### Scenario: Custom JSON fields and status labels work

- **WHEN** `.kiban/init.luau` sets `id_field = "key"`, `status_field = "state"`, and `open_statuses = { "active" }` for `queue.json`
- **THEN** `kiban check` accepts skips linked to `state = "active"` items in `queue.json`

#### Scenario: Missing removal note warns when turned on

- **WHEN** `on_missing_removal_criteria = "warn"` is set and open task `T-202` lacks the rule ID or configured pattern in its criteria field
- **THEN** `kiban check` emits a warning at the skip naming `T-202`

### Requirement: Mandatory Task Links for Protected Rules

`kiban` SHALL enforce `require_task_for_rules` and `require_task_on_ignore` so matching skips fail unless they cite a valid open task.

#### Scenario: Inline disable without a task fails on a protected rule

- **WHEN** `require_task_for_rules = { "arch/*" }` is set and a file adds `// kiban-disable-next-line arch/layers -- temporary` with no task ID
- **THEN** `kiban check` emits an error asking for an open task link

#### Scenario: Unprotected rule still allows a reason-only skip

- **WHEN** `require_task_for_rules = { "arch/*" }` is set and a file disables `style/line-limit` with a reason and no task ID
- **THEN** `kiban check` accepts that skip with no task link

### Requirement: Phase-2 Trust Boundary and LSP Updates

`kiban` SHALL run local manifest checks offline in CLI and LSP, and SHALL refresh open buffers when a manifest changes.
In `kiban lsp`, `kiban` SHALL gate Phase-2 task hooks behind `kiban trust`.

#### Scenario: Editing a task file updates LSP diagnostics

- **WHEN** a user changes `T-104` from `open` to `done` in `tasks.yaml` during a `kiban lsp` session
- **THEN** `kiban lsp` rebuilds `TaskIndex` and flags open files citing `T-104`

#### Scenario: Untrusted LSP repo blocks Phase-2 task hooks

- **WHEN** an untrusted repo registers a Phase-2 Luau task resolver hook
- **THEN** `kiban lsp` skips that hook until `kiban trust` runs
