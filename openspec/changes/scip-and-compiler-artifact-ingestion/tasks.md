# Tasks

## 1. Config and CLI

- [ ] 1.1 Add `artifacts` config types (`scip`, `lookup_tables`, `compiler_json`, `on_stale`, `on_missing`, `max_artifact_bytes`, `trust_unverified_hashes`, and field/severity maps) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and custom mapping errors.
- [ ] 1.2 Add CLI flags `--scip`, `--lookup-table`, `--compiler-json`, `--on-stale-artifact`, and `--on-missing-artifact` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` tests repeatable flags and override order.

## 2. Streaming Index and Lookup Readers

- [ ] 2.1 Build the zero-dep streaming protobuf wire reader for `index.scip` (`Document`, `Occurrence`, `SymbolInformation`, `Relationship`) in `kiban-index` enforcing `max_artifact_bytes`.
  Verify fixture tests decode sample `index.scip` files and skip unknown tags cleanly.
- [ ] 2.2 Build per-file freshness checks (hash, mtime, and line bounds) and merge fresh records into `kiban-index` as `EvidenceSource::ScipArtifact`.
  Verify tests show fresh files lift confidence scores while stale files trigger `on_stale` and `--require-evidence`.

## 3. Compiler JSON Readers and Size Gate

- [ ] 3.1 Build `cargo`, `tsc`, and `go` JSON readers plus `custom` JSON pointer maps in `kiban-engine`.
  Verify tests show loaded diagnostics obey ignores, inline disables, baselines, and Static Analysis Results Interchange Format (SARIF) output.
- [ ] 3.2 Measure the compressed release binary delta after adding the wire reader and JSON adapters.
  Verify gzip-9 growth stays within `12 KB` and total size stays under `3.5 MB`.

## 4. Bundle Contract and Docs

- [ ] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.

[agents]: ../../../AGENTS.md
[skill]: ../../../crates/cli/src/cli/skill.rs
