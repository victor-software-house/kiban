# Changelog

## kiban [0.1.0-rc.18](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.17...v0.1.0-rc.18) - 2026-12-30

- Fix SQL escape spaces, `UPDATE` flags (`ONLY`, `IGNORE`, `LOW_PRIORITY`), and SQL method checks in drift table tracking ([`c99ec5a`](https://github.com/victor-software-house/kiban/commit/c99ec5a2f7abbfcaad7db39c382a13a9603f4e34)).

## kiban [0.1.0-rc.17](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.16...v0.1.0-rc.17) - 2026-12-30

- Match whole words and skip comments and strings when scanning drift wrapper tags.
  Count Rust `Result` tail returns and safe helpers as error checks in outlier scans.
  Require a store handle or SQL text before tagging `insert` and `update` as table writes ([`dcdf49e`](https://github.com/victor-software-house/kiban/commit/dcdf49eb7d0340ccf202159b948b13a852dc071c)).

## kiban [0.1.0-rc.16](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.15...v0.1.0-rc.16) - 2026-12-30

- Check extensionless Python scripts with `#!` shebangs even when Bash rules are off.
  Filter each shebang language by its own active rules and checks before parsing ([`afce86e`](https://github.com/victor-software-house/kiban/commit/afce86e406a2f4a204df0e264504d110bc9459a1)).

## kiban [0.1.0-rc.15](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.14...v0.1.0-rc.15) - 2026-12-30

- Skip ANSI escape checks in `rust/no-contains-chain-assert` and flag compound `&&` contains chains.
  Break two module cycles in `kiban-engine` and clean up regex and test helper issues found by self-checks ([`cf25091`](https://github.com/victor-software-house/kiban/commit/cf25091dde265957fe50523467bf1fdf013730ac)).
- Upgrade `unixd-mcp`, `unixd-os`, and `unixd-service` to `0.1.0-rc.4` and remove the local idle-timeout tracker in `kiban mcp --daemon` ([`12ad29e`](https://github.com/victor-software-house/kiban/commit/12ad29eef5c1681e95e3315071968bd80e5283d7)).

## kiban [0.1.0-rc.14](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.13...v0.1.0-rc.14) - 2026-12-30

- Speed up clone hashing and Tier-3 checks with inline tables and `#[optimize(speed)]` ([`5a4105f`](https://github.com/victor-software-house/kiban/commit/5a4105f53a0729c1fbeb2c7890aada5e7acf1ba4)).

## kiban [0.1.0-rc.13](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.12...v0.1.0-rc.13) - 2026-12-30

- Drop repeated header text from the skill stub and guide ([`f404b83`](https://github.com/victor-software-house/kiban/commit/f404b8312cc219393f40e7497391e0c2f9ff16d1)).
- Borrow static Tree-sitter node kinds on hot paths and match nested wildcard types in `bok` rules ([`c5e682e`](https://github.com/victor-software-house/kiban/commit/c5e682ec33146a81c75742bb629ebcfaf0141caf)).
- Flag only zero-arg calls in `rust/no-imperative-text-builder` so calls like `Document::new(source, style)` pass ([`b3c9133`](https://github.com/victor-software-house/kiban/commit/b3c913338a00f2d743da608755ac0e3d11cb5b89)).
- Package and attach the editor add-on `.vsix` through `verctl` before the release seals ([`46e68f9`](https://github.com/victor-software-house/kiban/commit/46e68f9f8772dadd8b60087f28f5c8c4fbdcba40)).

## kiban [0.1.0-rc.12](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.11...v0.1.0-rc.12) - 2026-12-30

- Keep closed-file retry tracking in `kiban lsp` when files drop out and come back on disk.
  Check selection ranges in full-file extract mode and verify `editors/vscode` downloads with `packslip.sigstore.json` ([`311ba56`](https://github.com/victor-software-house/kiban/commit/311ba566997f8a2d467898396dbb4758c16d40ca)).
- Add an opt-in `mcp-daemon` Cargo feature for `kiban mcp --daemon`.
  It shares warm repo caches over one private Unix socket, watches files with `Poller`, trims caches on memory pressure, and installs `launchd` or `systemd --user` units ([`5bcd0d0`](https://github.com/victor-software-house/kiban/commit/5bcd0d074629920b1f079f31f0415606db1ad312)).
- Port four new Rust pattern rules (`rust/no-format-in-text-dsl`, `rust/no-imperative-text-builder`, `rust/no-indoc-assert-eq`, and `rust/no-redundant-bok-default-option`) into `@std/rust` with Luau overrides and parity tests ([`1522e94`](https://github.com/victor-software-house/kiban/commit/1522e94932ab95ba0febe084cb28cb718cf35f55)).
- Switch `editors/vscode` to Vite+ and Zod v4.
  Add inline duplicate actions, paired cycle views, and multi-folder client tests.
  Attach the packaged `.vsix` file to GitHub Releases ([`4ded831`](https://github.com/victor-software-house/kiban/commit/4ded831808b8473ae117ee8f18395e6d4aefb2b1)).

## kiban [0.1.0-rc.11](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.10...v0.1.0-rc.11) - 2026-12-29

- Add `kiban/workspaceDuplicates`, `kiban/clusterCompare`, `kiban/architectureOverview`, and `kiban/trustStatus` requests to `kiban lsp` ([`95d7e81`](https://github.com/victor-software-house/kiban/commit/95d7e8130340962247838d6ca53c93e1660caacf)).

  Emit `kiban/workspaceStateChanged` notifications when workspace views refresh.
- Check peer UID on Unix sockets in `kiban-lsp-client` using `unixd-os` ([`452f74e`](https://github.com/victor-software-house/kiban/commit/452f74e1b4d8cd9cd4cc45ad2df65783a5fb0e25)).

  Fix five edge cases in drift logs, Python init imports, Rust shebang scripts, MCP caller lookup, and nested Rust macros.
- Add the editor add-on in `editors/vscode`.
  It adds clone diff views, extract previews, explorer trees, and a matrix panel ([`26c27c8`](https://github.com/victor-software-house/kiban/commit/26c27c89a7b6c14f6206a3b25ffb1765a0b2e036)).

## kiban [0.1.0-rc.10](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.9...v0.1.0-rc.10) - 2026-12-29

- Add `kiban_extract_file`, `kiban_organize_imports`, and `kiban_rename` MCP tools plus `lsp`/`scip`/`compiler_json` tool flags.
  Add `pyright`, `ruff`, and `swiftc` compiler JSON presets and an LSP code action to extract shared helpers from duplicate diagnostics ([`daf54eb`](https://github.com/victor-software-house/kiban/commit/daf54eb4f6b5beec34cb459252c8ac61f8cdda70)).
- Share guard tags across 1 to 2 call hops during intent-drift checks.
  Add `arch/drift/impl-symmetry` for trait and interface impl peers and `arch/drift/error-cleanup` for error-path rollback and cleanup symmetry ([`bcfac1a`](https://github.com/victor-software-house/kiban/commit/bcfac1afdca5a8b5bef2742ee2e79fe366240a8d)).
- Add lazy LSP type fallback for clone extraction.
  Support `&mut` captures, tuple returns, `?` forwarding with outputs, and LSP rename queries ([`a1e3d7a`](https://github.com/victor-software-house/kiban/commit/a1e3d7af24cda7d4c4b55f3c3abccf5f885d8bb1)).
- Add built-in Python support via `Language::Python` and the `python` Cargo feature.
  This covers parsing, clone checks, module graphs, `__init__.py` exports, `pytest` tests, and drift checks ([`613ced4`](https://github.com/victor-software-house/kiban/commit/613ced4a21f9f95d961623e44ebd88b521e4180b)).
- Clean up output across refactor patches, matrices, Luau stubs, help text, and native lint rules ([`03d5d98`](https://github.com/victor-software-house/kiban/commit/03d5d98a905b4b2ae978f228148aa5efbb4bd225)):

  - Keep original line breaks and indent in helper bodies made by `kiban refactor`.
  - Add a blank line after an inserted cross-file import when non-import code follows.
  - Drop repeated file and folder paths from `rust/structure`, `code/structure`, and `rust/cargo-comments` messages.
  - Stop repeating the module path twice in `kiban arch --explain`.
  - Start native Rust, Nix, Shell, and Swift lint messages with lowercase text.
  - Trim trailing spaces in ASCII matrix rows and indent HTML matrix output with dark mode and a legend.
  - Indent `std.d.luau` fields with two spaces and strip stray backticks from CLI help lines.

## kiban [0.1.0-rc.9](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.8...v0.1.0-rc.9) - 2026-12-29

- Add the additive `rust-bok` feature with six native `rust/no-*` rules backed by declarative `bok::Defaults` defaults.
  Emit structured `ctl_core::document::Text` diagnostics across ANSI terminal, plain text, `--format markdown`, and JSON cache outputs.
  Adopt `bok 0.0.5`, `ctl-core 0.9.0-rc.25`, and `templates v0.0.265` ([`6aa83d1`](https://github.com/victor-software-house/kiban/commit/6aa83d1b6a000514207f7975aea2ed47ff3e8950)).

## kiban [0.1.0-rc.8](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.7...v0.1.0-rc.8) - 2026-12-29

- Tighten clone precision, graph checks, and helper extraction across Rust, TypeScript, Go, and dynamic grammars ([`0203d7f`](https://github.com/victor-software-house/kiban/commit/0203d7fef4be7046e2ecdd876f146582d329de34)):

  - Raise minified-file limits (`min_max_line_len = 200`, `min_avg_line_len = 160`, `max_whitespace_ratio = 0.10`) so dense source files stay scanned.
  - Map `.js`, `.mjs`, `.cjs`, and `.jsx` files to the built-in TypeScript grammars.
  - Check both ends and token weight on Tier-2 gapped clones (`stmt_weights`, cache v5).
  - Run the Tier-3 uncertain band check and index multi-line Rust `let_declaration` chains.
  - Skip barrel re-exports, raw-string line bloat, trivial `match` or `switch` tables, and cross-function top-level windows.
  - Add `skip_node_kinds` plus default import skips and Python class or operator support for dynamic grammars.
  - Track loop depth in `kiban refactor`, extract whole-function clones cleanly, and return one typed local output.
  - Parse multi-line TypeScript imports via syntax trees and cluster `outlier-call` on guard tags.
  - Skip inline Rust tests and Go library exports in dead-code checks, and filter non-database receivers in `paired-writes`.
  - Surface single-stem clashes without duplicates in `map` and `preflight`, and align `luau-api --examples` with active options.

## kiban [0.1.0-rc.7](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.6...v0.1.0-rc.7) - 2026-12-29

- Upgrade `bok` to `0.0.5` and clear pattern lint warnings across all crates.
  Move built-in LSP and adapter defaults to compile-time TOML, and parse config overrides with `serde` and `bok::Partial` ([`ae2f82a`](https://github.com/victor-software-house/kiban/commit/ae2f82aa1327ba872b3512c6d0a52ae679b839db)).

## kiban [0.1.0-rc.6](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.5...v0.1.0-rc.6) - 2026-12-28

- Derive `bok::EnumStr` for ten string enums and `bok::Defaults` for TOML config defaults.
  Drop runtime default TOML parsing in `kiban-arch`, scope `bok` features per crate, and bump `tree-sitter` to `0.27.3` ([`449f4f3`](https://github.com/victor-software-house/kiban/commit/449f4f3a2e167e5dfd51feb009c48673539687a8)).

## kiban [0.1.0-rc.5](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.4...v0.1.0-rc.5) - 2026-12-28

- Route Git calls through `kiban_core::git`, use `bok` enum and partial derives, and build pack tables with `quote` ([`eca3b85`](https://github.com/victor-software-house/kiban/commit/eca3b85dfabd9b6fe89c2e7ed0962560358c551e)).
- Clean old grammar staging dirs from past runs and bump `unixd-os` to `0.1.0-rc.3` ([`2023bc2`](https://github.com/victor-software-house/kiban/commit/2023bc2d883b71447f2d0b96146c20c4228c4d91)).

## kiban [0.1.0-rc.4](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.3...v0.1.0-rc.4) - 2026-12-28

- Improve clone groups, drift alerts, and preflight caller impact ([`bc891cb`](https://github.com/victor-software-house/kiban/commit/bc891cbb1ce5811bc35328e59e4e9caba2dc2a4e)):

  - Merge overlapping spans inside each file for Tier-2 and Tier-3 clones before counting hits.
  - Skip test files, usage-only tags, and common stdlib calls in `arch/drift/outlier-call` by default, with overrides in `.kiban/init.luau`.
  - Skip Rust `..base` struct updates and handle shorthand fields in `arch/drift/sibling-omission`.
  - Scope `kiban preflight` caller impact by language, export state, and symbol spread.
  - Keep `rust/no-passthrough-wrapper` active on module paths such as `std::str::from_utf8` while skipping bare primitive types.
- Add `kiban refactor extract-file` and lazy `kiban lsp` move actions.
  It moves top-level items to new or existing files.
  It splits imports, copies top headers, widens access, adds Rust `mod` lines, updates callers, and checks `kiban-arch` rules ([`13eb66b`](https://github.com/victor-software-house/kiban/commit/13eb66bddde59b4f82c6e9ad2f5d3423ab06c519)).
- Add opt-in dynamic Tree-sitter grammars.
  Users can load local shared libraries with SHA-256 pins, ABI checks, custom syntax rules, CLI flags, and `kiban lsp` trust checks ([`f75574f`](https://github.com/victor-software-house/kiban/commit/f75574f52ea7172cb94189da1be08076124503d9)).
- Add git co-change checks and migration guards with a `.kiban/cache/` pair cache.
  Expose `configure "history" { ... }` plus `kiban check` flags `--co-change`, `--no-co-change`, `--co-change-window`, `--migration-guard`, `--no-migration-guard`, and `--require-evidence` ([`eeec87e`](https://github.com/victor-software-house/kiban/commit/eeec87eb3fdf2e40db0f46ce94f7b77643a9d455)).
- Check suppression `task` links in root ignores, nested `.kibanignore` files, and inline `kiban-disable` lines.
  Read local YAML or JSON files with content-hash caching, CLI and env flags, live LSP refresh, and `kiban trust` gating for Phase-2 Luau hooks ([`05916b1`](https://github.com/victor-software-house/kiban/commit/05916b15bc7677563eb51008321c0a5b3ca26eb9)).
- Add nested `.kibanignore` walking with deepest-wins rules and `!` look-ahead.
  Audit `# reason:`, `# task:`, and `# on-unused:` comment tags, cache frames per folder, and share the stack across CLI and LSP ([`ed93a83`](https://github.com/victor-software-house/kiban/commit/ed93a83b8dc9ce0966dade08f1b620454b6f50c4)).
- Add offline `index.scip`, lookup table, and compiler JSON log reading.
  This supports `cargo`, `tsc`, `go`, and `custom` maps with hash checks and `--format sarif` ([`1d48ed3`](https://github.com/victor-software-house/kiban/commit/1d48ed35946ae0958d96ff8af8f40076dac6833c)).
- Add style-preserving import sorting and cycle-safe auto-import ranking.
  Wire both into `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`).
  Expose all knobs in `.kiban/init.luau` and via `--organize-imports`, `--import-groups`, and `--import-sort` ([`6511c93`](https://github.com/victor-software-house/kiban/commit/6511c9395c9b34d27e14ac2b2c9bae61939abf6f)).

## kiban [0.1.0-rc.3](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.2...v0.1.0-rc.3) - 2026-12-28

- Add 10 native Rust rules to `@std/rust` with full `configure` support.
  This covers all 11 remaining Rust rules from the shared template pack ([`b500349`](https://github.com/victor-software-house/kiban/commit/b500349b1d81c65753129ca66ef541039599da83)).

## kiban [0.1.0-rc.2](https://github.com/victor-software-house/kiban/compare/v0.1.0-rc.1...v0.1.0-rc.2) - 2026-12-27

- Upgrade `bok` to `0.0.4` and `ctl-core` to `0.9.0-rc.19` ([`dfa7da3`](https://github.com/victor-software-house/kiban/commit/dfa7da3317741f8bdc13f5bce946181024afb00f)).
- Replace `bon` with `bok` `0.0.3` on `Diagnostic` and `CheckOptions`, and upgrade `ctl-core` to `0.9.0-rc.18` ([`62da50b`](https://github.com/victor-software-house/kiban/commit/62da50bd6a06f5b99d8be77b0d6fbfd02f84ac1d)).

## kiban [0.1.0-rc.1](https://github.com/victor-software-house/kiban/compare/v0.0.4...v0.1.0-rc.1) - 2026-12-26

- Upgrade `ctl-core` to `0.9.0-rc.13`.
  Align skill tables and add CLI surface snapshots ([`b6636cd`](https://github.com/victor-software-house/kiban/commit/b6636cd5439a2df6fd2d95ef21189bc2baebbe71)).
- Cut release binary size by replacing `lsp-types` with small Language Server Protocol (LSP) 3.17 structs.
  Trim `regex-syntax` and `mlua` features, merge eight copied helpers, and add `kiban check-size` ([`8831aec`](https://github.com/victor-software-house/kiban/commit/8831aec9209607c620944047348eb236ff1c5258)).
- Add the `kiban-index` crate with file hashes, a fast search slab, and symbol tables ([`577ae9f`](https://github.com/victor-software-house/kiban/commit/577ae9fd62954a4a6448b522cd36a0ff324f273b)).

  Add full default statement lists for all nine grammars.
  Add compact 16-byte rule dispatch, bitset skips, `--timings`, and syntax-error breakers.

  Add ordered `ignore` rules, generated-file skips, inline disable ranges, rule `allow` lists, and count ratchets.
- Add five-space clone checks, prefix-sum windows, and three-tier baselines.
  Add `--baseline-from-ref`, `--changed` cross-file clones, and live cross-file LSP checks ([`c77901a`](https://github.com/victor-software-house/kiban/commit/c77901af530c22aad1f93365d1594d4e99b2b0e6)).
- Add `kiban-map` with PageRank repo maps, symbol clash checks, `kiban map`, and `kiban preflight` ([`b9c5a3f`](https://github.com/victor-software-house/kiban/commit/b9c5a3f6b14f15fca8a485d8f99a876c8f160537)).
- Add `kiban-stm` syntax matching, `EditPlan` diffs, `kiban search`, `kiban rewrite`, and lazy LSP code actions ([`28b2e92`](https://github.com/victor-software-house/kiban/commit/28b2e922b6fe98237c7970b54e8af9b36cf51104)).
- Add `kiban-arch`, `kiban arch`, cycle breakers, Cargo feature checks, containment, and `#L` anchor checks ([`013dd2a`](https://github.com/victor-software-house/kiban/commit/013dd2acd6040c45378856ba15601d70bb8eb1db)).
- Add clone extraction (`kiban refactor`) and a seven-tool MCP server (`kiban mcp --tools`).
  Add `--format ai` and local rule checks (`kiban ast`, `kiban test-rule`, `kiban luau-api`) ([`efaaf19`](https://github.com/victor-software-house/kiban/commit/efaaf1987cf3dd9761da00b2632b2483bc56ecd0)).
- Add outlier call-site grouping and resource drift checks.
  Add dead-code checks, unused-param fixes, and a repo health score ([`e30075f`](https://github.com/victor-software-house/kiban/commit/e30075f5f094be6e0de5d9dfa8abd3c7d7a53ce4)).
- Add the `kiban-lsp-client` bridge for warm sockets and stdio servers.
  Wire hover, reference, and diagnostic calls into CLI and LSP commands ([`6b63785`](https://github.com/victor-software-house/kiban/commit/6b637850b2051666a122435686f6185c005e7030)).
- Port all pattern rules for Rust, Shell, Nix, and Swift.
  Support `[test_files]` caps, polyglot `code/structure` limits, and strict error profiles (`repo { strict = true }` and `@std/strict-gates`).
  Provide `bon` builders and opt-in Cargo features for `kiban-core`, `kiban-syntax`, and `kiban-engine` ([`f5a2dd7`](https://github.com/victor-software-house/kiban/commit/f5a2dd7a4f2f12d55130cef45fdffa2138a4d9e1)).

## kiban [0.0.4](https://github.com/victor-software-house/kiban/compare/v0.0.3...v0.0.4) - 2026-12-23

### Changed

- Allow indented code blocks inside `ctl-core` `doc!`, `skill!`, and `topic!` macros under `rust/no-bare-multiline-string` ([`2750638`](https://github.com/victor-software-house/kiban/commit/2750638b223e2eb07c077639b8fae80959931728)).

### Breaking

- Move `kiban` to `ctl-core` `0.9.0-rc.9` with structured docs and native `kiban skill` topics (`packs`, `ide`).
  Pack `share/skills/kiban/SKILL.md` in release tarballs via `packslip`, and drop `skills/kiban/SKILL.md` ([`a8dcabd`](https://github.com/victor-software-house/kiban/commit/a8dcabd67ed25a930b33dbaaf5094e2b560cd298)).

## kiban [0.0.3](https://github.com/victor-software-house/kiban/compare/v0.0.2...v0.0.3) - 2026-12-21

- Upgrade `unixd-os` to `0.1.0-rc.2`.
  Reading a private file owned by another user now returns nothing ([`7d99c4a`](https://github.com/victor-software-house/kiban/commit/7d99c4adb3af354f8c07447219dfd0bc7dc1af48)).

## kiban [0.0.2](https://github.com/victor-software-house/kiban/compare/v0.0.1...v0.0.2) - 2026-12-18

- Use `ctl-core` 0.8.0, `unixd-os` 0.0.7, and `pm` pack discovery ([`2a80bc7`](https://github.com/victor-software-house/kiban/commit/2a80bc77063c7b9c7a5a9739873225b9da497de4)).

  - Run CLI parsing, `--usage-spec`, `completion`, `describe`, `skill`, and `mcp` through `ctl-core`.
  - Save `EvalCache` and `TrustStore` with `unixd-os` private modes, symlink checks, and file locks, and harden stdio servers.
  - Normalize `@`-prefixed pack dirs and read out-of-tree `pm` state pack roots when `pm.toml` exists.
- Upgrade `ctl-core` to `0.9.0-rc.7`.
  Check `.config/pm.toml` when finding `pm` packs.
  Load `.config/kiban.luau` and `.config/kiban/`.
  Search up to the repo root when `--dir` is not set ([`59a5703`](https://github.com/victor-software-house/kiban/commit/59a57030cd9bf1ba9cb930b8dc377aabbb9a780f)).

## kiban 0.0.1

- Ship the `kiban` CLI, Luau pack host, LSP server, usage spec, and skill ([`374338f`](https://github.com/victor-software-house/kiban/commit/374338fb7636dfd5091eb4b66c3b480b3661ce77)).
