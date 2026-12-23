# Tasks

## 1. Build `kiban-index` Crate

- [ ] 1.1 Add `crates/index` (`kiban-index`) in [Cargo.toml][cargo-toml] and build config-free `FileIndexEntry` with `BLAKE3` `content_hash`, `stub_hash`, and `dup_hash`.
  Verify unit tests show body-only edits keep `stub_hash` and comment-only edits keep both `stub_hash` and `dup_hash`.
- [ ] 1.2 Build the 6-layer syntax search slab with tunable n-gram bounds.
  Pack CamelCase humps and pairs, hump-prefix Bloom filter, hash-valley n-grams, container humps, 64-bit length bitset, and 184-byte Ukkonen bigram bitset.
  Verify prop tests show zero missed hits for exact, CamelCase, substring, and one-edit fuzzy queries.
- [ ] 1.3 Build hash-keyed symbol-to-file and direct-subtype tables with live update, delete, and `BLAKE3` disk cache.
  Verify live insert, edit, rename, and delete tests match fresh full-repo builds.

## 2. Finish Nine-Grammar Statement Containers

- [ ] 2.1 Fill out default `statement_containers` tables for all nine Tree-sitter grammars in [lang.rs][lang-rs] and [profile.rs][profile-rs], with `.kiban/init.luau` overrides.
  Verify fixture tests cover Nix `binding_set`, Rust `match_block`/`declaration_list`/`source_file`, and TypeScript/Go/Swift/Bash/Luau/TOML/YAML containers.

## 3. Zero-Alloc Dispatch and Circuit Breakers

- [ ] 3.1 Refactor `RuleEnum` in [rules.rs][rules-rs] to pass `assert_eq!(size_of::<RuleEnum>(), 16)`, add `NodeKindsBitset` skips, and use thread-local `RULE_BUCKETS`.
  Verify the size check builds, the debug diff oracle passes on all fixtures, and check speed improves.
- [ ] 3.2 Add `const TIMINGS: bool` timing, cached per-dir `dir -> ConfigId` lookups, and tunable per-rule and per-file sanity breakers.
  Verify tests cover nested `files`/`exclude_files` rules and breakers on broken syntax files.

## 4. Unified Ignore, Inline Mutes, and Ratchets

- [ ] 4.1 Build ordered `ignore` parsing in `kiban-luau` and `kiban-core` (rejecting old `exclude`) with `reason`, `task`, per-entry `on_unused`, and global `on_unused_ignore`/`on_missing_reason`.
  Verify matrix tests cover gitignore negation, per-entry overrides, missing reasons, and CLI flag order.
- [ ] 4.2 Build tunable generated-file and minified-file filters in `kiban-syntax` with `--generated` override.
  Verify fixture tests cover header markers, lockfiles, `.pb.go`, `.min.*`, and custom minified limits.
- [ ] 4.3 Upgrade [ignore.rs][ignore-rs] with interval-tree inline mute tags (`//`, `/* */`, `#`, `--`), exact rule match, `on_unused_disable`, safe token-gap autofix, and foreign-tag safety.
  Also add per-rule `allow` lists and `(file, rule, count)` ratchets (`--suppress-all`, `--prune-suppressions`).
  Verify CLI and LSP tests show zero drift and safe token-edge deletion.

## 5. Bundle Contract and Checks

- [ ] 5.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items in `kiban-index` and changed crates, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.

[agents-md]: ../../../AGENTS.md
[cargo-toml]: ../../../Cargo.toml
[ignore-rs]: ../../../crates/syntax/src/ignore.rs
[lang-rs]: ../../../crates/syntax/src/lang.rs
[profile-rs]: ../../../crates/duplicates/src/profile.rs
[rules-rs]: ../../../crates/engine/src/rules.rs
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
