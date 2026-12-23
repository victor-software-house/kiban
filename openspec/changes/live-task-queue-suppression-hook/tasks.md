# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `task_queue` config types (`enabled`, `sources`, `schema`, `open_statuses`, `closed_statuses`, `on_unknown_task`, `on_closed_task`, `on_missing_removal_criteria`, `removal_criteria_pattern`, `require_task_for_rules`, `require_task_on_ignore`, `on_missing_source`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and custom field maps.
- [ ] 1.2 Add CLI flags `--task-queue`, `--no-task-queue`, and `--task-source` in `kiban-cli` via `ctl-core`.
  Verify `cargo test -p kiban-cli` tests flag and Luau override order.

## 2. Manifest Index and Audits

- [ ] 2.1 Build YAML and JSON `TaskIndex` loading with custom field paths and BLAKE3 content-hash caching in `kiban-engine`.
  Verify unit tests cover lists, nested `items_path`, custom keys, and bad manifest errors.
- [ ] 2.2 Check task links in root ignores, nested ignores, and inline disables for `on_unknown_task`, `on_closed_task`, `on_missing_removal_criteria`, `require_task_for_rules`, and `require_task_on_ignore`.
  Verify tests check exact file, line, rule ID, and task ID reports in every mode.

## 3. Phase-2 Hooks and LSP

- [ ] 3.1 Wire optional Phase-2 Luau task hooks with `TrustStore` gating inside `kiban lsp`.
  Verify tests block Phase-2 hooks in untrusted LSP sessions and run them after `kiban trust`.
- [ ] 3.2 Connect manifest edits in `kiban lsp` to `TaskIndex` resets and open-buffer re-checks.
  Verify LSP tests emit expired-skip errors right after closing a task in `tasks.yaml`.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
