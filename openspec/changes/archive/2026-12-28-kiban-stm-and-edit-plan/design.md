# Design: Syntax Template Matcher and Pure EditPlan

## Context

Template search-and-rewrite rules let repos check idioms and move APIs without writing Rust AST visitors.
To fit `kiban`'s binary cap ([S0][s0-proposal]) and two-phase Luau sandbox ([AGENTS.md][agents-md]), matching reuses the nine Tree-sitter grammars and filters files through `kiban-index` ([S1][s1-proposal]).

Pure edit plans run the same way on CLI and LSP.
This design sets out slice S4 from [the roadmap][roadmap]: `kiban-stm` and `kiban-core::EditPlan`.

## 1. Syntax Template Matcher (`kiban-stm`)

Add crate `crates/stm` (`kiban-stm`, target size delta `<= 16 KB` gzip-9).

### 1.1 Metavariables and Capture Grammar

Parse each template with the target Tree-sitter grammar after swapping slot sigils for valid dummy names in that language:

- **Single slot (`$VAR`):** matches one concrete syntax tree (CST) node (expr, statement, name, type, or pattern).
  When the same `$VAR` appears twice, both nodes must match structurally.
- **Wildcard (`$_`):** matches any single node without saving a binding or checking equality.
- **List slot (`$$$ARGS`):** matches a run of sibling nodes in arg lists, blocks, param lists, or arrays.
  Bounds use tunable `min_occurs`, `max_occurs`, `greedy` (default `true`), and `max_backtrack_steps` (default `256`).
- **Tunable sigils:** default prefixes (`$` and `$$$`) can change per language in `.kiban/init.luau`.
  That avoids clashes in shells or templates where `$` is native (such as `$_KIBAN_VAR` or `@VAR` in Bash).

### 1.2 Required Pre-Filter via `kiban-index`

Compile each template into required literal tokens and monotonic-stack hash-valley sparse n-grams from its non-slot leaves:

- Before parsing or walking a file, test its `FileIndexEntry` 6-layer slab in `kiban-index` against those required literals.
- Files missing any required literal or sparse n-gram skip template runs in `O(1)` with no disk read.
- Templates with zero fixed literals fall back to `NodeKindsBitset` root-kind filters from `kiban-index`.

### 1.3 Thread-Local Pooled Matchers and Luau Hooks

- **Pooled matchers:** keep compiled template states and scratch binding tables in Rayon thread-local pools.
  Parallel `kiban check` scans and concurrent `kiban lsp` calls run lock-free with low heap churn.
- **Sandboxed Luau hooks:** rules in `.kiban/init.luau` may attach pure Luau `where_fn(captures)` checks and `transform(captures)` rewrite hooks.
  Both run inside `kiban-luau`'s Phase-1 pure sandbox with a bounded CPU budget and zero disk or process I/O.

### 1.4 Safe Re-Parse Auto-Parens

Plain text swaps can break operator precedence when a loose expr (`a + b`) lands in a tight slot (`$X * 2` becoming `a + b * 2`).
When `auto_parenthesize` is on (default `true`, tunable per rule or language):

1. Substitute each captured span into the rewrite template and parse the snippet in a small wrapper with Tree-sitter.
2. Check that each swapped expr still parses as one whole subtree in the right child slot of its parent.
3. If the re-parse splits or shifts the capture across ops, wrap it in parens `( ... )` and re-parse once to verify.
4. If the rewrite still fails to parse cleanly, lower edit confidence or drop the unsafe fix while keeping the finding.

## 2. Pure `EditPlan` Abstract Data Type (`kiban-core`)

Define an immutable, JSON-ready `EditPlan` abstract data type in `crates/core`.
It is shared by `kiban-stm`, later refactors (S6), `kiban-engine`, and `kiban-cli`:

```rust
pub struct EditPlan {
    pub id: String,
    pub summary: String,
    pub confidence: f32,
    pub files: Vec<FileEditPlan>,
}

pub struct FileEditPlan {
    pub file_path: PathBuf,
    pub expected_content_hash: [u8; 32],
    pub edits: Vec<ByteEdit>,
    pub unified_diff: String,
}
```

### 2.1 Rules and Run Surfaces

- **Sorted non-overlapping byte edits:** `FileEditPlan::new` checks that all `ByteEdit { start, end, replacement }` spans are sorted, in bounds, and disjoint.
  Any overlap fails cleanly.
- **Hash check before write:** applying an `EditPlan` compares each file's current `BLAKE3` `content_hash` with `expected_content_hash` before calling the shared atomic writer from [S0][s0-proposal].
  Concurrent edits abort the write cleanly.
- **CLI `--fix --dry-run`:** prints each `EditPlan`'s `unified_diff` (or JSON plan under `--format json`) without touching disk.
- **Lazy two-phase LSP 3.17 `CodeAction`:**
  - `textDocument/codeAction` sends light action stubs (title, kind, hit ref, opaque token) sorted by tightest span.
  - `codeAction/resolve` builds the full `EditPlan` into an LSP `WorkspaceEdit` only when the user picks that action.

## 3. Settings (Zero Hardcoded Rules)

Every matcher bound, sigil, sandbox limit, auto-paren toggle, and plan filter has safe defaults and overrides in `.kiban/init.luau` and CLI flags:

| Setting | Default | Override |
| --- | --- | --- |
| `stm.single_sigil` / `stm.variadic_sigil` | `"$"` / `"$$$"` (per-lang override) | `.kiban/init.luau` |
| `stm.max_backtrack_steps` / `stm.default_greedy` | `256` / `true` | `.kiban/init.luau` |
| `stm.auto_parenthesize` | `true` | `.kiban/init.luau`, per-rule config |
| `stm.luau_predicate_timeout_ms` | `10` | `.kiban/init.luau` |
| `fix.min_confidence` / `fix.dry_run` | `0.85` / `false` | `.kiban/init.luau`, `--min-confidence`, `--dry-run` |

## Risks and Fixes

- **Sigil clash with native syntax (Bash `$VAR`, Rust macros `$x`):** Support language-specific placeholder escaping when parsing templates plus per-lang sigil overrides in `.kiban/init.luau`.
- **List-slot backtrack blowup on huge lists:** Enforce tunable `max_backtrack_steps` per match and emit a clear budget-exceeded notice instead of hanging.
- **Stale LSP `codeAction/resolve` after fast edits:** Store `expected_content_hash` in the resolve payload and return a clean no-op if the buffer changed first.

[agents-md]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[s0-proposal]: ../../binary-size-slimming-and-dogfood-cleanup/proposal.md
[s1-proposal]: ../../kiban-index-zero-alloc-and-ignore-contract/proposal.md
