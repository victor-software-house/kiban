# kiban: contributor and agent guidance

`kiban` is a public MIT Rust CLI and Language Server Protocol (LSP) server for repo rules, policies, and hooks.

## Core rules

1. **Public repo hygiene:** never name private repos, internal hosts, private caches, or private tools in tracked files, commits, or pull requests.
2. **Small binary:** keep release binaries within `.kiban/init.luau` `size_budget` (`<= 5.10 MB` compressed, `<= 20.5 MB` unpacked).
   Ban `tokio`, `reqwest`, `rustls`, `regorus`, and `wasmtime`.
   Pick hot-path crates by measuring release size and speed.
3. **Zero CLI and editor drift:** any check, ignore stack, or tool config that `kiban` owns runs the same way in `kiban check`, `kiban fix`, `kiban map`, and `kiban lsp`.
   Keep fixed repo-root configs in place when upstream LSPs take no `--config` flag (`tombi.toml`, `Cargo.toml`, `rustfmt.toml`, `clippy.toml`, `deny.toml`).
   See [nested-ignore.md](docs/nested-ignore.md) for the per-folder `.kibanignore` stack and subtree cache contract.
4. **Workspace trust in `kiban lsp`:** do not run repo `.kiban/checks/*.luau` hooks that use `proc` or `fs`, and do not open dynamic Tree-sitter shared libraries, until the repo is trusted.
5. **Two-phase Luau isolation:** Phase 1 runs in a pure sandbox (`10 ms` cap, no I/O) and emits a `Plan`.
   Phase 2 workers re-run compiled chunks under Phase 1, stop on check-ID drift, and bind runtime helpers only inside callbacks.
6. **Strict checks:** `kiban check` never edits or deletes tracked files.
   Stale entries, loose caps, entries at or below limit, and empty `.kiban/baseline.toml` files hard-fail unchanged.
   Opt in to strict error promotion with `repo { strict = true }` or `@std/strict-gates`.
   See [template-cutover.md](docs/template-cutover.md) for the staged template rollout.
7. **Configurable `@std/rust` rules:** every native Rust hygiene rule honors `disable`, `severity`, `allow`, and typed threshold overrides via `configure "rust/<rule>" { ... }`.
   Keep `crates/cli/src/cli/skill.rs`, `docs/`, and `openspec/specs/template-rule-parity/spec.md` in sync whenever pack rules or knobs change.
8. **Git co-change and migration guards:** history checks live in `kiban-arch` (`crates/arch/src/observed/history.rs`), configured through `configure "history" { ... }` in `kiban-core` and cached under `.kiban/cache/cochange-<hash>.bin`.
   Keep `crates/cli/src/cli/skill.rs` and [history-guards.md](docs/history-guards.md) aligned when adding flags or thresholds.
9. **Offline build artifacts:** `kiban-index` reads `index.scip` with a small wire reader and checks disk hashes before raising dead-code scores.
   `kiban-engine` reads `cargo`, `tsc`, `go`, and `custom` compiler JSON logs through ignores, inline mutes, baselines, and Static Analysis Results Interchange Format (SARIF) output.
   Keep `crates/cli/src/cli/skill.rs` and [offline-artifacts.md](docs/offline-artifacts.md) in sync when artifact flags or keys change.
10. **Cross-file `extract-to-file` parity:** `kiban refactor extract-file` and the lazy `refactor.extract` code action in `kiban lsp` share the same planner (`kiban-engine`), boundary simulation (`kiban-arch`), and `refactor.extract_to_file` config schema (`kiban-core`).
    Preview unified diffs by default and apply writes atomically only with `--apply` or explicit editor code-action resolution.
11. **Style-preserving import organization:** `kiban check`, `kiban fix`, and `kiban lsp` (`source.organizeImports`) share one pure `EditPlan` organizer in `kiban-engine` and cycle-safe auto-import ranking in `kiban-arch`.
    See [organize-imports.md](docs/organize-imports.md) for all `.kiban/init.luau` and CLI knobs.
12. **Task-queue suppression checks:** task manifest indexing and audits live in `kiban-engine` (`crates/engine/src/suppressions/task_queue.rs`), configured via `task_queue { ... }` in `kiban-core` and `kiban-luau`.
    Keep local manifest checks offline in CLI and LSP, gate Phase-2 `resolve` hooks behind `kiban trust` in `kiban lsp`, and update `crates/cli/src/cli/skill.rs` and [task-queue.md](docs/task-queue.md) in lockstep.
13. **Dynamic Tree-sitter grammars:** `kiban-syntax` loads local shared libraries (`crates/syntax/src/dynamic.rs`) with config in `crates/core/src/plan/grammars.rs`.
    Update `crates/cli/src/cli/skill.rs` and [dynamic-grammars.md](docs/dynamic-grammars.md) when keys, flags, or trust rules change.

## Releases

- Versioned in `Cargo.toml` and managed via changesets.
- Releases ship static archives for `linux-x64-musl`, `linux-arm64-musl`, and `darwin-arm64` with `packslip.sigstore.json`, usage specs, skills, and `luau-lsp` types.

## Writing

Use plain technical English in comments, diagnostics, docs, commits, and pull requests.
Start each Markdown sentence on its own line with no em-dashes and no emojis.
