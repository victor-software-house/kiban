# Proposal

## Motivation

Writers and coding agents often rewrite helpers that already exist in a repo.
Inside `kiban`, we found `parent_dir`, `is_test_path` vs `is_test_file_path`, and `atomic_write` vs `atomic_write_text`.
Checking the whole repo by hand before writing a new helper is too slow.

Current static rules run only after code is written.
Teams lack a compact token-capped map or a sub-30 ms pre-write gate that shows helpers, boundary crossings, and caller blast radius.
Slice S3 in [the roadmap][roadmap] fills this gap on top of `kiban-index` from [S1][s1-proposal].

## Changes

- Add crate `kiban-map` with zero-dep Compressed Sparse Row Personalized PageRank over `kiban-index` graphs.
- Add `kiban map` with tunable name weights, binary-search token caps (`--tokens`), `--file-context`, `--module-api`, and a Shared Utility Hotspots view.
- Add cross-case stem, signature, and Ukkonen fuzzy bigram checks to spot symbol clashes across modules and crates.
- Add `kiban preflight` as a sub-30 ms pre-write gate.
  It checks symbol and signature clashes, optional snippet clones with shared-copy hints, declared and observed boundary crossings, and caller blast radius.

## Capabilities

### New Capabilities

- `workspace-map-and-preflight`: Token-capped Compressed Sparse Row Personalized PageRank maps, Shared Utility Hotspots, cross-case symbol and signature clash checks, and sub-30 ms `kiban preflight` gates.

### Modified Capabilities

None.

## Impact

- Gives agents and writers a stable, token-capped repo map and a sub-30 ms pre-write check.
  This stops helper clones and unwanted boundary crossings before edits land.
- Spots cross-crate helper clashes during self-checks without adding heavy graph crates.
- Keeps every PageRank weight, token counter, clash cutoff, and boundary rule tunable in `.kiban/init.luau` and CLI flags.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[s1-proposal]: ../../kiban-index-zero-alloc-and-ignore-contract/proposal.md
