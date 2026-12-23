# Tasks

## 1. Config and Parser

- [ ] 1.1 Add `ignore.nested_enabled`, `ignore.nested_filename`, `ignore.max_nested_depth`, `ignore.nested_on_unused`, `ignore.nested_on_missing_reason`, and `ignore.nested_metadata_keys` in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` passes config and default tests.
- [ ] 1.2 Add CLI flags `--nested-ignore`, `--no-nested-ignore`, `--nested-ignore-file`, and `--nested-ignore-max-depth` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` checks flag, env, and Luau override order.
- [ ] 1.3 Write the nested ignore file parser in `kiban-engine` for gitignore rules, `!` negation, and `# reason:`, `# task:`, and `# on-unused:` comment blocks with line spans.
  Verify unit tests cover blank-line resets, bad tags, and negation rules.

## 2. IgnoreStack and Audits

- [ ] 2.1 Build the `IgnoreStack` walker in `kiban-engine` with deepest-wins order, subtree scope, and safe negation look-ahead.
  Verify tests cover multi-level negation, sibling bounds, and depth caps.
- [ ] 2.2 Count hits per rule and emit `on_unused_ignore` and `on_missing_reason` errors on full runs while skipping out-of-scope folders on `--changed` runs.
  Verify tests check exact file, line, severity, and `# on-unused:` overrides.

## 3. Cache and LSP

- [ ] 3.1 Cache folder frames in `kiban-index` by `(folder_path, content_hash, parent_hash)` with subtree-only resets.
  Verify cache tests show sibling folders stay cached after one nested edit.
- [ ] 3.2 Hook `IgnoreStack` resets into `kiban lsp` file-change events and test CLI and LSP parity.
  Verify LSP tests update open buffers right after editing `.kibanignore`.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
