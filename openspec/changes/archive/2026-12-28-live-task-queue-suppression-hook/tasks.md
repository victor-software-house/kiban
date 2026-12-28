# Tasks

## 1. Config and CLI

- [x] 1.1 Add `task_queue` config types (`enabled`, `sources`, `schema`, `open_statuses`, `closed_statuses`, `on_unknown_task`, `on_closed_task`, `on_missing_removal_criteria`, `removal_criteria_pattern`, `require_task_for_rules`, `require_task_on_ignore`, `on_missing_source`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and custom field maps.
  - 2026-12-28 UTC: Added `TaskQueueConfig`, `TaskQueueSchema`, and `TaskQueueOverride` in [task_queue.rs][core-tq] plus Luau bindings in [sandbox/task_queue.rs][luau-tq].
    Verified defaults, custom fields, and empty Luau tables in [plan/tests.rs][core-tests] and [sandbox/tests.rs][luau-tests] on a Linux devbox.
- [x] 1.2 Add CLI flags `--task-queue`, `--no-task-queue`, and `--task-source` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag and Luau override order.
  - 2026-12-28 UTC: Added `TaskQueueArgs` in [args/task_queue.rs][args-tq] and wired it into `check`, `fix`, and `lsp`.
    Verified flag, env, and Luau override order in [cli/tests.rs][cli-tests] and [it/task_queue.rs][it-tq] on a Linux devbox.

## 2. Manifest Index and Audits

- [x] 2.1 Build YAML and JSON `TaskIndex` loading with custom field paths and BLAKE3 content-hash caching in `kiban-engine`.
  Verify unit tests cover lists, nested `items_path`, custom keys, and bad manifest errors.
  - 2026-12-28 UTC: Built `TaskIndex` and `TaskManifestCache` in [index.rs][engine-index].
    Verified YAML, JSON, root lists, dot-paths, custom keys, hash caching, and errors in [task_queue/tests.rs][engine-tests] on a Linux devbox.
- [x] 2.2 Check task links in root ignores, nested ignores, and inline disables for `on_unknown_task`, `on_closed_task`, `on_missing_removal_criteria`, `require_task_for_rules`, and `require_task_on_ignore`.
  Verify tests check exact file, line, rule ID, and task ID reports in every mode.
  - 2026-12-28 UTC: Added `task:<ID>` and `task=<ID>` parsing in [syntax/ignore.rs][syntax-ignore] and task audits in [audit.rs][engine-audit].
    Verified exact file, line, rule ID, and task ID output in [task_queue/tests.rs][engine-tests] and [it/task_queue.rs][it-tq] on a Linux devbox.

## 3. Phase-2 Hooks and LSP

- [x] 3.1 Wire optional Phase-2 Luau task hooks with `TrustStore` gating inside `kiban lsp`.
  Verify tests block Phase-2 hooks in untrusted LSP sessions and run them after `kiban trust`.
  - 2026-12-28 UTC: Added `run_task_queue_resolvers` in [worker/task_queue.rs][luau-worker] and `LspTaskQueueState` in [lsp/task_queue.rs][lsp-tq].
    Verified untrusted LSP skips the hook and trusted LSP runs it in [it/task_queue.rs][it-tq] on a Linux devbox.
- [x] 3.2 Connect manifest edits in `kiban lsp` to `TaskIndex` resets and open-buffer re-checks.
  Verify LSP tests emit expired-skip errors right after closing a task in `tasks.yaml`.
  - 2026-12-28 UTC: Wired manifest edits in [lsp/session.rs][lsp-session] and [documents.rs][lsp-docs] to refresh open buffers.
    Verified live `kiban/closed-task` updates after editing `tasks.yaml` in [it/task_queue.rs][it-tq] on a Linux devbox.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [task-queue.md][docs-tq], rustdoc, snapshots, and `.changeset/live-task-queue-suppression-hook.md`.
    Verified `format`, `lint`, `doc`, `check:features`, `test` (`INSTA_UPDATE=no`), `test:doc`, `deny`, `deps`, `check:structure`, and `specs` pass on a Linux devbox.

[agents]: ../../../../AGENTS.md
[args-tq]: ../../../../crates/cli/src/cli/args/task_queue.rs
[cli-tests]: ../../../../crates/cli/src/cli/tests.rs
[core-tests]: ../../../../crates/core/src/plan/tests.rs
[core-tq]: ../../../../crates/core/src/plan/task_queue.rs
[docs-tq]: ../../../../docs/task-queue.md
[engine-audit]: ../../../../crates/engine/src/suppressions/task_queue/audit.rs
[engine-index]: ../../../../crates/engine/src/suppressions/task_queue/index.rs
[engine-tests]: ../../../../crates/engine/src/suppressions/task_queue/tests.rs
[it-tq]: ../../../../crates/cli/tests/it/task_queue.rs
[lsp-docs]: ../../../../crates/cli/src/lsp/session/documents.rs
[lsp-session]: ../../../../crates/cli/src/lsp/session.rs
[lsp-tq]: ../../../../crates/cli/src/lsp/task_queue.rs
[luau-tests]: ../../../../crates/luau/src/sandbox/tests.rs
[luau-tq]: ../../../../crates/luau/src/sandbox/task_queue.rs
[luau-worker]: ../../../../crates/luau/src/worker/task_queue.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
[syntax-ignore]: ../../../../crates/syntax/src/ignore.rs
