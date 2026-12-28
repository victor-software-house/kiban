# Design: Three-Tier Clone Engine, Resilient Baselines, and Cross-File LSP

## Context

`kiban-duplicates` now puts all names in one flat rename table and skips containers with `>= 256` statements.
It caps sliding windows at `12` statements with `O(N * 12)` rehashing and drops all Type-3 gapped or reordered clones.

[index.rs][index-rs] keys `.kiban/baseline.toml` by exact 64-bit hashes that break on small edits.
[engine.rs][engine-rs] turns off clone checks for `FileScope::Changed` and cross-file LSP buffers.
This design sets out slice S2 from [the roadmap][roadmap], built on `kiban-index` from [S1][s1-proposal].

## 1. Three-Tier Clone Engine (`kiban-duplicates`)

### 1.1 Five-Space Normalization, Algebraic Rules, and Noise Guards

Turn each Tree-sitter concrete syntax tree (CST) into a Scope-Partitioned Parameterized Syntax Tree (SPST) before hashing:

- **Five lexical spaces (all tunable in `.kiban/init.luau`):**
  - `Value`: locals and params renamed via `O(N)` Baker renaming closed on the lowest common ancestor so each subtree keeps a self-contained bijection.
  - `Member`: field and prop accesses kept apart from locals.
  - `Label`: loop, jump, and arg labels.
  - `Type`: type names and generic args.
  - `SelfName`: self-calls to the enclosing function or type normed so renamed self-recursive twins match.
- **Keep callees and ops:** keep function callees and ops by default so `foo(x)` and `bar(x)` never clash.
  Offer opt-in structural-skeleton mode per language or rule.
- **Algebraic norm rules:** sort sides of tunable commutative ops (`+`, `*`, `==`, `!=`, `&`, `|`, `^`, `&&`, `||`) by subtree hash, and flip mirrored ops (`<` to `>`, `<=` to `>=`).
- **Language noise guards (tunable defaults):**
  - Give zero token weight to punctuation and delimiter leaves.
  - Turn off sibling statement windows directly inside class, struct, or trait member lists.
  - For Swift: skip stored and protocol props without bodies or defaults, and exclude `.swiftinterface` files.
    Zero-weight closure headers and string-interp markers, and split dual-label params (external label stays selector; internal name maps to `Value`).
  - For Rust, Go, TypeScript, and Python-like setups: allow tunable skips for constructors, docstrings, and test fixtures.

### 1.2 Three Tiers and Shared-Copy Ranking

1. **Tier 1 (Exact and Renamed Contiguous, `O(N)`):**
   - Build prefix-sum token-weight arrays across each statement block, dropping `MAX_WINDOW_STMTS = 12` and `MAX_CONTAINER_STMTS = 256`.
   - Use full 64-bit or 128-bit hashes with no 32-bit trim and no 200-hit abort.
   - Check exact variable bijections across matched subtrees.
2. **Tier 2 (Gapped Type-3 Sibling Chains):**
   - Link nearby Tier-1 hits in the same block across bounded gaps (`max_gap_stmts`, `max_gap_lines`, `min_gap_similarity`) while checking cross-gap bijection parity.
3. **Tier 3 (Near-Miss and Reordered Type-3 Units):**
   - Model functions and blocks as weighted multisets of renamed subtree hashes.
   - Index tokens rarest-first and prune with positional upper bounds (`ct <= sim + min(rem_q, rem_c)`) to drop non-matches in `O(1)`.
   - Run tri-state triage (`clone`, `non-clone`, `uncertain`): report clear clones, drop clear misses, and run AST feature checks only on the `uncertain` band.
   - Drop caller-callee AST pairs and skip units already matched by Tier 1 or Tier 2.
   - Filter boilerplate with tunable trimmed z-score and repeat ratio (`rnr_min`) limits.
   - Group clone clusters using union-find maximum spanning tree (MST) edges.
4. **Shared-Copy Hint:**
   - Rank copies in each clone group using tunable weights for exported status, shared or core module home, and caller fan-in from `kiban-index`.
   - Attach the best shared copy to each clone hit so teams know which helper to reuse.

## 2. Three-Tier Baselines and `--baseline-from-ref`

### 2.1 Shrink-Only `.kiban/baseline.toml` Matching

Match new hits against `.kiban/baseline.toml` rows via three `BLAKE3` tiers:

