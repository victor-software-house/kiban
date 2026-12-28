# Design: Workspace Index, Zero-Alloc Engine, and Unified Ignore Contract

## Context

`kiban` `v0.0.2` parses each source file into a Tree-sitter concrete syntax tree (CST) in [engine.rs][engine-rs].
It does not save cross-file symbol tables, search slabs, or cutoff hashes.
Rule dispatch walks CST nodes with no kind buckets, and [profile.rs][profile-rs] misses key statement containers across built-in grammars.

Mute handling also lacks one ordered `ignore` list, generated and minified file checks, and interval-tree mute checks.
This design sets out slice S1 from [the roadmap][roadmap]: the `kiban-index` crate, the zero-alloc rule core, and one ignore and mute contract.

## 1. `kiban-index` Crate

Add a new crate `crates/index` (`kiban-index`) with no heavy deps.
It reuses `blake3`, `tree-sitter`, `kiban-core`, and `kiban-syntax`.

### 1.1 Config-Free `FileIndexEntry` and Dual Early Cutoff

Each indexed file makes one config-free `FileIndexEntry`.
It caches on disk by path and `content_hash`, and stays in RAM during `kiban lsp` runs:

- `content_hash` (32-byte `BLAKE3`): hash of raw source bytes.
  Unchanged bytes skip parsing.
- `stub_hash` (32-byte `BLAKE3`): hash of exported and internal names, signatures, imports, direct subtypes or trait impls, resource footprints, and boundary tags.
  Body-only edits that keep `stub_hash` the same skip refreshes of symbol tables, import graphs, PageRank maps, reach graphs, and boundary checks.
- `dup_hash` (32-byte `BLAKE3`): hash of non-trivia token and AST piece streams (no comments or whitespace).
  Format or comment edits that keep `dup_hash` the same skip clone-pool updates.

`FileIndexEntry` depends only on file syntax and not on `.kiban/init.luau` rule levels.
Switching check profiles or flags reuses the exact same cached entries.

### 1.2 Six-Layer Syntax Search Slab

Pack a compact binary search slab into each `FileIndexEntry`.
It filters candidate files in sub-millisecond time for symbol search, name-clash checks, and template pre-filters:

1. **CamelCase hump initials and pairs:** pulled from decl names for exact sub-match checks.
2. **Hump-prefix Bloom filter:** fixed-width bitset for fast prefix pruning on lowercase multi-hump queries.
3. **Hash-valley sparse n-grams:** monotonic-stack variable-length n-grams (tunable `min_ngram_len = 3`, `max_query_ngram_len = 16`) picked at local hash valleys.
   They beat fixed trigrams and also power template pre-filters in S4.
4. **Container hump set:** enclosing module, struct, class, or namespace hump initials.
5. **64-bit name-length bitset:** bit `k` marks a declared name of length `k` (capped at `63+`).
6. **184-byte Ukkonen q-gram fuzzy bigram bitset (`[u64; 23]`):** drops non-matching files in `O(1)` without disk reads while keeping typo hits.

### 1.3 Fast Symbol and Direct-Subtype Tables

Keep compact 64-bit hash-keyed tables mapping symbol hashes to file IDs and type hashes to direct-subtype or trait-impl file IDs.
Updates run right away when a file's `stub_hash` changes.
That avoids polling lag and narrows cross-file lookups in `O(1)` time.

### 1.4 Full Statement Containers Across Nine Grammars

Fill out statement-container kind tables in [lang.rs][lang-rs] and [profile.rs][profile-rs] for all nine grammars:

- **Nix:** add `binding_set` beside `let_expression` and `attrset_expression`.
- **Rust:** add `match_block`, `declaration_list`, `source_file`, `block`, and `token_tree` arms.
- **TypeScript and TSX:** add `statement_block`, `switch_body`, `program`, `module_body`, and `class_body`.
- **Go:** add `block`, `expression_case`, `default_case`, `communication_case`, and `source_file`.
- **Swift:** add `statements`, `code_block`, `switch_entry`, and `source_file`.
- **Bash and Luau:** add `compound_statement`, `do_group`, `case_item`, `block`, and `chunk`.
- **TOML and YAML:** expose table and mapping block containers for rule dispatch.

All container maps ship as defaults and can be changed per language in `.kiban/init.luau`.

## 2. Zero-Alloc Rule Core (`kiban-engine`)

Upgrade rule runs in [rules.rs][rules-rs] and [engine.rs][engine-rs] for L1 cache speed and steady latency:

- **16-byte `RuleEnum` rule:** enforce `assert_eq!(size_of::<RuleEnum>(), 16)` in tests by boxing large rule structs.
- **File-level `NodeKindsBitset` skip:** each rule lists the Tree-sitter node kinds it reads.
  Files whose indexed `NodeKindsBitset` has no overlap skip the rule in `O(1)`.
- **Thread-local `RULE_BUCKETS`:** keep `Box<[Vec<usize>; KIND_MAX + 1]>` in a Rayon thread-local buffer.
  Clear vectors per file without freeing space so CST walks run in one alloc-free pass.
