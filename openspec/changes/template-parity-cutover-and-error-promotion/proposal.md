# Proposal

## Motivation

Repos still run standalone `.ast-grep/rules` suites and a `1,143`-line `check-structure.py` script beside `kiban`.
Twenty-eight pattern rules and six layout checks are not yet in native packs.

Running two linters splits ignore rules, causes drift, and keeps heuristic packs from blocking merges at `error`.
The [roadmap][roadmap-adr] ends the ten-slice plan in slice S9 by finishing parity, dropping local scripts, and raising strict packs.

## Changes

- Port the last `28` shared-template pattern rules (`7` Rust, `1` Shell, `10` Nix, `10` Swift) via `kiban-stm` and native walkers to hit `51 / 51` parity.
- Extend [structure.rs][structure-rs] and [manifest.rs][manifest-rs] for `check-structure.py` parity: `[test_files]` caps, `../` path deps, `.fixture`/`.txt` suffixes, `musl` allocators, `harness = false`, and non-Rust caps.
- Expose every cap, suffix list, allocator rule, pack level, and ignore gate in [.kiban/init.luau][kiban-init] and flags.
- Add strict pack profiles for templates that raise Tier-3 clones, outliers, resource groups, `AxisCoverage`, and dual Breadth-First Search (BFS) reachability from `warn` to `error`.
  Also raise `on_unused_ignore`, `on_missing_reason`, and `on_unused_disable` to `error`.
- Drop [.ast-grep/rules][ast-grep-rules], [sgconfig.yml][sgconfig], and [structure-baseline.toml][structure-baseline] in this repo after parity tests pass.
  Add a staged rollout guide for shared templates.

## Capabilities

### New Capabilities

- `template-rule-parity`: Full Rust, Shell, Nix, Swift, and polyglot rule and layout parity, strict `error` pack profiles, and verified cutover off old scripts.

### Modified Capabilities

None.

## Impact

- Extends `kiban-core`, `kiban-engine` ([structure.rs][structure-rs], [manifest.rs][manifest-rs]), `kiban-luau`, and `kiban-cli`.
- Retires local `.ast-grep/` and `structure-baseline.toml` in favor of native `.kiban/init.luau` checks.
- Updates [skill.rs][cli-skill], `CommandMeta`, [AGENTS.md][agents-md], `docs/`, rustdoc, and `.changeset/` in lockstep under `3.5 MB` gzip-9.

[agents-md]: ../../../AGENTS.md
[ast-grep-rules]: ../../../.ast-grep/rules
[cli-skill]: ../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../.kiban/init.luau
[manifest-rs]: ../../../crates/engine/src/structure/manifest.rs
[roadmap-adr]: ../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[sgconfig]: ../../../sgconfig.yml
[structure-baseline]: ../../../structure-baseline.toml
[structure-rs]: ../../../crates/engine/src/structure.rs
