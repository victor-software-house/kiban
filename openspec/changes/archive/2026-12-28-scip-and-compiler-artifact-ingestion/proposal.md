# Proposal

## Motivation

Slice S1 in the [validation roadmap][roadmap] builds `kiban-index` with compact symbol and subtype tables.
Slice S7 adds reachability scores with honest coverage checks.
Offline CI builds often write `index.scip` files or compiler JSON logs (`cargo check --message-format=json`, Go build JSON, TypeScript JSON).
Those CI jobs rarely keep live language servers alive during lint checks.

Reading build outputs gives `kiban` exact references, subtype edges, and uniform reports with no LSP process.

## Changes

- Add a small wire reader for `index.scip` files in `kiban-index` to read documents, occurrences, symbols, and edges.
- Add readers for compiler lookup tables and compiler JSON logs (`cargo`, `tsc`, `go`, or custom maps).
- Merge fresh symbols, refs, and subtype edges into `kiban-index` after checking file hashes on disk.
- Raise reachability scores on covered files, and report stale or missing files via `on_stale` and `--require-evidence`.
- Expose all paths, formats, severity maps, size caps, and stale rules in `.kiban/init.luau` (`artifacts`) and CLI flags (`--scip`, `--compiler-json`, `--on-stale-artifact`).

## Capabilities

### New Capabilities

- `scip-artifact-ingestion`: Offline `index.scip`, lookup table, and compiler JSON reads with hash checks and score upgrades.

### Modified Capabilities

None.
Runs with no configured artifacts work the same way as before.

## Impact

- **Crates:** `kiban-core`, `kiban-index`, `kiban-arch`, `kiban-luau`, `kiban-engine`, and `kiban-cli`.
- **Binary size:** Adds under `12 KB` compressed with a hand-written wire reader and no protobuf crates.
- **Speed:** Offline CI gets exact refs and reports with no daemon startup wait.
- **Surfaces:** Updates [AGENTS.md][agents], [skill.rs][skill], CLI help, `CommandMeta`, `docs/`, rustdoc, and a `.changeset/` note.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
[skill]: ../../../../crates/cli/src/cli/skill.rs
