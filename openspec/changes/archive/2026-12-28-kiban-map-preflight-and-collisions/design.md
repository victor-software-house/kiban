# Design: Workspace Map, Preflight Gate, and Symbol Collisions

## Context

Post-write clone checks help, yet teams also need to find shared helpers, module bounds, and callers before editing a function.
External graph crates would push the release binary over the cap set in [S0][s0-proposal].

This design sets out slice S3 from [the roadmap][roadmap]: a compact `kiban-map` crate on top of `kiban-index` from [S1][s1-proposal].
It can also call clone queries from [S2][s2-proposal] to power `kiban map` and `kiban preflight`.

## 1. Zero-Dep Personalized PageRank (`kiban-map`)

Add crate `crates/map` (`kiban-map`) using only `std` and `kiban-index` (target size delta `<= 14 KB` gzip-9).

### 1.1 Reference Graph and Weight Formula

Build a weighted graph in Compressed Sparse Row (CSR) form.
Nodes are indexed files (or modules), and edges run from caller files to defining files:

- Compute `ref_scale = sqrt(num_refs)` **once per symbol outside the definer loop**.
  That way, symbols defined in many files never skew weights across loop order.
- Multiply edge weight by tunable name rules (defaults, all set in `.kiban/init.luau`):
  - `mentioned_boost = 10.0`: symbols named in `--focus` or query args.
  - `compound_boost = 10.0`: multi-word names with length `>= compound_min_len` (default `8`).
  - `private_penalty = 0.1`: private or leading-underscore names (`_`).
  - `overdefined_penalty = 0.1`: symbols defined in more than `overdefined_max_definers` files (default `5`).
  - `explicit_edge_boost = 2.0`: explicit import or direct call edges over plain mentions.
- Seed the base vector with flat weight across all files plus `focus_weight = 50.0` on active, changed, or `--focus` files.
- Run power steps with tunable damping (`damping = 0.85`), stop limit (`epsilon = 1e-6`), and step cap (`max_iters = 50`).

### 1.2 Token-Capped Skeleton Views

Offer four views in `kiban map` (with `--format text|json`):

1. **Ranked repo skeleton (`kiban map --tokens N`):** sort decls by PageRank score.
   Binary-search the prefix of file and decl signatures that fits in `N` tokens using a tunable token counter (default `chars / 4` or word/symbol split).
2. **Referenced file view (`--file-context <path>`):** print only cross-file decls used by `<path>`.
   This keeps unrelated decls out of agent context.
3. **Module API view (`--module-api <module-or-dir>`):** print exported signatures and types of one module or crate on demand.
4. **Shared Utility Hotspots:** list high-fan-in helpers beside cross-crate stem clashes so teams spot existing utils right away.

## 2. Cross-Case Symbol and Signature Clash Detector

Spot likely helper rewrites across sibling modules and crates even when names differ in case or affix:

1. **Cross-case stem norm:** split names across `camelCase`, `PascalCase`, `snake_case`, and `kebab-case` into lowercase stems.
   Strip tunable affixes (`is_`, `get_`, `to_`, `_file`, `_text`, `_helper`, all set in `.kiban/init.luau`).
   For example, `validateToken` and `validate_token` both yield `["validate", "token"]`; `atomic_write` and `atomic_write_text` share high stem overlap.
2. **Fast file narrowing:** query `kiban-index`'s 6-layer slab (hump sets and 184-byte Ukkonen q-gram bigram bitset).
   Pick candidate files in under a millisecond.
3. **Stem and signature score:** blend stem Jaccard overlap, Ukkonen bigram overlap, and param arity or type-token match.
   Compare that score against tunable `collision.min_score` (default `0.72`).
4. **Skips:** obey `ignore` paths, test filters, and per-rule `allow` lists from [S1][s1-proposal].

## 3. Sub-30 ms Pre-Write Gate (`kiban preflight`)

`kiban preflight --target <path> --name <ident> [--signature <sig>] [--snippet <code|stdin>]` checks four things on a warm `kiban-index` within `< 30 ms`:

1. **Symbol and signature clashes:** run cross-case stem, signature, and fuzzy bigram checks.
   Rank matches with file path, line, signature, and caller fan-in.
2. **Snippet clone preview:** when `--snippet` or stdin code is given, run Tier-1, Tier-2, and Tier-3 clone checks on indexed code.
   Attach the best shared copy to reuse.
3. **Boundary crossing preview:** check if linking `--target` to suggested helpers or imports in `--snippet` breaks either:
   - Declared boundary rules in `.kiban/init.luau`, or
   - **Zero-config observed boundaries:** flag any dir-to-dir or crate-to-crate import direction with zero prior edges in the repo.
4. **Blast radius and hoist hint:** when `--name` matches a symbol in `--target`, list direct and indirect callers up to `blast_radius.max_depth` (default `4`), plus hit crates and test files.
   Also suggest the lowest shared non-cyclic crate or module for hoisting shared helpers.

## 4. Settings (Zero Hardcoded Rules)

Every PageRank weight, token cap, clash rule, boundary toggle, and blast-radius depth has safe defaults and overrides in `.kiban/init.luau` and CLI flags:

| Setting | Default | Override |
| --- | --- | --- |
| `map.damping` / `map.max_iters` / `map.default_tokens` | `0.85` / `50` / `2048` | `.kiban/init.luau`, `--tokens` |
| `map.weights` (`mentioned`, `compound`, `private`, `overdefined`, `focus`, `explicit_edge`) | `10`, `10`, `0.1`, `0.1`, `50`, `2` | `.kiban/init.luau` |
| `map.compound_min_len` / `overdefined_max_definers` | `8` / `5` | `.kiban/init.luau` |
| `collisions.min_score` / `collisions.strip_affixes` / `collisions.include_tests` | `0.72` / default list / `false` | `.kiban/init.luau`, CLI flags |
| `preflight.max_results` / `preflight.observed_boundaries` / `blast_radius.max_depth` | `10` / `true` / `4` | `.kiban/init.luau`, CLI flags |

## Risks and Fixes

- **False stem hits on common verbs (`new`, `parse`, `run`):** Require at least two non-stopword stems or strong signature overlap.
  Expose `collisions.stopwords` and per-rule `allow` lists in `.kiban/init.luau`.
- **Cold-cache delay on `kiban preflight`:** Save `kiban-index` slabs to the `BLAKE3` disk cache so warm runs finish under `30 ms`.
  Emit cache-status timing fields in JSON output when a cold build runs.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[s0-proposal]: ../../binary-size-slimming-and-dogfood-cleanup/proposal.md
[s1-proposal]: ../../kiban-index-zero-alloc-and-ignore-contract/proposal.md
[s2-proposal]: ../../spst-three-tier-clones-baselines-and-lsp/proposal.md
