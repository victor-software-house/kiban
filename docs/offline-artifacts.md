# Offline Index and Compiler Artifacts

`kiban` reads offline Source Code Intelligence Protocol (SCIP) `index.scip` files, symbol lookup tables, and compiler JSON logs with no live language server.
Offline reading stays off until set in `.kiban/init.luau` under `artifacts { ... }` or via CLI flags.

## Config in `.kiban/init.luau`

Set artifact paths, stale rules, and size caps in Phase 1:

```luau
artifacts {
  scip = { "index.scip", "crates/*/index.scip" },
  lookup_tables = { "target/symbols.lookup.json" },
  compiler_json = {
    {
      path = "target/cargo-check.json",
      format = "cargo",
      severity_map = { warning = "warn", note = "off" },
    },
    {
      path = "target/custom-lint.json",
      format = "custom",
      mapping = {
        path = "/location/file",
        line = "/location/line",
        col = "/location/col",
        code = "/rule",
        severity = "/level",
        message = "/message",
      },
      severity_map = { fatal = "error" },
    },
  },
  on_stale = "warn",
  on_missing = "warn",
  max_artifact_bytes = 134217728,
  trust_unverified_hashes = false,
}
```

You can also set these keys via `configure "artifacts" { ... }`.

## CLI Flags and Env Vars

Pass flags on `kiban check` or `kiban arch` to add paths or change stale rules for one run:

- `--scip <path>` (`KIBAN_SCIP`): repeatable `index.scip` path or glob.
- `--lookup-table <path>` (`KIBAN_LOOKUP_TABLE`): repeatable path or glob for a symbol lookup table.
- `--compiler-json <format>:<path>` (`KIBAN_COMPILER_JSON`): repeatable log where `<format>` is `cargo`, `tsc`, or `go`.
- `--on-stale-artifact <level>` (`KIBAN_ON_STALE_ARTIFACT`): `ignore`, `warn`, or `error`.
- `--on-missing-artifact <level>` (`KIBAN_ON_MISSING_ARTIFACT`): `ignore`, `warn`, or `error`.
- `--require-evidence` (`KIBAN_REQUIRE_EVIDENCE`): fail non-zero when any set artifact is stale or missing.

## Wire Reader and Disk Checks

`kiban-index` reads `index.scip` with a small wire reader and no protobuf crates.
Unknown tags skip cleanly.
Files larger than `max_artifact_bytes` (default `128 MiB`) fail before read.

Before merging a file into `EvidenceSource::ScipArtifact`, `kiban-index` checks disk state:

1. If `Document.text` or a `blake3` hash is set, it must match the file on disk.
   Every span must also fit in the file's lines.
2. When no hash is set, the file mtime must not be newer than the artifact.
   Every span must also fit in the file's lines.

Fresh files add refs and subtype edges to `kiban-index` and lift `kiban-arch` dead-code scores.
Hashless files lift dead-code scores only when `trust_unverified_hashes = true`.
Stale files stay at structural score and emit `kiban/stale-artifact` under `artifacts.on_stale`.

## Lookup Table JSON

Lookup tables use JSON (`version = 1`):

```json
{
  "version": 1,
  "documents": [
    {
      "relative_path": "src/service.rs",
      "blake3": "<optional 64-hex BLAKE3 digest>",
      "symbols": [
        {
          "symbol": "pkg/HttpService#",
          "display_name": "HttpService",
          "line": 12,
          "supertypes": ["pkg/Service#"]
        }
      ],
      "references": [
        { "symbol": "pkg/Service#", "line": 14 }
      ]
    }
  ]
}
```

## Compiler JSON, Baselines, and Output

Built-in readers map `cargo`, `tsc`, and `go` JSON logs.
The `custom` reader maps any JSON log with RFC 6901 pointers.
All loaded hits go through `ignore`, inline mutes, `.kiban/baseline.toml` (`[diagnostics]`), `.kiban/suppressions.toml`, and `--baseline-from-ref`.
They print in all formats, including Static Analysis Results Interchange Format (SARIF) via `--format sarif`.

Example `.kiban/baseline.toml` cap:

```toml
[diagnostics]
"src/lib.rs::compiler/cargo/dead_code" = 1
```
