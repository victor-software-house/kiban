---
status: accepted
date: "2026-12-23"
---

# Whole-codebase validation roadmap and scope bounds

## Context

`kiban` `v0.0.2` checks single-file syntax rules and file or dir size caps.
It also checks exact or flat-renamed Type-1/Type-2 runs up to 12 lines.
Teams still miss helper copies across crates, near-miss Type-3 clones, layer breaks, cycles, and dead code.

The release binary is `3.51 MB` gzip-9 in [Cargo.toml][cargo-toml].
That is over the `3.5 MB` size cap.
We need a clear phased plan that adds repo-wide checks and keeps one small, fast binary.

## Core Rules

1. **No hardcoded rules:** every cap, rule, space, and score ships a sane default.
   Users can tune every knob in `.kiban/init.luau` or with CLI flags.
2. **Clean domain crates:** add focused workspace crates (`kiban-index`, `kiban-stm`, `kiban-arch`, `kiban-map`, `kiban-lsp-client`) as needed.
   Keep heavy crates (`tokio`, `reqwest`, `rustls`, `wasmtime`, `petgraph`, `tantivy`, `rusqlite`) out of the build.
3. **Hidden `.kiban/` config and strict ignores:** keep config and baselines under `.kiban/`.
   Use one gitignore-style `ignore` list with a `reason` or `task`, auto-skip generated files, and fail on dead ignores.
4. **Fast core plus Language Server Protocol (LSP) bridge:** Tree-sitter runs offline checks fast.
   `kiban-lsp-client` joins warm sockets or spawns local stdio servers on hits for types and refs.
5. **Clear trust scope:** manual CLI runs never ask for trust.
   Trust runs only inside `kiban lsp` via `kiban trust` when an editor opens an untrusted repo.
6. **Honest results:** reports split proven hits (cycles, clones, bad imports) from partial dead-code scans.
   Strict CI can pass `--require-evidence` to fail on partial scans.

## Delivery Plan

Each slice below ships a working drop.
All specs live under `openspec/changes/`:

1. **S0:** [`binary-size-slimming-and-dogfood-cleanup`][s0] trims deps, merges helper copies, and adds a CI size gate.
2. **S1:** [`kiban-index-zero-alloc-and-ignore-contract`][s1] adds `kiban-index` with dual hashes, a 6-layer search slab, and symbol maps.
   It moves `kiban-engine` to 16-byte `RuleEnum` dispatch with a debug oracle and adds the `ignore` and disable rules.
3. **S2:** [`spst-three-tier-clones-baselines-and-lsp`][s2] adds the 3-tier clone engine and shape baselines with Dice tiebreaks.
   It also adds `--baseline-from-ref` and live cross-file LSP checks.
4. **S3:** [`kiban-map-preflight-and-collisions`][s3] adds `kiban-map` with PageRank maps, shared helper hotspots, and name clash checks.
   It adds sub-30 ms `kiban preflight` with blast-radius notes.
5. **S4:** [`kiban-stm-and-edit-plan`][s4] adds `kiban-stm` (`$VAR`/`$$$ARGS` templates, ngram filters, pooled matchers, safe parens) and pure `EditPlan` trees.
6. **S5:** [`kiban-arch-boundaries-dsm-and-containment`][s5] adds `kiban-arch` with layer rules, observed bounds, cycle checks, and cycle-breaker picks.
   It adds Cargo feature cycle checks, a source matrix, copy-containment rules, diff guards, and `#L` anchor checks.
7. **S6:** [`anti-unification-mcp-and-rule-authoring`][s6] adds cross-file clone extract plans with an 8-bit dataflow table and size-gain checks.
   It adds the 7-tool symbolic MCP server and the `kiban ast`, `kiban test-rule`, and `kiban luau-api` loop.
8. **S7:** [`intent-drift-outliers-and-reachability`][s7] adds outlier-first call-site groups, resource groups, axis checks, and sibling drift rules.
   It also adds dual graph reachability and shrinkage health scores.
