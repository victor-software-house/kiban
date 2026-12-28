# syntax-template-matcher Specification

## Purpose

Defines the structural template matcher (`kiban-stm`) with `$VAR`/`$$$ARGS` metavariables, n-gram prefiltering, pooled matchers, safe parenthesization, and pure `EditPlan` trees.

## Requirements

### Requirement: Concrete-syntax template matching with slots and Luau hooks

`kiban-stm` SHALL match Tree-sitter templates with `$VAR` single slots (enforcing equal subtrees on repeats), `$_` wildcards, and `$$$ARGS` list slots.
List slots SHALL obey tunable `min_occurs`, `max_occurs`, `greedy`, and `max_backtrack_steps`.
Templates SHALL support pure sandboxed Luau predicates and rewrite transforms, with all sigils and bounds tunable in `.kiban/init.luau`.

#### Scenario: Repeated single slot enforces equal subtrees

- **WHEN** a template matches `$X == $X` on `foo() == foo()` and `foo() == bar()`.
- **THEN** `kiban-stm` matches `foo() == foo()` and rejects `foo() == bar()`.

#### Scenario: List slot with sandboxed Luau check

- **WHEN** a template matches `call($$$ARGS)` with a Luau check requiring `#captures.ARGS >= 2`.
- **THEN** calls with two or more args match while zero-arg and one-arg calls do not match.

### Requirement: Index pre-filter and thread-local pooled matchers

`kiban-stm` SHALL pull required literal words and hash-valley sparse n-grams from each template.
It SHALL query `kiban-index`'s 6-layer slab to skip non-matching files before parsing or walking each concrete syntax tree (CST).
Compiled matchers and scratch binding tables SHALL live in per-thread pools for lock-free Rayon and LSP runs.

#### Scenario: File missing fixed literals skips CST walk

- **WHEN** a template needs literal `unwrap_or_else` and a file's `FileIndexEntry` slab lacks that sparse n-gram.
- **THEN** `kiban-stm` skips the file without parsing or walking its CST.

#### Scenario: Parallel runs yield stable results

- **WHEN** many Rayon threads run pooled matchers over a repo.
- **THEN** matched spans and captures match single-thread runs with zero shared-lock waits.

### Requirement: Safe re-parse auto-parens

When `auto_parenthesize` is on (default `true`, tunable per rule and language), `kiban-stm` SHALL re-parse the rendered rewrite with Tree-sitter.
It SHALL verify that each captured expr stays intact in its parent slot.
If rendering shifts operator precedence or grouping, `kiban-stm` SHALL wrap that capture in parens and verify the re-parse.

#### Scenario: Loose expr capture gets parens

- **WHEN** a rewrite turns `double($X)` into `$X * 2` on `double(a + b)`.
- **THEN** the re-parse check spots the precedence shift and outputs `(a + b) * 2`.

#### Scenario: Safe capture skips extra parens

- **WHEN** the same rewrite runs on `double(count)`.
- **THEN** the re-parse check confirms safe grouping and outputs `count * 2` with no extra parens.

### Requirement: Pure `EditPlan` across CLI and lazy LSP actions

`kiban-core` SHALL define an immutable, JSON-ready `EditPlan` abstract data type.
It SHALL store per-file `expected_content_hash`, sorted non-overlapping byte edits, unified diffs, summary, and confidence.
`kiban check --fix --dry-run` SHALL print `EditPlan` diffs without writing disk, and `kiban fix` SHALL abort writes on hash mismatch.
`kiban lsp` SHALL serve two-phase `textDocument/codeAction` and `codeAction/resolve` sorted by tightest span.

#### Scenario: Dry-run prints unified diff without writing files

- **WHEN** a user runs `kiban check --fix --dry-run` on a file that matches a rewrite rule.
- **THEN** `kiban` prints the `EditPlan` unified diff and leaves file bytes unchanged on disk.

#### Scenario: Lazy LSP action resolves on pick and checks hash

- **WHEN** an editor calls `textDocument/codeAction` and then `codeAction/resolve` on one picked action.
- **THEN** `kiban lsp` returns light stubs sorted by tightest span first, builds the `WorkspaceEdit` on resolve, and rejects stale edits if the buffer hash changed.
