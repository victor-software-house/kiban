# workspace-index Specification

## Purpose

Defines the cached workspace index (`kiban-index`) storing dual-hashed fragments, a six-layer search slab, symbol and import tables, and changed-file scoping.

## Requirements

### Requirement: Config-free dual early-cutoff file index

`kiban-index` SHALL index each parsed file into a config-free `FileIndexEntry`.
Each entry SHALL hold `content_hash`, `stub_hash`, and `dup_hash` as 32-byte `BLAKE3` hashes.
Edits that keep `stub_hash` unchanged SHALL skip symbol, subtype, and graph refreshes.
Edits that keep `dup_hash` unchanged SHALL skip clone-pool updates.

#### Scenario: Function-body edit keeps `stub_hash`

- **WHEN** an edit changes code inside a function body without changing decls, signatures, imports, or subtypes.
- **THEN** `content_hash` and `dup_hash` change while `stub_hash` stays the same, and symbol tables are not rebuilt.

#### Scenario: Comment-only edit keeps `stub_hash` and `dup_hash`

- **WHEN** a file edit changes only comments or whitespace.
- **THEN** `content_hash` changes while both `stub_hash` and `dup_hash` stay the same, skipping symbol and clone updates.

### Requirement: Six-layer syntax search slab

Each `FileIndexEntry` SHALL store a compact six-layer search slab.
It SHALL store CamelCase humps and pairs, a hump-prefix Bloom filter, and hash-valley sparse n-grams.

It SHALL also store container humps, a 64-bit length bitset, and a 184-byte Ukkonen bigram bitset.
N-gram bounds SHALL default to `3` through `16` and SHALL be tunable in `.kiban/init.luau`.

#### Scenario: Non-matching file drops without reading source

- **WHEN** a symbol or literal query fails the hump Bloom filter, sparse n-gram set, or Ukkonen bigram bitset for a file.
- **THEN** the index skips that file in RAM without reading or parsing its source bytes.

#### Scenario: Typo query keeps near-match file

- **WHEN** a query differs from an indexed symbol by one swapped pair or one changed char.
- **THEN** the 184-byte Ukkonen q-gram bitset keeps the file as a candidate for exact ranking.

### Requirement: Live symbol and direct-subtype lookup tables

`kiban-index` SHALL keep hash-keyed inverted tables from symbol hashes to file IDs and from type hashes to direct-subtype or trait-impl file IDs.
Updates SHALL apply right away when a file's `stub_hash` changes.

#### Scenario: Symbol lookup narrows files in `O(1)`

- **WHEN** a caller queries the index for files that declare or impl a target symbol hash.
- **THEN** the index returns the exact matching file ID set without scanning unrelated files.

#### Scenario: Deleting a file removes old entries

- **WHEN** an indexed file is deleted or its decl is renamed.
- **THEN** the symbol and subtype tables drop the old file ID on the same update pass.

### Requirement: Full polyglot statement containers

`kiban-syntax` SHALL ship full default statement-container kind tables for all nine Tree-sitter grammars (`rust`, `typescript`/`tsx`, `go`, `swift`, `nix`, `bash`, `luau`, `toml`, `yaml`).
Repos SHALL extend or replace container kinds per language in `.kiban/init.luau`.

#### Scenario: Nix binding sets and Rust match blocks index as containers

- **WHEN** `kiban-index` reads Nix `binding_set` nodes and Rust `match_block` or `declaration_list` nodes.
- **THEN** the code treats each node as a statement container and emits its inner items.

#### Scenario: Custom container list in `.kiban/init.luau`

- **WHEN** a repo adds or drops a node kind under `index.statement_containers` for a language.
- **THEN** extraction uses the set container list instead of the built-in default.

### Requirement: Compact zero-alloc rule dispatch with diff oracle

`kiban-engine` SHALL enforce `size_of::<RuleEnum>() == 16` and skip rules via per-file `NodeKindsBitset`.
It SHALL dispatch concrete syntax tree (CST) visits through reusable thread-local `RULE_BUCKETS`.
In debug builds, a diff oracle SHALL assert that bucketed dispatch gives the exact same hits as brute-force walks.

#### Scenario: Missing node kinds skip rule runs

- **WHEN** a file's `NodeKindsBitset` has zero overlap with a rule's registered node kinds.
- **THEN** the engine skips that rule for the file without walking its CST nodes.

#### Scenario: Debug diff oracle checks dispatch parity

- **WHEN** the test suite runs with debug assertions across all fixture files.
- **THEN** bucketed dispatch and brute-force walks emit the exact same hits in the same order.

### Requirement: Cached overrides and tunable sanity circuit breakers

`kiban-engine` SHALL cache per-dir override lookups for `files` and `exclude_files` tables.
When a file with syntax errors exceeds `sanity.max_per_rule_per_file` (default `50`) or `sanity.max_total_per_file` (default `250`) hits, the engine SHALL stop that rule on that file.
It SHALL then emit one structured circuit-breaker notice.

#### Scenario: Runaway hits on broken syntax open the breaker

- **WHEN** a file with syntax errors makes more hits for one rule than `sanity.max_per_rule_per_file`.
- **THEN** the engine halts extra hits for that rule on that file and emits one circuit-breaker notice.

#### Scenario: Custom sanity caps in `.kiban/init.luau`

- **WHEN** a repo sets `sanity.max_per_rule_per_file` in `.kiban/init.luau` or via a CLI flag.
- **THEN** the breaker trips at the set count instead of the default `50`.
