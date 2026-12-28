# Design: Anti-Unification, Symbolic MCP, and Rule Authoring

## Overview

Slice S6 turns code checks into safe edits and crisp agent tools.
It ships three parts that share `kiban-core::EditPlan` and [.kiban/init.luau][kiban-init]:

1. Cross-file anti-unification in `kiban-duplicates` (`kiban refactor`).
2. A 7-tool symbolic Model Context Protocol (MCP) server in `kiban-cli` via `ctl-core` (`kiban mcp`) and `--format ai`.
3. A local rule-authoring loop (`kiban ast`, `kiban test-rule`, `kiban luau-api`).

Per the [roadmap][roadmap-adr], no threshold or limit is hardcoded.
Every ratio, parameter cap, page size, token budget, and tool mask ships sane defaults and accepts overrides in `.kiban/init.luau` and flags.

## Cross-File Anti-Unification Engine

Given a Tier 1, Tier 2, or Tier 3 clone cluster of `N >= 2` sites, `kiban-duplicates` computes a least general generalization over each concrete syntax tree (CST).

1. **CST alignment:**
   - Walk all `N` subtrees together and alpha-rename inner locals within each site.
   - Bind a divergence parameter `$p_k` only when every site binding is valid, passes side-effect checks, and leaks no inner local.
   - Unify pure equal subexpressions under configured algebraic rules before adding a new parameter.
2. **8-bit 69-case dataflow table:**
   - Compute an 8-bit mask per variable: `(data_flow_in, data_flow_out, always_assigned, declared, read_inside, written_inside, read_outside, written_outside)`.
   - Look up the 69 valid cases in a static table to pick `PassByValue`, `PassByMutRef`, `ReturnValue`, `LocalOnly`, or `Reject`.
   - Support `best_effort = true` so mid-edit syntax errors recover cleanly instead of aborting.
3. **Dead-write pruning (`var_overridden`):**
   - Scan control flow after the region for each output variable.
   - Drop any output that every path overwrites before its next read.
4. **Control-flow exit synthesis:**
   - Classify non-local exits (`return`, `break`, `continue`, `?`, error returns) in the region.
   - Pick the smallest exit type: `void` for uniform flow, `bool` for one early exit, or an `enum`/`int` switch for free `break`/`continue` targets.
   - Apply early-error elision (such as Go `if err != nil`) and six-way Rust `ReturnKind` (`VALUE`, `BOOL`, `OPTION_CONTROL_FLOW`, `OPTION_VALUE`, `RESULT`, `TRY_OPERATOR`).
5. **Leaf-compression return on investment (ROI) gate and placement:**
   - Check configurable bounds before proposing a helper: default `roi_multiplier * call_leaves < body_leaves` (`roi_multiplier = 1.75` across `N` sites), `max_total_params = 5`, and `max_divergence_params = 3`.
   - Place the helper in the lowest common non-cyclic module or crate that obeys `kiban-arch` layers.
   - When sites share a crate, default to the highest fan-in canonical copy module.
   - On rejection, emit a structured `not_applicable_reason` code and plain message.
6. **Pure `EditPlan` output:**
   - Render the helper, call-site edits, and imports into an immutable `EditPlan` with `expected_content_hash`, sorted byte edits, unified diffs, and confidence data.
   - Default runs print unified diffs; only `--apply` writes to disk.

## Seven-Tool Symbolic MCP Surface and `--format ai`

`kiban mcp` exposes seven tools over `ctl-core` (enabled in [Cargo.toml][cargo-toml]).
Every tool takes symbolic `path` and `Symbol.Member` names resolved via `kiban-index` so agents never count lines or columns.

| Tool | Role |
| --- | --- |
| `kiban_check` | Repo checks, active-file deep lint, `--changed`, `--baseline-from-ref`, and diff fixes. |
| `kiban_map` | PageRank map with `--tokens` cap, Shared Utility Hotspots, `file_context`, and `module_api`. |
| `kiban_preflight` | Pre-write name or signature collision, clone check, boundary preview, and blast radius. |
| `kiban_symbols` | 6-layer fuzzy and CamelCase search plus cross-crate duplicate stems. |
| `kiban_callers` | Symbolic `file + Symbol.Member` refs, outlier report, and token-based pages. |
| `kiban_architecture` | Boundaries, strongly connected component (SCC) breakers, Dependency Structure Matrix (DSM), containment, drift, and dead code. |
| `kiban_refactor` | `kiban-stm` search/replace and anti-unification `EditPlan` diff previews. |

- **Freshness checks:** Before answering or building edits, `kiban mcp` checks file `mtime` and BLAKE3 hashes and refreshes stale `kiban-index` entries.
- **Least-privilege hook masks:** `--tools <mask>` and `mcp.tool_mask` support deny-first lists like `"-*,kiban_map,kiban_preflight,kiban_symbols"` for read-only hooks.
- **`--format ai`:** Prints short, token-bounded text with relative paths, canonical-copy hints, and next steps.

## Sandboxed Luau Rule-Authoring Loop

Teams test custom `.kiban/checks/*.luau` and `kiban-stm` rules in milliseconds inside the Phase-1 sandbox ([sandbox.rs][luau-sandbox]):

- **`kiban ast <file|-> --lang <lang>`:** Prints an indented CST with node kinds, fields, byte spans, and leaf text.
- **`kiban test-rule <rule> [--fixture <dir> | --inline <code|->]`:** Runs a Luau or `kiban-stm` rule inside the `10 ms` sandbox against inline text or `expect-violation` and `expect-clean` fixtures.
- **`kiban luau-api [--examples]`:** Prints `.d.luau` type stubs for the active schema and runnable examples when `--examples` is set.

[cargo-toml]: ../../../../Cargo.toml
[kiban-init]: ../../../../.kiban/init.luau
[luau-sandbox]: ../../../../crates/luau/src/sandbox.rs
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
