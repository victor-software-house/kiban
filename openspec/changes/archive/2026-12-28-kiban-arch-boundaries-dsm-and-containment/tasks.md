# Tasks

## 1. Crate Bootstrap and Module Graph

- [x] 1.1 Add `crates/arch` (`kiban-arch`) to [Cargo.toml][cargo-toml] with a compressed sparse row (CSR) module graph from `kiban-index` stubs.
  Verify `cargo check -p kiban-arch` and `cargo deny check` pass.
- [x] 1.2 Build import parsers for Rust, TypeScript, JavaScript, Go, Swift, Nix, Shell, Luau, and external nodes.
  Include Cargo `[features]` edges and cycle-safe `export *` walks.
  Verify unit tests cover all nine languages and `stub_hash` reuse.

## 2. Boundary Contracts, Cycles, and Cargo Features

- [x] 2.1 Implement `.kiban/init.luau` rules for `layers`, `forbidden`, `independence` (`$1` slices), `protected`, `required`, coupling caps, Stable Dependencies Principle (SDP), stale waivers, and `examples` tests.
  Verify fixture tests pass for each rule type and stale waiver.
- [x] 2.2 Implement iterative Kosaraju strongly connected component (SCC) checks, minimum-cut cycle breakers, transitive Cargo `[features]` loops, and prod test-feature guards.
  Verify stack-safety, multi-hop feature loop, and test-feature tests pass.

## 3. Observed Edges, Diff Guards, Evidence, and Matrix

- [x] 3.1 Implement observed-boundary diffs, diff guards (new disables, skipped tests, weaker configs), and evidence reports with `--require-evidence`.
  Verify `--changed` and `--baseline-from-ref` tests fail on degraded evidence and new crossings.
- [x] 3.2 Implement incremental Dependency Structure Matrix (DSM) output in `kiban arch dsm` for `json`, `ascii`, and `html` with `--depth`, `--focus`, and `--cycles-only`.
  Verify snapshot tests match all three formats.

## 4. Containment and Line-Anchor Checks

- [x] 4.1 Implement Plane B `containment` matching (`path#symbol_glob`, Tier 1/2/3, `not_in`, `allow`) and `on_idle` stale checks.
  Verify tests catch copied code with zero imports and flag idle rules.
- [x] 4.2 Implement relative `#L<line>` and `#L<start>-L<end>` Markdown and OpenSpec link checks with custom globs.
  Verify tests catch missing files and out-of-bounds line ranges.

## 5. Self-Check and Bundle Contract

- [x] 5.1 Wire `kiban arch` and shared rules into `kiban check` and `kiban lsp`, and guard `kiban`'s crate layers in [.kiban/init.luau][kiban-init].
  Verify `kiban check` and `kiban arch` pass on this repo with zero drift.
- [x] 5.2 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, `kiban-arch` rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
