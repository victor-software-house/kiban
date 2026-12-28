# Tasks

## 1. Config and CLI

- [x] 1.1 Add `artifacts` config types (`scip`, `lookup_tables`, `compiler_json`, `on_stale`, `on_missing`, `max_artifact_bytes`, `trust_unverified_hashes`, and field/severity maps) in `kiban-core` and `kiban-luau`.
  Verify `cargo test -p kiban-core -p kiban-luau` checks defaults and custom mapping errors.
  - 2026-12-28 UTC: Added [artifacts.rs][core-artifacts] and [artifacts_builder.rs][luau-artifacts].
    `MISE_ENV=ci mise run test` passed all `kiban-core` and `kiban-luau` default, merge, and mapping validation tests.
- [x] 1.2 Add CLI flags `--scip`, `--lookup-table`, `--compiler-json`, `--on-stale-artifact`, and `--on-missing-artifact` in `kiban-cli` with `ctl-core` env bindings.
  Verify `cargo test -p kiban-cli` tests repeatable flags and override order.
  - 2026-12-28 UTC: Added `ArtifactArgs` in [args.rs][cli-args], `--require-evidence` on `check`, and `KIBAN_*` env bindings.
    `MISE_ENV=ci mise run test` passed all `kiban` CLI unit and integration tests.

## 2. Streaming Index and Lookup Readers

- [x] 2.1 Build the zero-dep streaming protobuf wire reader for `index.scip` (`Document`, `Occurrence`, `SymbolInformation`, `Relationship`) in `kiban-index` enforcing `max_artifact_bytes`.
  Verify fixture tests decode sample `index.scip` files and skip unknown tags cleanly.
  - 2026-12-28 UTC: Added zero-dependency streaming reader in [scip.rs][index-scip] and [wire.rs][index-wire].
    Fixture tests pass for clean files, unknown tags, and byte-cap errors.
- [x] 2.2 Build per-file freshness checks (hash, mtime, and line bounds) and merge fresh records into `kiban-index` as `EvidenceSource::ScipArtifact`.
  Verify tests show fresh files lift confidence scores while stale files trigger `on_stale` and `--require-evidence`.
  - 2026-12-28 UTC: Added [freshness.rs][index-freshness], [lookup.rs][index-lookup], [artifacts.rs][index-artifacts], and overlay scoring in [reachability.rs][arch-reach].
    Tests confirm fresh files lift confidence while stale files trigger `on_stale` and `--require-evidence`.

## 3. Compiler JSON Readers and Size Gate

- [x] 3.1 Build `cargo`, `tsc`, and `go` JSON readers plus `custom` JSON pointer maps in `kiban-engine`.
  Verify tests show loaded diagnostics obey ignores, inline disables, baselines, and Static Analysis Results Interchange Format (SARIF) output.
  - 2026-12-28 UTC: Added [compiler_json.rs][engine-compiler], [artifacts.rs][engine-artifacts], `[diagnostics]` in [limits.rs][engine-limits], and SARIF 2.1.0 output in [diagnostic.rs][core-diag].
    Engine and CLI tests pass.
- [ ] 3.2 Measure the compressed release binary delta after adding the wire reader and JSON adapters.
  Verify gzip-9 growth stays within `12 KB` and total size stays under `3.5 MB`.
  - 2026-12-28 UTC: `mise run check:size -- --json` passed (`4,227,812 B` vs `4,250,000 B` cap).
    Baseline `HEAD` was `4,173,541 B` (static grammars).
    `kiban-index` wire reader adds ~`3.7 KB` gzip-9; full change adds `+54,271 B` gzip-9.

## 4. Bundle Contract and Docs

- [x] 4.1 Update `SkillDoc` in [skill.rs][skill], `CommandMeta`, [AGENTS.md][agents], `docs/`, rustdoc, and add a `.changeset/` note in lockstep.
  Verify `mise run verify` and `mise run specs` pass with zero warnings.
  - 2026-12-28 UTC: Updated [skill.rs][skill], [AGENTS.md][agents], [offline-artifacts.md][doc-offline], rustdoc, and `.changeset/scip-and-compiler-artifacts.md`.
    All checks (`format`, `lint`, `test`, `test:doc`, `doc`, `check:features`, `check:versions`, `check:structure`, `deny`, `deps`, `lint:*`, `codegen:check`, `specs`, `specs:budget`) passed on a Linux devbox.

[agents]: ../../../../AGENTS.md
[arch-reach]: ../../../../crates/arch/src/reachability.rs
[cli-args]: ../../../../crates/cli/src/cli/args.rs
[core-artifacts]: ../../../../crates/core/src/plan/artifacts.rs
[core-diag]: ../../../../crates/core/src/diagnostic.rs
[doc-offline]: ../../../../docs/offline-artifacts.md
[engine-artifacts]: ../../../../crates/engine/src/artifacts.rs
[engine-compiler]: ../../../../crates/engine/src/artifacts/compiler_json.rs
[engine-limits]: ../../../../crates/engine/src/structure/limits.rs
[index-artifacts]: ../../../../crates/index/src/artifacts.rs
[index-freshness]: ../../../../crates/index/src/artifacts/freshness.rs
[index-lookup]: ../../../../crates/index/src/artifacts/lookup.rs
[index-scip]: ../../../../crates/index/src/scip.rs
[index-wire]: ../../../../crates/index/src/scip/wire.rs
[luau-artifacts]: ../../../../crates/luau/src/sandbox/artifacts_builder.rs
[skill]: ../../../../crates/cli/src/cli/skill.rs
