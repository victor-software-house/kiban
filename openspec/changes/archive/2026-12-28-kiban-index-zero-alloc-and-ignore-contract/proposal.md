# Proposal

## Motivation

`kiban` now parses files fresh on each run and has no shared cross-file index.
It walks each concrete syntax tree (CST) without kind-indexed buckets and misses key statement containers across its nine grammars.

Ignore and mute rules also split across ad-hoc lists.
There is no single ordered `ignore` list, auto-skip for generated files, reason check, or unused-mute check.
Slices S2 through S9 in [the roadmap][roadmap] need a fast workspace index, a zero-alloc rule core, and one strict ignore contract.

## Changes

- Add crate `kiban-index` with config-free `FileIndexEntry` records and `BLAKE3` hashes (`content_hash`, `stub_hash`, `dup_hash`).
- Pack a 6-layer search slab plus fast hash-keyed symbol-to-file and direct-subtype tables into `kiban-index`.
- Fill out statement container tables for all nine Tree-sitter grammars in `kiban-syntax`.
- Upgrade `kiban-engine` with a 16-byte `RuleEnum`, file-level `NodeKindsBitset` skips, and thread-local `RULE_BUCKETS`.
- Add a debug diff oracle, cached per-dir rule lookups, and tunable per-rule sanity breakers.
- Ship one gitignore-ordered `ignore` list with optional `reason` and `task` fields, plus tunable generated and minified skips.
- Add interval-tree mute tags across comment styles with safe autofix cleanup, per-rule `allow` lists, and `(file, rule, count)` ratchets.

## Capabilities

### New Capabilities

- `workspace-index`: Config-free dual-cutoff file index, 6-layer search slab, symbol and subtype tables, full containers, and zero-alloc rule dispatch.
- `ignore-and-suppression`: Ordered ignore list, tunable generated and minified skips, interval-tree mute tags, audit rules, per-rule allow lists, and count ratchets.

### Modified Capabilities

None.

## Impact

- Gives clone checks (S2), workspace maps and preflight (S3), template checks (S4), and arch checks (S5) one shared index.
- Cuts per-file CST walk cost and proves dispatch match via a debug diff oracle.
- Stops stale ignores and unreasoned mute tags.
  Every limit and audit level stays tunable in [.kiban/init.luau][init-luau] and CLI flags.

[init-luau]: ../../../../.kiban/init.luau
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
