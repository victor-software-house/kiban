# Tasks

## 1. Build `kiban-map` and Personalized PageRank

- [ ] 1.1 Add `crates/map` (`kiban-map`) in [Cargo.toml][cargo-toml].
  Build zero-dep Compressed Sparse Row (CSR) graphs and Personalized PageRank over `kiban-index` with `sqrt(num_refs)` computed once per symbol outside the definer loop.
  Verify unit tests check convergence, focus-file boosts, and definer-order stability.
- [ ] 1.2 Build binary-search token-capped skeleton output (`--tokens`), `--file-context <path>`, `--module-api <module>`, and the Shared Utility Hotspots view.
  Verify snapshot tests show token caps hold and `--file-context` prints only referenced cross-file APIs.

## 2. Cross-Case Symbol and Signature Clash Detector

- [ ] 2.1 Build cross-case name norm, tunable affix stripping and stopwords, `kiban-index` Ukkonen bigram lookup, and stem plus signature clash scores.
  Verify self-dogfood fixtures spot `parent_dir`, `is_test_path`/`is_test_file_path`, and `atomic_write`/`atomic_write_text` without flagging generic `new()` calls.

## 3. Sub-30 ms `kiban preflight` CLI Surface

- [ ] 3.1 Build `kiban preflight` (`--target`, `--name`, `--signature`, `--snippet` / stdin, `--format text|json`).
  Include clash checks, optional snippet clone queries with shared-copy hints, declared and observed boundary previews, and blast-radius plus hoist hints.
  Verify end-to-end tests cover all four parts and warm-index benchmarks stay under `30 ms`.
- [ ] 3.2 Wire `kiban map` and `kiban preflight` into [cli.rs][cli-rs] and [args.rs][args-rs], and expose all map, clash, and preflight knobs in `.kiban/init.luau`.
  Verify CLI flag values beat `.kiban/init.luau` values and defaults.

## 4. Bundle Contract and Checks

- [ ] 4.1 Update `SkillDoc` ([skill.rs][skill-rs]), `CommandMeta`, [AGENTS.md][agents-md], `docs/` pages, rustdoc on public items in `kiban-map`, and a `.changeset/` note.
  Verify `mise run verify` and the size gate pass cleanly.

[agents-md]: ../../../AGENTS.md
[args-rs]: ../../../crates/cli/src/cli/args.rs
[cargo-toml]: ../../../Cargo.toml
[cli-rs]: ../../../crates/cli/src/cli.rs
[skill-rs]: ../../../crates/cli/src/cli/skill.rs
