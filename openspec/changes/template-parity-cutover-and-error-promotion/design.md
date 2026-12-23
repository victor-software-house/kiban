# Design: Template Parity Cutover and Error Promotion

## Overview

Slice S9 completes the shift from standalone pattern and Python structure scripts to one `kiban` binary.
It delivers three parts while keeping the [roadmap][roadmap-adr] zero-hardcoded-behaviour rule:

1. Full `51 / 51` pattern rule parity across Rust, Shell, Nix, and Swift using `kiban-stm` (S4) and native concrete syntax tree (CST) walkers.
2. Full `check-structure.py` parity in [structure.rs][structure-rs] and [manifest.rs][manifest-rs].
3. Strict error-promotion profiles and a staged cutover retiring `.ast-grep/` and `check-structure.py`.

## Remaining Pattern Rule Parity (`28` Rules)

Twenty-three of the fifty-one template `.ast-grep` rules already live in `kiban` (`20 / 28` local rules in [.ast-grep/rules][ast-grep-rules]).
S9 ports the remaining `28` rules into four `@std/*` packs:

- **Rust (`7` rules):** Idioms needing variadic captures, parent guards, or attribute checks via `kiban-stm` and `RuleEnum` walkers.
- **Shell (`1` rule):** Remaining Bash script rule ported with `kiban-stm` word pre-filtering.
- **Nix (`10` rules):** Flake, derivation, and expression checks built on `tree-sitter-nix` and `kiban-stm`.
- **Swift (`10` rules):** Concurrency, safety, and layout checks built on `tree-sitter-swift` and `kiban-stm`.

Every ported rule follows three contracts:

- Registers one stable rule ID in its `@std/*` pack inside `kiban-core`.
- Accepts declarative severity, `allow` lists, `ignore` globs, and rule knobs in [.kiban/init.luau][kiban-init].
- Passes side-by-side fixture tests against the legacy `.ast-grep` rule before removal.

## Structure Parity (`check-structure.py`)

[structure.rs][structure-rs] and [manifest.rs][manifest-rs] add six check families configured declaratively in `.kiban/init.luau`:

1. **`[test_files]` line caps:** Separate line limits and warnings for test files apart from prod source limits.
2. **Relative `../` Cargo path deps:** Inspects all `Cargo.toml` dependency tables to flag `../` paths that leave workspace bounds or skip required versions, with configurable `allow_paths`.
3. **Test asset suffixes (`.fixture`, `.txt`):** Checks files in configured test-asset folders against `allowed_asset_suffixes` (default `{ ".fixture", ".txt", ".snap", ".json", ".toml" }`) so unlinted source files cannot hide there.
4. **`musl` allocator guard:** Checks manifests for static Linux `musl` builds to verify a valid allocator crate (`musl_allocator = { required = true, allowed_crates = {...} }`).
   Also supports an explicit opt-out note.
5. **`harness = false` on `[[test]]`:** Reads `[[test]]` tables in `Cargo.toml` and honors `harness = false` so custom runners avoid false layout errors.
6. **Non-Rust file and folder limits:** Applies line, file, and depth caps to TypeScript, JavaScript, Go, Swift, Nix, Shell, and Luau.
   Caps support per-language and glob overrides.

## Strict Profiles and Error Promotion

Base packs (`@std/rust-workspace`, `@std/swift`, `@std/nix`, `@std/shell`, `@std/typescript`, `@std/go`) keep heuristic rules at `warn` so repos adopt `kiban` safely.
S9 adds opt-in strict profiles (`strict = true` or `@std/strict-gates`) for shared templates:

- Raises heuristic packs to `error`: Tier-3 clones (S2), call-site outliers (S7), resource clusters, `AxisCoverage` (S7), and dual Breadth-First Search (BFS) reachability at `min_confidence` (S7).
- Sets `on_unused_ignore = "error"`, `on_missing_reason = "error"`, and `on_unused_disable = "error"`.
  Shared template entries (`CHANGELOG.md`, fixtures) can still set per-entry `on_unused = "ignore"`.
- Turns on `--require-evidence` in template Continuous Integration (CI) jobs so parse errors cannot pass without notice.

## Equivalence Suite and Staged Cutover

Retiring old scripts follows three steps:

1. **Equivalence suite:** Compare `kiban check` against `.ast-grep` and `check-structure.py` on Rust, Nix, Swift, and Shell fixtures to prove zero missed hits.
2. **Self-cutover in `kiban`:** Replace [.ast-grep/rules][ast-grep-rules], [sgconfig.yml][sgconfig], and [structure-baseline.toml][structure-baseline] with native rules in [.kiban/init.luau][kiban-init] and `.kiban/baseline.toml`.
   Confirm `mise run verify` passes.
3. **Shared-template rollout:** Write a three-step guide in `docs/`:
   - Stage 1: Turn on new packs at `warn` beside old tasks and check diffs.
   - Stage 2: Add short reasoned baselines or `allow` lists and raise strict profiles and ignore gates to `error`.
   - Stage 3: Remove `.ast-grep/` and `check-structure.py` tasks from shared templates and CI jobs.

[ast-grep-rules]: ../../../.ast-grep/rules
[kiban-init]: ../../../.kiban/init.luau
[manifest-rs]: ../../../crates/engine/src/structure/manifest.rs
[roadmap-adr]: ../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[sgconfig]: ../../../sgconfig.yml
[structure-baseline]: ../../../structure-baseline.toml
[structure-rs]: ../../../crates/engine/src/structure.rs
