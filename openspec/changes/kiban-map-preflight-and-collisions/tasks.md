# Tasks

## 1. Build `kiban-map` and Personalized PageRank

- [x] 1.1 Add `crates/map` (`kiban-map`) in [Cargo.toml][cargo-toml].
  Build zero-dep Compressed Sparse Row (CSR) graphs and Personalized PageRank over `kiban-index` with `sqrt(num_refs)` computed once per symbol outside the definer loop.
  Verify unit tests check convergence, focus-file boosts, and definer-order stability.
  - Evidence: Added [graph.rs][graph-rs] and [graph-tests][graph-tests].
    Unit tests check convergence, focus boost, and definer order.
- [x] 1.2 Build binary-search token-capped skeleton output (`--tokens`), `--file-context <path>`, `--module-api <module>`, and the Shared Utility Hotspots view.
  Verify snapshot tests show token caps hold and `--file-context` prints only referenced cross-file APIs.
  - Evidence: Added [render.rs][render-rs] and [render-tests][render-tests].
    End-to-end tests live in [map-it][map-it].

## 2. Cross-Case Symbol and Signature Clash Detector

- [x] 2.1 Build cross-case name norm, tunable affix stripping and stopwords, `kiban-index` Ukkonen bigram lookup, and stem plus signature clash scores.
  Verify self-dogfood fixtures spot `parent_dir`, `is_test_path`/`is_test_file_path`, and `atomic_write`/`atomic_write_text` without flagging generic `new()` calls.
  - Evidence: Built [collisions.rs][collisions-rs] and [collisions-tests][collisions-tests].
    Fixtures verify all four helper pairs and stopword skips.

## 3. Sub-30 ms `kiban preflight` CLI Surface

- [x] 3.1 Build `kiban preflight` (`--target`, `--name`, `--signature`, `--snippet` / stdin, `--format text|json`).
  Include clash checks, optional snippet clone queries with shared-copy hints, declared and observed boundary previews, and blast-radius plus hoist hints.
  Verify end-to-end tests cover all four parts and warm-index benchmarks stay under `30 ms`.
  - Evidence: Built [preflight.rs][preflight-rs] and [preflight-tests][preflight-tests].
    End-to-end tests in [map-it][map-it] assert warm runs stay under `30 ms`.
- [x] 3.2 Wire `kiban map` and `kiban preflight` into [cli.rs][cli-rs] and [args.rs][args-rs], and expose all map, clash, and preflight knobs in `.kiban/init.luau`.
  Verify CLI flag values beat `.kiban/init.luau` values and defaults.
  - Evidence: Added [map-cmd][map-cmd] and [preflight-cmd][preflight-cmd] with [config.rs][config-rs] overrides.
    CLI flags override Luau config values.

## 4. Bundle Contract and Checks

- [x] 4.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items in `kiban-map`, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.
  - Evidence: Updated `SkillDoc`, snapshots, rustdoc, and [s3-changeset][s3-changeset].
    All workspace unit, integration, doc, and size gates pass.

[agents-md]: ../../../AGENTS.md
[args-rs]: ../../../crates/cli/src/cli/args.rs
[cargo-toml]: ../../../Cargo.toml
[cli-rs]: ../../../crates/cli/src/cli.rs
[collisions-rs]: ../../../crates/map/src/collisions.rs
[collisions-tests]: ../../../crates/map/src/collisions/tests.rs
[config-rs]: ../../../crates/map/src/config.rs
[graph-rs]: ../../../crates/map/src/graph.rs
[graph-tests]: ../../../crates/map/src/graph/tests.rs
[map-cmd]: ../../../crates/cli/src/commands/map.rs
[map-it]: ../../../crates/cli/tests/it/map_and_preflight.rs
[preflight-cmd]: ../../../crates/cli/src/commands/preflight.rs
[preflight-rs]: ../../../crates/map/src/preflight.rs
[preflight-tests]: ../../../crates/map/src/preflight/tests.rs
[render-rs]: ../../../crates/map/src/render.rs
[render-tests]: ../../../crates/map/src/render/tests.rs
[s3-changeset]: ../../../.changeset/s3-map-preflight-collisions.md
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
