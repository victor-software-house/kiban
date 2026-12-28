# Proposal

## Motivation

Finding clones is not enough when teams still extract helpers by hand or lose tokens on noisy tools.
Agents miscount lines and columns over raw text tools and lack a fast local loop to test custom rules.

The [roadmap][roadmap-adr] places cross-file anti-unification, a 7-tool symbolic Model Context Protocol (MCP) surface, and a Luau rule loop in slice S6.

## Changes

- Add cross-file concrete syntax tree (CST) anti-unification to `kiban-duplicates` over Tier 1/2/3 clone groups.
- Add an 8-bit 69-case dataflow table, dead-write pruning, and exit synthesis with six-way Rust `ReturnKind`.
- Add a leaf-compression return on investment (ROI) gate, cycle-free module placement, and `not_applicable_reason` reports emitting pure `EditPlan` diffs.
- Add `kiban refactor` to preview and apply anti-unification and `kiban-stm` edits through `EditPlan`.
- Expose seven symbolic MCP tools over `ctl-core`: `kiban_check`, `kiban_map`, `kiban_preflight`, `kiban_symbols`, `kiban_callers`, `kiban_architecture`, and `kiban_refactor`.
  Add disk `mtime` and hash checks, unified-diff previews, and deny-first hook masks.
- Add `--format ai` short output plus `kiban ast`, `kiban test-rule`, and `kiban luau-api`.
- Expose all ROI ratios, parameter caps, page sizes, token budgets, and tool masks in [.kiban/init.luau][kiban-init] and flags.

## Capabilities

### New Capabilities

- `anti-unification-refactor`: Cross-file CST anti-unification, 8-bit dataflow analysis, dead-write pruning, exit synthesis, ROI gating, and cycle-free placement emitting `EditPlan` diffs.
- `agent-mcp-surface`: Seven symbolic MCP tools over `ctl-core`, deny-first hook masks, `--format ai`, and the `kiban ast`, `kiban test-rule`, and `kiban luau-api` authoring loop.

### Modified Capabilities

None.

## Impact

- Extends `kiban-duplicates`, `kiban-luau`, `kiban-engine`, and `kiban-cli` using the `ctl-core` `mcp` feature in [Cargo.toml][cargo-toml].
- Adds `kiban refactor`, `kiban mcp`, `kiban ast`, `kiban test-rule`, `kiban luau-api`, and `--format ai`.
- Updates [skill.rs][cli-skill], `CommandMeta`, [AGENTS.md][agents-md], `docs/`, rustdoc, and `.changeset/` in lockstep under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