9. **S8:** [`kiban-lsp-client-semantic-bridge`][s8] adds `kiban-lsp-client` with auto-detect, warm socket join, `!id`/`...` overrides, feature masks, and hit-only lookups.
10. **S9:** [`template-parity-cutover-and-error-promotion`][s9] finishes rule parity and sets heuristic packs to `error` in shared templates.

## Deferred Follow-Ups

These slices are specced up front and queued after S0-S9:

- **F1:** [`nested-kibanignore-walking`][f1] adds nested `.kibanignore` files with deepest-wins rules.
- **F2:** [`cross-file-extract-to-file`][f2] moves top-level items across files with exact import splits and header copy.
- **F3:** [`style-preserving-organize-imports`][f3] groups and sorts imports with cycle checks and style match.
- **F4:** [`scip-and-compiler-artifact-ingestion`][f4] reads offline Source Code Intelligence Protocol (SCIP) files and compiler JSON logs.
- **F5:** [`dynamic-tree-sitter-grammars`][f5] loads user grammars outside the nine built-in ones.
- **F6:** [`live-task-queue-suppression-hook`][f6] checks that each `task` ID in an ignore points to an open task.
- **F7:** [`git-co-change-and-migration-guard`][f7] flags missing git co-change files and half-done helper moves.

## Non-Goals

`kiban` leaves out these areas to guard binary size, speed, and scope:

1. **Full compiler frontends:** type inference, borrow checks, trait solving, and macro expansion stay with compilers and native LSP servers.
2. **Whole-program taint solvers:** deep taint engines stay with dedicated security scanners.
3. **Cross-package inliners:** effect graphs and constant solvers need compiler mid-end graphs.
4. **License graphs:** crate license and advisory audits stay with `cargo-deny` and peer tools.
5. **UIs and session routers:** `kiban` prints text, JSON, reports, and edit plans, not GUI canvases.

## Consequences

- Each slice from S0 to S9 ships working value and keeps the binary under `3.5 MB`.
- One file tracks slice order, follow-ups, and non-goals.

[cargo-toml]: ../../Cargo.toml
[s0]: ../changes/archive/2026-12-28-binary-size-slimming-and-dogfood-cleanup/proposal.md
[s1]: ../changes/archive/2026-12-28-kiban-index-zero-alloc-and-ignore-contract/proposal.md
[s2]: ../changes/archive/2026-12-28-spst-three-tier-clones-baselines-and-lsp/proposal.md
[s3]: ../changes/archive/2026-12-28-kiban-map-preflight-and-collisions/proposal.md
[s4]: ../changes/archive/2026-12-28-kiban-stm-and-edit-plan/proposal.md
[s5]: ../changes/archive/2026-12-28-kiban-arch-boundaries-dsm-and-containment/proposal.md
[s6]: ../changes/archive/2026-12-28-anti-unification-mcp-and-rule-authoring/proposal.md
[s7]: ../changes/archive/2026-12-28-intent-drift-outliers-and-reachability/proposal.md
[s8]: ../changes/archive/2026-12-28-kiban-lsp-client-semantic-bridge/proposal.md
[s9]: ../changes/archive/2026-12-28-template-parity-cutover-and-error-promotion/proposal.md
[f1]: ../changes/archive/2026-12-28-nested-kibanignore-walking/proposal.md
[f2]: ../changes/archive/2026-12-28-cross-file-extract-to-file/proposal.md
[f3]: ../changes/archive/2026-12-28-style-preserving-organize-imports/proposal.md
[f4]: ../changes/archive/2026-12-28-scip-and-compiler-artifact-ingestion/proposal.md
[f5]: ../changes/archive/2026-12-28-dynamic-tree-sitter-grammars/proposal.md
[f6]: ../changes/archive/2026-12-28-live-task-queue-suppression-hook/proposal.md
[f7]: ../changes/archive/2026-12-28-git-co-change-and-migration-guard/proposal.md
