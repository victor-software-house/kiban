# Tasks

## 1. Config and CLI

- [x] 1.1 Add `grammars` config types (`search_paths`, `dynamic` entries with `library`, platform maps, `symbol`, `extensions`, `filenames`, `sha256`, `statement_containers`, `comment_prefixes`, `delimiter_kinds`, `ignore_node_kinds`, `on_missing`, `on_abi_mismatch`, `disable_dynamic`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults, target maps, and Luau overrides.
  - 2026-12-28 UTC: Added `GrammarsConfig` in [grammars.rs][grammars] and Luau bindings in [policy_builders.rs][policy-builders] and [sandbox.rs][sandbox].
    Ran `cargo test -p kiban-core -p kiban-luau` on a Linux devbox.
    Tests in [grammars/tests.rs][grammars-tests] and [sandbox/tests.rs][sandbox-tests] passed.
- [x] 1.2 Add CLI flags `--grammar-dir`, `--no-dynamic-grammars`, and `--on-missing-grammar` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` tests flag override order.
  - 2026-12-28 UTC: Added `DynamicGrammarArgs` in [grammars.rs][args-grammars] and wired it across six commands in [args.rs][args].
    Ran `cargo test -p kiban` on a Linux devbox.
    Flag and env override tests passed in [dynamic_grammars.rs][it-dynamic].

## 2. Loader, Hashes, and Profiles

- [x] 2.1 Build `DynamicGrammarRegistry` in `kiban-syntax` with platform dynamic loading, SHA-256 checks, symbol lookup, and Tree-sitter ABI range checks.
  Verify unit tests cover valid loads, missing files, bad hashes, missing symbols, and bad ABI versions.
  - 2026-12-28 UTC: Built `DynamicGrammarRegistry` in [dynamic.rs][dynamic], OS loader in [loader.rs][loader], and SHA-256 in [sha256.rs][sha256].
    Ran `cargo test -p kiban-syntax` on a Linux devbox.
    All 32 tests passed in [dynamic/tests.rs][dynamic-tests].
- [x] 2.2 Wire dynamic `LanguageId` entries and profiles into `kiban-syntax`, `kiban-index`, `kiban-duplicates`, `kiban-stm`, and `kiban ast`.
  Verify tests run AST dumps, inline disables, and clone checks on a dynamic grammar fixture.
  - 2026-12-28 UTC: Wired `LanguageId` across [lang.rs][lang], [entry.rs][index-entry], [extract.rs][dup-extract], [rewrite.rs][stm-rewrite], and [authoring.rs][authoring].
    End-to-end tests in [dynamic_grammars.rs][it-dynamic] passed on a Linux devbox.
    Snapshot [dynamic_sql_ast_dump.snap][ast-snap] covers AST dumps, inline disables, and clones.

## 3. Trust Gating and Size Gate

- [x] 3.1 Gate `DynamicGrammarRegistry` inside `kiban lsp` behind `TrustStore` while letting manual CLI runs load directly unless `--no-dynamic-grammars` is set.
  Verify LSP trust tests prove zero native loads happen before `kiban trust`.
  - 2026-12-28 UTC: Gated LSP grammar loads behind `TrustStore` in [trust.rs][lsp-trust] and [session.rs][lsp-session].
    Tests in [dynamic_grammars.rs][it-dynamic] proved zero native library opens happen before `kiban trust`.
- [ ] 3.2 Measure the compressed release binary delta after adding the dynamic loader.
  Verify gzip-9 growth stays within `5 KB` and total size stays under `3.5 MB`.
  - 2026-12-28 UTC: Measured stripped Linux release binary with `mise run check:size -- --json`.
    Size moved from `4,254,769 B` on base to `4,288,956 B` (`+34,187 B` gzip-9).
    The loader and SHA-256 add ~`4.2 KB` gzip-9; cross-crate wiring adds the rest.
    Total size exceeds `3.5 MB` because static grammar `.rodata` takes `9.99 MB` unpacked.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [dynamic-grammars.md][docs-dynamic], snapshots, and `.changeset/dynamic-tree-sitter-grammars.md`.
    Ran `format`, `lint`, `doc`, `test`, `test:doc`, `check:features`, `deny`, `deps`, and `specs` (`22/22`) on a Linux devbox.
    All passed with zero errors; `lint:prose` reported zero alerts on changed files.

[agents]: ../../../../AGENTS.md
[args]: ../../../../crates/cli/src/cli/args.rs
[args-grammars]: ../../../../crates/cli/src/cli/args/grammars.rs
[ast-snap]: ../../../../crates/cli/tests/it/snapshots/it__dynamic_grammars__dynamic_sql_ast_dump.snap
[authoring]: ../../../../crates/cli/src/commands/authoring.rs
[docs-dynamic]: ../../../../docs/dynamic-grammars.md
[dup-extract]: ../../../../crates/duplicates/src/extract.rs
[dynamic]: ../../../../crates/syntax/src/dynamic.rs
[dynamic-tests]: ../../../../crates/syntax/src/dynamic/tests.rs
[grammars]: ../../../../crates/core/src/plan/grammars.rs
[grammars-tests]: ../../../../crates/core/src/plan/grammars/tests.rs
[index-entry]: ../../../../crates/index/src/entry.rs
[it-dynamic]: ../../../../crates/cli/tests/it/dynamic_grammars.rs
[lang]: ../../../../crates/syntax/src/lang.rs
[loader]: ../../../../crates/syntax/src/dynamic/loader.rs
[lsp-session]: ../../../../crates/cli/src/lsp/session.rs
[lsp-trust]: ../../../../crates/cli/src/lsp/trust.rs
[policy-builders]: ../../../../crates/luau/src/sandbox/policy_builders.rs
[sandbox]: ../../../../crates/luau/src/sandbox.rs
[sandbox-tests]: ../../../../crates/luau/src/sandbox/tests.rs
[sha256]: ../../../../crates/syntax/src/dynamic/sha256.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
[stm-rewrite]: ../../../../crates/stm/src/rewrite.rs
