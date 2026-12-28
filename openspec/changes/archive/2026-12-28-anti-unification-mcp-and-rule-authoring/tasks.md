# Tasks

## 1. Anti-Unification and Dataflow Engine

- [x] 1.1 Build Concrete Syntax Tree (CST) anti-unification in `kiban-duplicates` with local alpha-renaming, leak checks, and pure expression merging.
  Verify unit tests pass on exact, renamed, and leaking-local clones.
- [x] 1.2 Build the 8-bit 69-case dataflow table with `best_effort` parse recovery, `var_overridden` pruning, small exit types, and six-way Rust `ReturnKind`.
  Verify golden tests check variable classes, dead writes, early exits, and `ReturnKind`.
- [x] 1.3 Build leaf-ratio Return on Investment (ROI) gates, param caps, cycle-free module placement, `not_applicable_reason` codes, and `EditPlan` output.
  Verify multi-file `EditPlan` tests pass and read [.kiban/init.luau][kiban-init] overrides.

## 2. Symbolic MCP Surface and `--format ai`

- [x] 2.1 Wire `kiban mcp` over `ctl-core` with `kiban_check`, `kiban_map`, `kiban_preflight`, `kiban_symbols`, `kiban_callers`, `kiban_architecture`, and `kiban_refactor`.
  Support symbolic `file + Symbol.Member` lookups and token-based paging.
  Verify Model Context Protocol (MCP) tests check all seven schemas and symbolic lookups.
- [x] 2.2 Add disk `mtime` and BLAKE3 freshness checks, deny-first `--tools` and `mcp.tool_mask` rules, and `--format ai` output.
  Verify tests cover stale refreshes, masked-tool rejections, and token-bounded output.

## 3. Sandboxed Luau Rule-Authoring Loop

- [x] 3.1 Build `kiban ast <file|-> --lang <lang>` and `kiban test-rule` inside the Phase-1 Luau sandbox ([sandbox.rs][luau-sandbox]).
  Verify CLI tests run both inline snippets and fixture folders.
- [x] 3.2 Build `kiban luau-api [--examples]` emitting `.d.luau` stubs and curated examples from the active schema.
  Verify snapshot tests cover every configurable block.

## 4. CLI Wiring and Bundle Contract

- [x] 4.1 Wire `kiban refactor` (`--dry-run` default and `--apply`) and Language Server Protocol (LSP) code actions to `EditPlan`.
  Verify CLI and LSP tests emit identical diffs on shared fixtures.
- [x] 4.2 Update [skill.rs][cli-skill] (`SkillDoc`), `CommandMeta`, [AGENTS.md][agents-md], `docs/`, crate rustdoc, and `.changeset/` in lockstep.
  Verify `mise run verify`, `kiban skill`, and `kiban describe` pass under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[luau-sandbox]: ../../../../crates/luau/src/sandbox.rs
