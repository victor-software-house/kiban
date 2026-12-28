# Design

## Context

The [validation roadmap][roadmap] queues offline `index.scip` and compiler artifact reading as follow-up F4 after `kiban-index` (S1) and reachability scoring (S7).
CI jobs often build code and emit `index.scip` or compiler JSON logs.
Reading those build files offline gives `kiban` exact symbol graphs and compiler diagnostics without spawning live language servers.

## Goals and Non-Goals

**Goals:**

- Decode `index.scip` files with a small hand-written wire reader and no protobuf runtime crates.
- Read compiler JSON logs (`cargo`, `go`, `tsc`, or custom JSON maps) into `kiban`'s unified baseline, ignore, and output pipeline.
- Check each file's freshness against disk before raising confidence, and report stale files via `on_stale` and `--require-evidence`.
- Expose every artifact path, format preset, severity map, freshness policy, and byte cap in `.kiban/init.luau` and CLI flags.

**Non-Goals:**

- Running compilers or indexers from inside `kiban`.
- Replacing live `kiban-lsp-client` sessions during interactive coding.

## Config Surface

Artifact reading stays off until configured in `.kiban/init.luau` under `artifacts` or via CLI flags:

- `artifacts.scip`: list of `index.scip` paths or globs; repeatable CLI flag `--scip <path>`.
- `artifacts.lookup_tables`: list of compact compiler symbol and subtype files; CLI flag `--lookup-table <path>`.
- `artifacts.compiler_json`: list of `{ path, format = "cargo" | "tsc" | "go" | "custom", mapping, severity_map }`; CLI flag `--compiler-json <format>:<path>`.
- `artifacts.on_stale` and `artifacts.on_missing`: `"warn" | "error" | "ignore"`, default `"warn"`; flags `--on-stale-artifact` and `--on-missing-artifact`.
- `artifacts.max_artifact_bytes`: memory cap, default `128 MB`.
- `artifacts.trust_unverified_hashes`: bool, default `false`, gating whether index records with no text hash can raise reachability confidence.

## Design

### Streaming Wire Reader

An `index.scip` file stores an `Index` message with `Document` records.
Each document has `relative_path`, optional `text`, `occurrences` (line span, symbol string, role flags), and `symbols` (`symbol` and `relationships` such as `is_implementation` and `is_type_definition`).

To stay under the `3.5 MB` binary cap in [AGENTS.md][agents], `kiban-index` uses a small streaming wire reader for varints (~250 lines of safe Rust).
The reader skips unknown field tags and hashes symbol strings straight into `kiban-index`'s 64-bit symbol and subtype tables.

### Freshness Checks and Index Overlay

Each loaded document goes through a freshness check before upgrading results:

1. If the document stores embedded `text` or a manifest hash, `kiban-index` compares its BLAKE3 hash to the file on disk.
2. When no hash is present, `kiban-index` compares file mtime to the artifact mtime and checks that every span fits inside the file's lines.

Fresh documents populate an overlay layer marked `EvidenceSource::ScipArtifact`.
That overlay raises cross-file reference accuracy and `kiban-arch` reachability confidence.
Stale documents stay at structural confidence (unless `trust_unverified_hashes = true`) and emit a notice under `artifacts.on_stale`.
With `--require-evidence`, any stale or missing configured artifact fails the run.

### Compiler JSON Readers

Compiler JSON readers parse line-delimited JSON or JSON arrays written by earlier build steps:

- Built-in presets map `cargo --message-format=json`, Go build/vet JSON, and TypeScript JSON into `kiban-core` diagnostics.
- Custom readers accept JSON pointer maps (`path`, `line`, `col`, `code`, `severity`, `message`) in `.kiban/init.luau`.

Loaded diagnostics flow through the same `ignore` rules, inline disables, baselines, `--baseline-from-ref`, and output formats (pretty, JSON, and Static Analysis Results Interchange Format (SARIF)).

## Risks and Trade-Offs

- **Huge index files:** Streaming one `Document` at a time keeps memory low, and `max_artifact_bytes` caps input size.
- **Stale files:** Hash and line-bound checks stop old build outputs from masking new bugs.

[agents]: ../../../../AGENTS.md
[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
