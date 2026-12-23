# Tasks

## 1. Remaining Pattern Rule Parity (`28` Rules)

- [ ] 1.1 Port `7` Rust and `1` Shell `.ast-grep` rules into `kiban-stm` and `kiban-engine` under `@std/rust-workspace` and `@std/shell` with full `.kiban/init.luau` overrides.
  Verify equivalence tests match every finding in [.ast-grep/rules][ast-grep-rules].
- [ ] 1.2 Port `10` Nix and `10` Swift template `.ast-grep` rules into `@std/nix` and `@std/swift` packs over bundled grammars.
  Verify positive and negative fixture tests pass for all `20` rules.

## 2. Full `check-structure.py` Parity

- [ ] 2.1 Add `[test_files]` line caps, relative `../` Cargo path dep checks, `.fixture`/`.txt` suffix checks, `musl` allocator guards, and `harness = false` `[[test]]` filters to [structure.rs][structure-rs] and [manifest.rs][manifest-rs].
  Verify equivalence tests match `check-structure.py` across multi-crate fixtures.
- [ ] 2.2 Add non-Rust file and folder limits in [structure.rs][structure-rs] and `kiban-luau` for TypeScript, Go, Swift, Nix, Shell, and Luau.
  Verify per-language and per-glob `.kiban/init.luau` overrides pass tests.

## 3. Strict Profiles and Repo Cutover

- [ ] 3.1 Add strict pack profiles in `kiban-core` and `kiban-luau` raising Tier-3 clones, outliers, resource groups, `AxisCoverage`, and dual Breadth-First Search (BFS) reachability to `error`.
  Also raise ignore and disable audit gates to `error`.
  Verify tests confirm base packs stay `warn` while strict profiles fail on new hits and unused ignores.
- [ ] 3.2 Cut over [.kiban/init.luau][kiban-init], drop local [.ast-grep/rules][ast-grep-rules], [sgconfig.yml][sgconfig], and [structure-baseline.toml][structure-baseline], and write the rollout guide in `docs/`.
  Verify `mise run verify` passes after dropping old configs.

## 4. Bundle Contract

- [ ] 4.1 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, crate rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under `3.5 MB` gzip-9.

[agents-md]: ../../../AGENTS.md
[ast-grep-rules]: ../../../.ast-grep/rules
[cli-skill]: ../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../.kiban/init.luau
[manifest-rs]: ../../../crates/engine/src/structure/manifest.rs
[sgconfig]: ../../../sgconfig.yml
[structure-baseline]: ../../../structure-baseline.toml
[structure-rs]: ../../../crates/engine/src/structure.rs
