# Tasks

## 1. Remaining Pattern Rule Parity (`28` Rules)

- [x] 1.1 Port `7` Rust and `1` Shell `.ast-grep` rules into `kiban-stm` and `kiban-engine` under `@std/rust-workspace` and `@std/shell` with full `.kiban/init.luau` overrides.
  Verify equivalence tests match every finding in [.ast-grep/rules][ast-grep-rules].
- [x] 1.2 Port `10` Nix and `10` Swift template `.ast-grep` rules into `@std/nix` and `@std/swift` packs over bundled grammars.
  Verify positive and negative fixture tests pass for all `20` rules.

## 2. Full `check-structure.py` Parity

- [x] 2.1 Add `[test_files]` line caps, relative `../` Cargo path dep checks, `.fixture`/`.txt` suffix checks, `musl` allocator guards, and `harness = false` `[[test]]` filters to [structure.rs][structure-rs] and [manifest.rs][manifest-rs].
  Verify equivalence tests match `check-structure.py` across multi-crate fixtures.
- [x] 2.2 Add non-Rust file and folder limits in [structure.rs][structure-rs] and `kiban-luau` for TypeScript, Go, Swift, Nix, Shell, and Luau.
  Verify per-language and per-glob `.kiban/init.luau` overrides pass tests.

## 3. Strict Profiles and Repo Cutover

- [x] 3.1 Add strict pack profiles in `kiban-core` and `kiban-luau` raising Tier-3 clones, outliers, resource groups, `AxisCoverage`, and dual Breadth-First Search (BFS) reachability to `error`.
  Also raise ignore and disable audit gates to `error`.
  Verify tests confirm base packs stay `warn` while strict profiles fail on new hits and unused ignores.
- [x] 3.2 Cut over [.kiban/init.luau][kiban-init], drop local starter `structure-baseline.toml`, and write the rollout guide in [template-cutover.md][template-cutover].
  Keep template-synced [.ast-grep/rules][ast-grep-rules] and [sgconfig.yml][sgconfig] until Stage 3 template cutover.
  Verify `mise run verify` passes after cutover.

## 4. Bundle Contract

- [x] 4.1 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, crate rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under the measured release size budget.

[agents-md]: ../../../../AGENTS.md
[ast-grep-rules]: ../../../../.ast-grep/rules
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[manifest-rs]: ../../../../crates/engine/src/structure/manifest.rs
[sgconfig]: ../../../../sgconfig.yml
[structure-rs]: ../../../../crates/engine/src/structure.rs
[template-cutover]: ../../../../docs/template-cutover.md
