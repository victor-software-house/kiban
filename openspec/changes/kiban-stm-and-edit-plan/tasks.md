# Tasks

## 1. Build `kiban-stm` Template Matcher

- [x] 1.1 Add `crates/stm` (`kiban-stm`) in [Cargo.toml][cargo-toml] and parse templates on each concrete syntax tree (CST) for `$VAR`, `$_`, and `$$$ARGS`.
  Support tunable sigils, `min_occurs`, `max_occurs`, `greedy`, and `max_backtrack_steps`.
  Verify unit tests cover repeated-slot equality, wildcards, list bounds, and backtrack caps across all nine grammars.
  - Evidence: Built [template.rs][template-rs] and [matcher.rs][matcher-rs].
    Unit tests live in [template-tests][template-tests] and [matcher-tests][matcher-tests].
- [x] 1.2 Extract required literal words and hash-valley sparse n-grams to query `kiban-index`'s 6-layer slab, and pool matchers per thread.
  Verify tests show non-matching files skip CST walks and Rayon runs match single-thread output.
  - Evidence: Added slab pre-filter in [template.rs][template-rs] and thread-local pool in [matcher.rs][matcher-rs].
    Tests check slab skips and Rayon runs.
- [x] 1.3 Wire pure sandboxed Luau `where_fn` checks and `transform` hooks into `kiban-luau` and `kiban-stm`.
  Verify sandbox tests enforce timeout limits and block disk or process I/O inside template hooks.
  - Evidence: Built pure Luau hooks in [matcher.rs][matcher-rs].
    Tests block `io.open` and stop infinite loops.

## 2. Safe Re-Parse Auto-Parens

- [x] 2.1 Build Tree-sitter re-parse checks and automatic capture parens during rewrite rendering with per-rule and per-language toggles.
  Verify prop tests on binary, unary, member, and call exprs across Rust, TypeScript, Go, Swift, Nix, and Luau.
  Confirm zero precedence bugs and zero extra parens.
  - Evidence: Built re-parse auto-parens in [rewrite.rs][rewrite-rs].
    Multi-language tests live in [rewrite-tests][rewrite-tests].

## 3. Pure `EditPlan` and CLI/LSP Wiring

- [x] 3.1 Build immutable JSON-ready `EditPlan` and `FileEditPlan` as an abstract data type in `crates/core`.
  Add sorted non-overlapping byte-edit checks, unified diffs, and `BLAKE3` `expected_content_hash` conflict checks.
  Verify unit tests reject overlapping edits and abort writes when disk bytes change first.
  - Evidence: Added [edit-plan-rs][edit-plan-rs] and [edit-plan-tests][edit-plan-tests].
    Unit tests check overlaps and stale hash aborts.
- [x] 3.2 Wire `EditPlan` into [fix.rs][fix-rs] (`kiban check --fix --dry-run` and `kiban fix`) and [session.rs][session-rs] / [convert.rs][convert-rs] (lazy `textDocument/codeAction` and `codeAction/resolve` sorted by tightest span).
  Verify CLI dry-run, hash-mismatch, and multi-action LSP tests in [lsp_and_ide.rs][lsp-and-ide-rs] pass.
  - Evidence: Wired dry-run diffs in [fix.rs][fix-rs] and lazy `codeAction/resolve` in [session.rs][session-rs].
    End-to-end tests live in [stm-it][stm-it].

## 4. Bundle Contract and Checks

- [x] 4.1 Expose all `stm` and `EditPlan` knobs in `.kiban/init.luau` and CLI flags.
  Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items in `kiban-stm` and `kiban-core`, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.
  - Evidence: Added `kiban search`, `kiban rewrite`, `--dry-run`, and [s4-changeset][s4-changeset].
    All workspace lint, test, doc, and size gates pass.

[agents-md]: ../../../AGENTS.md
[cargo-toml]: ../../../Cargo.toml
[convert-rs]: ../../../crates/cli/src/lsp/convert.rs
[edit-plan-rs]: ../../../crates/core/src/plan/edit_plan.rs
[edit-plan-tests]: ../../../crates/core/src/plan/edit_plan/tests.rs
[fix-rs]: ../../../crates/engine/src/engine/fix.rs
[lsp-and-ide-rs]: ../../../crates/cli/tests/it/lsp_and_ide.rs
[matcher-rs]: ../../../crates/stm/src/matcher.rs
[matcher-tests]: ../../../crates/stm/src/matcher/tests.rs
[rewrite-rs]: ../../../crates/stm/src/rewrite.rs
[rewrite-tests]: ../../../crates/stm/src/rewrite/tests.rs
[s4-changeset]: ../../../.changeset/s4-stm-and-edit-plan.md
[session-rs]: ../../../crates/cli/src/lsp/session.rs
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
[stm-it]: ../../../crates/cli/tests/it/stm_and_edit_plan.rs
[template-rs]: ../../../crates/stm/src/template.rs
[template-tests]: ../../../crates/stm/src/template/tests.rs
