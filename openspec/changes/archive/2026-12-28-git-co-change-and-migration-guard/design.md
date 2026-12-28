# Design

## Context

The [validation roadmap][roadmap] queues git co-change checks and migration guards as follow-up F7 after `kiban-index` (S1) and `kiban-arch` diff checks (S5).

Import graphs miss links between files that never import each other, like a schema and its fixture or CLI flags and docs.
Partial helper migrations also leave old patterns alive when a diff updates only part of a repo.

## Goals and Non-Goals

**Goals:**

- Mine bounded local git commits to find high-confidence co-change partners and flag diffs that edit only one partner.
- Flag unfinished symbol migrations using declarative `from -> to` rules or heuristic call-replacement scans.
- Cache mined file-pair maps under `.kiban/` by `(HEAD_hash, config_hash)` so repeat runs finish in milliseconds.
- Report shallow clones or short histories as degraded coverage and fail under `--require-evidence` in strict CI.
- Expose every window, threshold, bulk-commit cap, decay value, exemption list, and severity in `.kiban/init.luau` and CLI flags.

**Non-Goals:**

- Fetching remote git history over the network.
- Running full line-level blame across multi-year histories.

## Config Surface

All guards default to off or `"warn"` and accept overrides in `.kiban/init.luau` under `history` and via CLI flags:

- `history.co_change`:
  - `enabled`: bool, default `false`; flags `--co-change` and `--no-co-change`.
  - `severity`: `"warn" | "error" | "ignore"`, default `"warn"`.
  - `window_commits`: int, default `500`; flag `--co-change-window <n>`.
  - `min_history_commits`: int, default `20`.
  - `max_files_per_commit`: int, default `30`, skipping mass formatting or rename sweeps.
  - `min_co_change_count`: int, default `5`.
  - `min_confidence`: float in `(0.0, 1.0]`, default `0.70`, checking `P(B | A) = count(A, B) / count(A)`.
  - `decay_half_life_commits`: optional int, default `None`, weighting newer commits higher when set.
  - `ignore_paths`: globs skipped during pairing (such as lockfiles), plus `allow_pairs` (`{ a, b, reason }`).
- `history.migrations`:
  - `enabled`: bool, default `false`; flags `--migration-guard` and `--no-migration-guard`.
  - `severity`: `"warn" | "error" | "ignore"`, default `"warn"`.
  - `rules`: list of `{ from, to, allow_remaining = 0, scope = "**", reason }`.
  - `heuristic_enabled` (default `false`), `heuristic_window_commits` (default `50`), `min_migrated_sites` (default `3`), and `max_remaining_report` (default `20`).
- `history.on_shallow_history`: `"warn" | "error" | "ignore"`, default `"warn"`.

## Design

### Bounded History Mining and Cache

`kiban-arch` runs local git with `--no-merges --name-only -n <window_commits>` and streams commit file lists in one pass.
It skips commits touching more than `max_files_per_commit` files and strips paths matching `ignore` or `ignore_paths`.

For each kept commit, the miner adds weight `1.0` (or `0.5 ^ (age / decay_half_life_commits)`) to each file `w(A)` and each unordered pair `w(A, B)`.
Deleted files absent from the working tree drop out of recommendations.
The sparse map of file pairs saves to `.kiban/cache/cochange-<hash>.bin` keyed by `(HEAD_hash, config_hash)`.

### Missing Partner Checks

On `--changed` or `--baseline-from-ref <ref>`, for each edited file `A`, the guard checks every partner `B` not in the diff.
When `(A, B)` is not in `allow_pairs`, `count(A, B) >= min_co_change_count`, and `w(A, B) / w(A) >= min_confidence`, `kiban` emits a report naming `A`, `B`, the ratio (for example `9/10 commits, 90%`), and up to three sample commits.

### Unfinished-Migration Guard

- **Declarative mode:** For each `{ from, to, allow_remaining, scope }` rule, `kiban-index` counts remaining call and import sites of `from` inside `scope`.
  When remaining sites exceed `allow_remaining`, `kiban` reports `to` and up to `max_remaining_report` straggler sites.
- **Heuristic mode:** Scans added and removed calls in the diff and recent `heuristic_window_commits`.
  When `Y` replaces `X` at `>= min_migrated_sites` sites while active calls to `X` still exist in `kiban-index`, `kiban` flags the remaining `X` sites.

### Shallow-History Honesty

Before trusting empty co-change results, the guard runs `git rev-parse --is-shallow-repository` and checks commit count against `min_history_commits`.
On a shallow or short clone, `kiban` marks `EvidenceStatus::DegradedHistory` and emits `on_shallow_history`.
Under `--require-evidence`, CI exits non-zero rather than passing on incomplete history.

## Risks and Trade-Offs

- **Mass refactors:** `max_files_per_commit` and `ignore_paths` drop noisy sweeps, and repos can tune both caps in `.kiban/init.luau`.
- **Single-file edits:** `allow_pairs` and a `"warn"` default let teams roll out partner checks before raising key pairs to `"error"`.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