- **Compile-time timing (`const TIMINGS: bool`):** zero-cost timing path for benchmarks and `--timings` with no branch cost on hot paths.
- **Debug diff oracle:** under `#[cfg(debug_assertions)]`, tests check that bucketed, bitset-skipped runs match brute-force walks byte for byte on every fixture.
- **Cached dir overrides:** resolve `files` and `exclude_files` tables with a per-dir `dir -> ConfigId` cache instead of testing every glob on each file.
- **Sanity circuit breakers:** count hits per rule per file.
  When a file with syntax errors crosses `sanity.max_per_rule_per_file` (default `50`) or `sanity.max_total_per_file` (default `250`), stop more hits for that rule on that file and emit one notice.

## 3. Unified Ignore and Mute Contract

Replace ad-hoc skip lists with one strict policy shared across `kiban check`, `kiban fix`, and `kiban lsp`.

### 3.1 Ordered `ignore` List and Audit Gates

- Support one ordered `ignore` list in `.kiban/init.luau` with gitignore rules and `!` negation.
  Reject old `exclude` keys with a clear migration error.
- Accept plain glob strings or tables: `{ paths = { ... }, reason = "...", task = "...", on_unused = "ignore" | "warn" | "error" }`.
- Enforce global audit gates (`on_unused_ignore`, `on_missing_reason`, `on_unused_disable`, each set to `"ignore" | "warn" | "error"`).
  Per-entry `on_unused` beats the global gate so shared template globs do not hide dead local globs.

### 3.2 Tunable Generated and Minified File Auto-Skip

Skip generated and minified files by default unless `--generated` or `generated = true` is set.
Default checks (all tunable or replaceable in `.kiban/init.luau`):

- Header markers in the first `N` bytes (default `4096`): `@generated`, `// Code generated ... DO NOT EDIT.`, `# Generated by`.
- Path and ext patterns: lockfiles (`Cargo.lock`, `package-lock.json`, `pnpm-lock.yaml`, `bun.lock`, `yarn.lock`, `flake.lock`), `*.pb.go`, `*.map`, `*.min.*`.
- Minified text check over the first window (default `4096` bytes): fires when `size >= 150`, max line length `>= 120`, and whitespace ratio `<= 0.2`.

### 3.3 Interval-Tree Polyglot Inline Mute Tags

Upgrade [ignore.rs][ignore-rs] to parse inline mute tags in `//`, `/* */`, `#`, and `--` comments:

- `kiban-disable-next-line <rule[, ...]> -- <reason>` matches hits starting on the next statement or line.
- `kiban-disable <rule[, ...]>` paired with `kiban-enable <rule[, ...]>` matches overlapping spans via a sorted interval tree.
- Optional `task=<ID>` token in tag metadata links to a work queue item.
- Require exact rule-ID match (no prefix match) and flag missing reasons when `on_missing_reason` is active.
- Report unused tags via `on_unused_disable`.
  Autofix deletion inserts one space whenever removing an inline block comment would glue two source tokens together.
- Keep native `kiban` tags apart from foreign tool tags so autofix never deletes another tool's comments.

### 3.4 Per-Rule `allow` Lists and Mute Ratchets

- Every rule supports an `allow` list (symbols, names, paths, or regex patterns) for fine-grained passes without ignoring whole files.
- Support an optional count ratchet in `.kiban/suppressions.toml` keyed by `(file, rule, count)`:
  - `--suppress-all` saves current counts for step-by-step rollout.
  - `--prune-suppressions` lowers counts when hits drop and drops zero rows.
  - Plain `kiban check` fails when hits go above the saved count or when stale rows sit above current hits in strict mode.

## 4. Settings (Zero Hardcoded Rules)

Every default limit, prefix, check, and audit level ships in Rust defaults and can be changed in `.kiban/init.luau` or CLI flags:

| Setting | Default | Override |
| --- | --- | --- |
| `index.min_ngram_len` / `index.max_query_ngram_len` | `3` / `16` | `.kiban/init.luau` |
| `index.statement_containers[lang]` | Nine-grammar defaults | `.kiban/init.luau` |
| `sanity.max_per_rule_per_file` / `max_total_per_file` | `50` / `250` | `.kiban/init.luau`, CLI flags |
| `ignore` / `on_unused_ignore` / `on_missing_reason` | `[]` / `"warn"` / `"warn"` | `.kiban/init.luau`, CLI flags |
| `disable.prefix` / `on_unused_disable` | `"kiban-disable"` / `"warn"` | `.kiban/init.luau`, CLI flags |
| `generated.markers` / `generated.patterns` / `generated.minified` | Built-in defaults | `.kiban/init.luau`, `--generated` |
| `suppressions.path` / `suppressions.strict` | `.kiban/suppressions.toml` / `true` | `.kiban/init.luau`, CLI flags |

## Risks and Fixes

- **Binary size growth:** `kiban-index` targets `<= 22 KB` gzip-9 by skipping extra index crates and using fixed stack arrays and varint bytes.
- **Bucketed dispatch drift:** A missing node kind in `NodeKindsBitset` could quietly drop hits.
  The `#[cfg(debug_assertions)]` diff oracle catches any drift right away in CI tests.
- **Token-glue autofix bug:** Deleting `foo/* kiban-disable ... */bar` with no space makes broken syntax `foobar`.
  Edge char checks test left and right chars and insert one ASCII space when both sides are name or op chars.

[engine-rs]: ../../../../crates/engine/src/engine.rs
[ignore-rs]: ../../../../crates/syntax/src/ignore.rs
[lang-rs]: ../../../../crates/syntax/src/lang.rs
[profile-rs]: ../../../../crates/duplicates/src/profile.rs
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[rules-rs]: ../../../../crates/engine/src/rules.rs