1. **Tier 1 (`exact`):** rule ID, file path, exact span, and normed snippet hash.
2. **Tier 2 (`shift_tolerant`):** drops line and column numbers so edits above a hit keep matching.
3. **Tier 3 (`structural`):** rule ID, enclosing scope, and a depth-2 AST-shape hash.
   Build that hash from five traits: code block, collection literal, case/match arm, type/class decl, and function decl.
   An extract sub-tier drops the file path so matched hits survive cross-file moves.

When two baseline rows match at Tier 2 or Tier 3, break ties with a fixed 5-signal cascade:

1. Weighted Dice and longest common subsequence (LCS) score (`0.8 * problem_line + 0.2 * context` on camelCase and delimiter tokens, floor `0.15`, step `1e-9`).
2. Exact snippet hash match.
3. Enclosing scope match.
4. Lowest column delta.
5. Lowest line delta.

Strict shrink-only rules stay on: stale rows fail `kiban check`, and `--update-baseline` only shrinks or drops fixed rows unless full rebuild is requested.

### 2.2 Zero-File `--baseline-from-ref <git-ref>`

Support `--baseline-from-ref <git-ref>` for zero-file PR checks:

- Fast path: read changed-file blobs at `<git-ref>` in RAM via `git cat-file` when single-file rules suffice.
- Full-tree path: when cross-file clone or module rules need the whole tree, create a temp detached `git worktree` with `core.hooksPath=/dev/null` and `GIT_LFS_SKIP_SMUDGE=1`.
  Attach a drop guard and exit cleanup path that works under `panic = "abort"`.
- Report only hits that match no baseline tier from `<git-ref>`.

## 3. Live Cross-File LSP and `--changed` Mode

Upgrade [session.rs][session-rs], [convert.rs][convert-rs], [duplicates.rs][duplicates-rs], and [engine.rs][engine-rs]:

- **Background warmup:** on `initialize`, start a worker thread to warm `kiban-index` from disk cache while serving fast single-file hits on open files.
- **Debounced peer refresh:** coalesce `textDocument/didChange` bursts (tunable `lsp.debounce_ms = 250`) via channel select.
- **Cutoff checks:** rebuild the language clone pool only when `dup_hash` changes.
  Re-check peer files only when `stub_hash` changes, and pause peer checks while the active buffer has syntax errors.
- **Rich peer hits:** attach LSP 3.17 `DiagnosticRelatedInformation` linking peer hits and the best shared copy.
  Skip sending unchanged peer hit lists to avoid editor flicker.
- **`--changed` cross-file checks:** check changed files against the full `kiban-index` clone pool so `kiban check --changed` catches clones against unchanged files.

## 4. Settings (Zero Hardcoded Rules)

Every limit, space, op set, triage band, tiebreak weight, and debounce delay can change via `.kiban/init.luau` and CLI flags:

| Setting | Default | Override |
| --- | --- | --- |
| `duplicates.spaces` / `duplicates.preserve_callees` | 5 spaces / `true` | `.kiban/init.luau` |
| `duplicates.commutative_ops` / `relational_mirrors` | Built-in operator sets | `.kiban/init.luau` |
| `duplicates.min_tokens` / `max_gap_stmts` / `max_gap_lines` | `35` / `2` / `6` | `.kiban/init.luau`, CLI flags |
| `duplicates.tier3_min_sim` / `uncertain_band` / `rnr_min` | `0.75` / `[0.65, 0.85]` / `0.3` | `.kiban/init.luau`, CLI flags |
| `duplicates.boilerplate_z_max` / `canonical_weights` | `2.5` / visibility+crate+fan-in | `.kiban/init.luau` |
| `baseline.dice_lcs_floor` / `line_weight` / `context_weight` | `0.15` / `0.8` / `0.2` | `.kiban/init.luau` |
| `lsp.debounce_ms` / `lsp.skip_peers_on_syntax_error` | `250` / `true` | `.kiban/init.luau`, CLI flags |

## Risks and Fixes

- **Tier-3 slowdown on big repos:** Rarest-first prefix filters and positional bounds keep checks fast.
  Expose `max_bucket_size` and per-unit token caps in `.kiban/init.luau`.
- **Leaked worktrees under `panic = "abort"`:** Put temp worktrees in a cache dir with PID tags.
  Startup sweeps prune any left-over dir after a crash.

[convert-rs]: ../../../../crates/cli/src/lsp/convert.rs
[duplicates-rs]: ../../../../crates/engine/src/engine/duplicates.rs
[engine-rs]: ../../../../crates/engine/src/engine.rs
[index-rs]: ../../../../crates/duplicates/src/index.rs
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[s1-proposal]: ../../kiban-index-zero-alloc-and-ignore-contract/proposal.md
[session-rs]: ../../../../crates/cli/src/lsp/session.rs
