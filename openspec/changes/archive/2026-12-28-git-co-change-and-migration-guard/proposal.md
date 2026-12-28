# Proposal

## Motivation

Slice S1 in the [validation roadmap][roadmap] adds `kiban-index` and `--changed` scoping.
Slice S5 adds diff checks in `kiban-arch`.
Two common change bugs still escape syntax and import checks.

First, an edit can touch one file and forget a tightly linked partner file (such as a schema and its fixture).
Second, a diff can migrate some callers off an old helper while leaving stragglers behind.
Mining bounded local git history with `kiban-index` catches both bugs during PR and pre-push checks.

## Changes

- Add a bounded git co-change miner in `kiban-arch` to compute file-pair counts and `P(B | A)` ratios over recent non-merge commits.
  Cache results under `.kiban/` by `HEAD` hash and config hash.
- Emit missing-partner warnings or errors on `--changed` and `--baseline-from-ref` runs when a diff edits `A` without a high-confidence partner `B`, with `allow_pairs` and path ignores.
- Add an unfinished-migration guard supporting declarative `from -> to` rules in `.kiban/init.luau` and optional heuristic replacement checks, listing remaining call sites from `kiban-index`.
- Detect shallow git clones and short histories honestly, emitting a coverage notice and failing under `--require-evidence` in strict CI.
- Expose every window size, count, ratio, bulk-commit cap, decay half-life, migration rule, and severity in `.kiban/init.luau` and CLI flags.

## Capabilities

### New Capabilities

- `co-change-migration-guard`: Bounded git co-change partner alerts, unfinished-migration checks, and shallow-history evidence reporting.

### Modified Capabilities

None.
Full-tree checks with history guards off run unchanged.

## Impact

- **Crates:** `kiban-core`, `kiban-index`, `kiban-arch`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `8 KB` compressed by reusing existing git helpers and `kiban-index`.
- **Speed:** Caching by `(HEAD_hash, config_hash)` avoids re-reading git history on repeat runs.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
