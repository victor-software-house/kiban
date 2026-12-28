# Design: Architecture Boundaries, Matrix, and Containment

## Overview

Slice S5 adds `kiban-arch` (`crates/arch`) with zero heavy graph crates.
It checks two planes: module-graph rules (Plane A) and zero-import code containment (Plane B).

`kiban-arch` reads pre-parsed edges, stubs, and clone fragments from `kiban-index` and `kiban-duplicates`.
`kiban check`, `kiban arch`, and `kiban lsp` run the same engine with zero drift.

Per the [roadmap][roadmap-adr], no threshold or rule is hardcoded.
Every cap, weight, waiver mode, diff guard, and pattern ships sane defaults.
Each knob can be overridden in [.kiban/init.luau][kiban-init] and command-line interface (CLI) flags.

## Module Graph Extraction

`kiban-arch` builds a directed compressed sparse row (CSR) graph per workspace from `FileIndexEntry` stubs.
Body edits that keep `stub_hash` unchanged skip graph rebuilds.

1. **Rust:** Reads `use` trees, `mod` items, `Cargo.toml` crate edges, dev splits, and `[features]` edges.
2. **TypeScript and JavaScript:** Reads ECMAScript Modules (ESM) `import`/`export` and CommonJS `require`.
   Walks `export *` barrels without looping and tracks import searches, single refs, and indirect users.
3. **Go, Swift, Nix, Shell, and Luau:** Reads Go packages, Swift modules, Nix `import` and flake inputs, Shell `source`, and Luau `require`.
4. **External nodes:** Maps third-party imports to typed external nodes so rules can block external packages.

Each node stores its module path, crate or package owner, role (`public`, `internal`, `test`), and parse-health bit.

## Plane A: Boundary Contracts

Users declare Plane A rules under `architecture { ... }` in `.kiban/init.luau`.
Each rule accepts a `because` note and inline `examples = { allow = {...}, deny = {...} }` tests checked at config load.

- **`layers`:** Ordered layers with sibling groups (`|`) and containers (`:`) that block upward or skipped imports.
- **`forbidden`:** Direct or transitive blocks with `allow_indirect_imports` and `ignore_imports` waivers.
  Any waiver that matches zero edges fails at `on_stale_waiver` (default `error`).
- **`independence` and slices:** Mutual blocks across sibling modules.
  Supports `$1` regex capture groups to keep feature slices isolated (for example `src/features/([^/]+)/.*`).
- **`protected` and `required`:** `protected` restricts inner submodules to a facade.
  `required` asserts that matching entry points import a required module.
- **Coupling and size caps:** Computes afferent coupling (`Ca`), efferent coupling (`Ce`), and Instability (`I = Ce / (Ca + Ce)`).
  Enforces the Stable Dependencies Principle (SDP) via `more_unstable`, flags disjoint packages, and checks fan-in, fan-out, cognitive complexity, and type-size caps.

## Iterative Kosaraju Cycles and Breakers

`kiban-arch` finds each strongly connected component with an iterative Kosaraju pass.
The explicit stack avoids stack overflow on deep graphs without `petgraph`.

1. **Module cycles:** For each cycle component of size two or more (or self-edge), `kiban-arch` scores edges by cut count and layer weight.
   It nominates the minimum-cut edge set that breaks the loop (`acyclic_siblings` and global checks).
2. **Transitive Cargo `[features]` cycles:** Builds the workspace feature graph (`feature -> dep/feature` and `feature -> other_feature`).
   Runs iterative Kosaraju cycle checks to catch both self-loops and multi-hop cycles.
3. **Prod test-feature guard:** Flags non-dev `Cargo.toml` edges that turn on features matching `test_feature_patterns` (default `test-*`, `testing`, `test-utils`).

## Observed Boundaries and Diff Guards

During `--changed` and `--baseline-from-ref <ref>`, `kiban-arch` diffs the baseline graph against the new graph.

- **Observed boundaries:** Even with zero manual rules, `kiban-arch` tracks observed `(source_dir, target_dir)` and `(source_crate, target_crate)` pairs at configured depth (default `2`).
  First-ever crossings emit `arch/observed-boundary` (default `warn`, settable to `error` or `off`).
- **Diff anti-regression guard:** Scans added hunks for new inline disables (`kiban-disable`, `eslint-disable`, `@ts-ignore`, `#[allow(...)]`), skipped or deleted tests, and weaker `.kiban/init.luau` rule levels.
  Each guard accepts custom patterns, severities, and opt-outs.

## Evidence Honesty and Dependency Matrix

Presence findings (cycles, blocked edges, new crossings) stay sound even if another file fails to parse.
Absence findings (stale waivers, unused features, disjoint checks) lose soundness on syntax errors or dynamic imports.

Each report prints an `evidence` block listing parsed files, parse errors, unresolved dynamic imports, and degraded checks.
Passing `--require-evidence` (or `architecture.require_evidence = true`) exits non-zero when any active check has degraded evidence.

`kiban arch dsm` orders cycle blocks along the condensation directed acyclic graph (DAG) and renders a Dependency Structure Matrix (DSM).
Supported formats are `json`, `ascii`, and self-contained `html`.
Incremental updates reuse cached `stub_hash` edge lists, and `--depth`, `--focus`, and `--cycles-only` bound output size.

## Plane B: Zero-Import Containment

Import rules miss copied logic pasted across directories with no import edge.
Plane B adds `containment` rules in `.kiban/init.luau`:

```luau
containment "auth-token-verifier" {
  code = "crates/auth/src/verify.rs#verify_*",
  not_in = { "crates/public-api/**", "examples/**" },
  allow = { "crates/auth/tests/**" },
  tiers = { 1, 2, 3 },
  min_similarity = 0.75,
  because = "Keep token checks in crates/auth.",
  on_idle = "error",
}
```

`kiban-arch` resolves `code` (`path#symbol_glob`) via `kiban-index` spans and queries `kiban-duplicates` over `not_in` minus `allow`.
If `code` matches zero symbols or `not_in` matches zero files, `kiban-arch` reports an idle rule at `on_idle` (default `warn`).

## Markdown `#L` Anchor Checks

A built-in `docs/line-anchor` check scans configured Markdown and OpenSpec globs for relative `#L<line>` and `#L<start>-L<end>` links.
It checks that each target file exists and `1 <= start <= end <= line_count`.
Globs, ignored paths, and severity are set in `.kiban/init.luau`.

## Workspace Fit and Budget

- Adds `crates/arch` to [Cargo.toml][cargo-toml] depending only on `kiban-core`, `kiban-index`, `kiban-duplicates`, `globset`, `regex`, and `serde`.
- Stays within the roadmap budget (`~34 KB` gzip-9 shared across S5 and S7).
- Enforces `kiban`'s own crate layers in [.kiban/init.luau][kiban-init] from `kiban-core` up to `kiban-cli`.

[cargo-toml]: ../../../../Cargo.toml
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
