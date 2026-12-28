# agent-mcp-surface Specification

## Purpose

Defines the symbolic Model Context Protocol (MCP) server tools (`kiban mcp`) and the interactive rule-authoring loop (`kiban ast`, `kiban test-rule`, `kiban luau-api`).

## Requirements

### Requirement: Seven-Tool Symbolic MCP Surface

`kiban mcp` SHALL expose `kiban_check`, `kiban_map`, `kiban_preflight`, `kiban_symbols`, `kiban_callers`, `kiban_architecture`, and `kiban_refactor` over `ctl-core`.
Tools SHALL accept symbolic `file + Symbol.Member` names and return unified diffs for edits.

#### Scenario: Symbolic caller lookup avoids line numbers

- **WHEN** a client calls `kiban_callers` with `path = "crates/core/src/plan.rs"` and `symbol = "Plan.validate"`
- **THEN** `kiban mcp` resolves the symbol via `kiban-index` and returns paged callers and outliers

#### Scenario: Refactor tool returns read-only unified diff

- **WHEN** a client calls `kiban_refactor` on an extractable clone cluster
- **THEN** `kiban mcp` returns an `EditPlan` with unified diffs and leaves disk files unchanged

### Requirement: Freshness Checks and Hook Tool Masks

`kiban mcp` SHALL check file `mtime` and content hashes before answering and enforce deny-first tool masks.

#### Scenario: Edited file refreshes index before reply

- **WHEN** a file changes on disk between two `kiban_check` calls
- **THEN** `kiban mcp` detects the new `mtime` and hash, updates `kiban-index`, and checks the new bytes

#### Scenario: Hook mask hides unlisted tools

- **WHEN** `kiban mcp` starts with `--tools "-*,kiban_preflight,kiban_symbols"`
- **THEN** tool discovery lists only those two tools and rejects calls to hidden tools

### Requirement: Concise AI Format and Rule-Authoring Loop

`kiban` SHALL provide `--format ai`, `kiban ast`, `kiban test-rule`, and `kiban luau-api`.
All token caps, page sizes, and sandbox limits SHALL accept overrides in `.kiban/init.luau` and flags.

#### Scenario: Rule runner tests inline code in sandbox

- **WHEN** a user runs `kiban test-rule .kiban/checks/no_raw_sql.luau --inline "db.query(x)"`
- **THEN** `kiban test-rule` runs the rule in the Phase-1 sandbox and reports spans and timing

#### Scenario: AST dump and Luau API stubs stay in sync

- **WHEN** a user runs `kiban ast sample.rs --lang rust` and `kiban luau-api --examples`
- **THEN** `kiban` prints the indented concrete syntax tree (CST) and matching `.d.luau` stubs
