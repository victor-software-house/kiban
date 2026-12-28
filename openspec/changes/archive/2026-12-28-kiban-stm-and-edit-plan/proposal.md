# Proposal

## Motivation

`kiban` now writes pattern checks as hand-coded Rust concrete syntax tree (CST) walks or old external rules.
It lacks a built-in polyglot template matcher for custom repo rules and code rewrites.

Autofixes also write straight to disk with no shared immutable edit plan.
That blocks clean `--fix --dry-run` diffs, conflict checks, and lazy two-phase LSP `CodeAction` replies.
Slice S4 in [the roadmap][roadmap] adds `kiban-stm` and the pure `EditPlan` abstract data type on top of `kiban-index` from [S1][s1-proposal].

## Changes

- Add crate `kiban-stm` for Tree-sitter template matching with `$VAR` single slots, `$$$ARGS` list slots, tunable bounds, and sandboxed Luau hooks.
- Pre-filter files with required literal words and hash-valley sparse n-grams against `kiban-index`'s 6-layer slab so misses skip parsing and CST walks.
- Pool built matchers per thread for lock-free Rayon and LSP runs.
- Add re-parse auto-parens so rendered rewrites keep operator precedence safe.
- Add the pure `EditPlan` abstract data type in `kiban-core` (`file_path`, `expected_content_hash`, sorted non-overlapping byte edits, unified diff, summary, confidence).
- Wire `EditPlan` into `kiban check --fix --dry-run`, `kiban fix`, and lazy two-phase LSP 3.17 `CodeAction` replies.

## Capabilities

### New Capabilities

- `syntax-template-matcher`: Concrete-syntax `$VAR` and `$$$ARGS` template matching, index pre-filters, pooled matchers, safe auto-parens, and the pure `EditPlan` abstract data type.

### Modified Capabilities

None.

## Impact

- Lets repos write search and rewrite rules right in `.kiban/init.luau` across all nine Tree-sitter grammars with no extra binaries.
- Gives CLI dry-run diffs, autofix writes, LSP code actions, and later refactors (S6) one safe, conflict-checked edit model.
- Keeps all slot limits, backtrack caps, auto-paren toggles, and confidence floors tunable in `.kiban/init.luau` and CLI flags.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[s1-proposal]: ../../kiban-index-zero-alloc-and-ignore-contract/proposal.md
