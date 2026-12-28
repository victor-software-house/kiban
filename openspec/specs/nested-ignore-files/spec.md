# nested-ignore-files Specification

## Purpose

Walk nested ignore files in subfolders with metadata audits, caching, and live editor updates.

## Requirements

### Requirement: Configurable Nested Ignore Files

`kiban` SHALL find nested ignore files using the file name, toggle, and depth cap set in `.kiban/init.luau` and CLI flags.
By default, `kiban` SHALL look for `.kibanignore`.

#### Scenario: Custom nested ignore file name in config

- **WHEN** `.kiban/init.luau` sets `ignore.nested_filename = ".lintignore"` and `packages/api/.lintignore` excludes `generated/**`
- **THEN** `kiban check` reads `packages/api/.lintignore` and skips files under `packages/api/generated/`

#### Scenario: Turning off nested ignore walking by CLI flag

- **WHEN** a repo has `packages/api/.kibanignore` and the user runs `kiban check --no-nested-ignore`
- **THEN** `kiban` skips the nested file and uses only root `.kiban/init.luau` rules

### Requirement: Deepest-Wins Gitignore Order

`kiban` SHALL apply nested ignore rules with deepest-wins gitignore order so child rules override or negate parent and root rules inside that subtree.

#### Scenario: Child file negates a parent rule

- **WHEN** root `.kiban/init.luau` ignores `fixtures/**` and `fixtures/gold/.kibanignore` has `!valid.rs`
- **THEN** `kiban` checks `fixtures/gold/valid.rs` and still skips other files under `fixtures/`

#### Scenario: Nested rule stays inside its folder

- **WHEN** `crates/a/.kibanignore` ignores `*.tmp.rs` and `crates/b/sample.tmp.rs` exists
- **THEN** `kiban` skips `crates/a/sample.tmp.rs` and checks `crates/b/sample.tmp.rs`

### Requirement: Comment Tags and Unused-Rule Audits

`kiban` SHALL parse `# reason:`, `# task:`, and `# on-unused:` lines in nested ignore files and SHALL enforce `on_missing_reason` and `on_unused_ignore` with file and line spans.

#### Scenario: Missing reason fails under error mode

- **WHEN** `.kiban/init.luau` sets `on_missing_reason = "error"` and `pkg/.kibanignore` lists `legacy/*.ts` with no `# reason:` line
- **THEN** `kiban check` reports an error at `pkg/.kibanignore` on the line of `legacy/*.ts`

#### Scenario: Unused nested rule obeys local override

- **WHEN** `on_unused_ignore = "error"` is set and `pkg/.kibanignore` marks an unused rule with `# on-unused: warn`
- **THEN** `kiban check` emits a warning instead of an error for that rule

### Requirement: Subtree Cache Reset and CLI-LSP Parity

`kiban` SHALL share one `IgnoreStack` resolver across CLI commands and `kiban lsp`, and SHALL clear only the edited folder and its children on nested file edits.

#### Scenario: Editing a nested ignore file refreshes LSP

- **WHEN** a user adds a rule to `crates/a/.kibanignore` during a `kiban lsp` session
- **THEN** `kiban lsp` clears the frame for `crates/a` and updates open files under `crates/a` without re-parsing sibling crates

#### Scenario: CLI and LSP match on ignored files

- **WHEN** a path matches a rule in `crates/a/.kibanignore`
- **THEN** both `kiban check` and `kiban lsp` skip that path
