# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `grammars` config types (`search_paths`, `dynamic` entries with `library`, platform maps, `symbol`, `extensions`, `filenames`, `sha256`, `statement_containers`, `comment_prefixes`, `delimiter_kinds`, `ignore_node_kinds`, `on_missing`, `on_abi_mismatch`, `disable_dynamic`) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults, target maps, and Luau overrides.
- [ ] 1.2 Add CLI flags `--grammar-dir`, `--no-dynamic-grammars`, and `--on-missing-grammar` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` tests flag override order.

## 2. Loader, Hashes, and Profiles

- [ ] 2.1 Build `DynamicGrammarRegistry` in `kiban-syntax` with platform dynamic loading, SHA-256 checks, symbol lookup, and Tree-sitter ABI range checks.
  Verify unit tests cover valid loads, missing files, bad hashes, missing symbols, and bad ABI versions.
- [ ] 2.2 Wire dynamic `LanguageId` entries and profiles into `kiban-syntax`, `kiban-index`, `kiban-duplicates`, `kiban-stm`, and `kiban ast`.
  Verify tests run AST dumps, inline disables, and clone checks on a dynamic grammar fixture.

## 3. Trust Gating and Size Gate

- [ ] 3.1 Gate `DynamicGrammarRegistry` inside `kiban lsp` behind `TrustStore` while letting manual CLI runs load directly unless `--no-dynamic-grammars` is set.
  Verify LSP trust tests prove zero native loads happen before `kiban trust`.
- [ ] 3.2 Measure the compressed release binary delta after adding the dynamic loader.
  Verify gzip-9 growth stays within `5 KB` and total size stays under `3.5 MB`.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
