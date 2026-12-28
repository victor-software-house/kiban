# Tasks

## 1. Build `kiban-index` Crate

- [x] 1.1 Add `crates/index` (`kiban-index`) in [Cargo.toml][cargo-toml] and build config-free `FileIndexEntry` with `BLAKE3` `content_hash`, `stub_hash`, and `dup_hash`.
  Verified via `crates/index/src/entry/tests.rs` (`body_only_edit_keeps_stub_hash_and_comment_edit_keeps_both`).
- [x] 1.2 Build the 6-layer syntax search slab with tunable n-gram bounds in [slab.rs][slab-rs].
  Packed humps, pairs, Bloom filter, valley n-grams, container humps, length bitset, and Ukkonen bigrams.
  Verified via `crates/index/src/slab/tests.rs` checking every substring (`len >= 3`).
- [x] 1.3 Build hash-keyed symbol-to-file and direct-subtype tables with live update, delete, and `BLAKE3` disk cache in [tables.rs][tables-rs].
  Verified via `crates/index/src/tables/tests.rs` (`live_upsert_rename_and_delete_match_fresh_build`).

## 2. Finish Nine-Grammar Statement Containers

- [x] 2.1 Fill out default `statement_containers` tables for all nine Tree-sitter grammars in [lang.rs][lang-rs] and [profile.rs][profile-rs], with `.kiban/init.luau` overrides.
  Verified across Rust, TypeScript, Go, Swift, Bash, Luau, Nix, TOML, and YAML container lists.

## 3. Zero-Alloc Dispatch and Circuit Breakers

- [x] 3.1 Refactor `RuleEnum` in [dispatch.rs][dispatch-rs] and [rules.rs][rules-rs] to enforce `assert!(size_of::<RuleEnum>() == 16)`, add `NodeKindsBitset` skips, and reuse thread-local `RULE_BUCKETS`.
  Verified via compile-time size assertion and debug diff oracle across all 214 integration tests.
- [x] 3.2 Add `const TIMINGS: bool` timing, cached per-dir `dir -> ConfigId` lookups, and tunable per-rule and per-file sanity breakers in [dispatch.rs][dispatch-rs].
  Verified via `crates/engine/src/rules/dispatch/tests.rs`.

## 4. Unified Ignore, Inline Mutes, and Ratchets

- [x] 4.1 Build ordered `ignore` parsing in [policy_builders.rs][policy-builders-rs] and [policy.rs][policy-rs] (rejecting legacy `exclude`) with `reason`, `task`, per-entry `on_unused`, and global `on_unused_ignore` and `on_missing_reason`.
  Verified via `crates/engine/src/ignore_eval/tests.rs` and `crates/cli/tests/it/index_and_ignore.rs`.
- [x] 4.2 Build tunable generated-file and minified-file filters in [generated.rs][generated-rs] with `--generated` override.
  Verified via `crates/syntax/src/generated/tests.rs` and `crates/cli/tests/it/index_and_ignore.rs`.
- [x] 4.3 Upgrade [ignore.rs][ignore-rs] with interval-tree inline mute tags (`//`, `/* */`, `#`, `--`), exact rule match, `on_unused_disable`, safe token-gap autofix, and foreign-tag safety.
  Added per-rule `allow` lists and `(file, rule, count)` ratchets (`--suppress-all`, `--prune-suppressions`) in [suppressions.rs][suppressions-rs].
  Verified via `crates/syntax/src/ignore/tests.rs`, `crates/engine/src/suppressions/tests.rs`, and `crates/cli/tests/it/index_and_ignore.rs`.

## 5. Bundle Contract and Checks

- [x] 5.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, single-source schema tests, rustdoc on public items in `kiban-index` and changed crates, and a `.changeset/` note.
  Verified `clippy`, unit and integration tests, doctests, `cargo doc`, `cargo deny`, and `kiban check-size` (`3,497,720` B gzip-9, under the `3,500,000` B cap).

[cargo-toml]: ../../../../Cargo.toml
[dispatch-rs]: ../../../../crates/engine/src/rules/dispatch.rs
[generated-rs]: ../../../../crates/syntax/src/generated.rs
[ignore-rs]: ../../../../crates/syntax/src/ignore.rs
[lang-rs]: ../../../../crates/syntax/src/lang.rs
[policy-builders-rs]: ../../../../crates/luau/src/sandbox/policy_builders.rs
[policy-rs]: ../../../../crates/core/src/plan/policy.rs
[profile-rs]: ../../../../crates/duplicates/src/profile.rs
[rules-rs]: ../../../../crates/engine/src/rules.rs
[skill-rs]: ../../../../crates/cli/src/cli/skill.rs
[slab-rs]: ../../../../crates/index/src/slab.rs
[suppressions-rs]: ../../../../crates/engine/src/suppressions.rs
[tables-rs]: ../../../../crates/index/src/tables.rs
