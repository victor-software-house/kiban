# Cross-File Extract to File

`kiban refactor extract-file` moves top-level items from one source file to a new or existing target file.
It builds one multi-file `EditPlan`.
The same planner backs the lazy `refactor.extract` code action in `kiban lsp`.

## CLI Usage

Preview diffs by default without writing to disk:

```sh
kiban refactor extract-file \
  --source src/http.ts \
  --symbol parseHeader \
  --target src/header.ts
```

Write all verified edits atomically (checks `BLAKE3` file hashes before writes):

```sh
kiban refactor extract-file \
  --source src/alpha.rs \
  --symbol helper \
  --target src/beta.rs \
  --apply
```

Available CLI flags:

- `--preserve-headers` / `--no-preserve-headers`: copy or skip top headers in new target files.
- `--reexport <never|public_only|always>`: control re-exports left in the source file.
- `--visibility-promotion <minimal|none>`: widen private shared items or block the move.
- `--update-callers` / `--no-update-callers`: rewrite or leave caller imports as-is.
- `--allow-boundary-violation` / `--enforce-boundaries <error|warn|ignore>`: control `kiban-arch` layer and cycle checks.
- `--allow-existing-target` / `--no-allow-existing-target`: allow or block moves into an existing file.
- `--lsp` / `--deep` / `--no-lsp`: use an external language server to check uses and raise confidence.

## Luau Config

Set defaults in `.kiban/init.luau` under `configure "refactor"` or `configure "refactor.extract_to_file"`:

```luau
configure "refactor" {
  extract_to_file = {
    preserve_headers = true,
    header_patterns = {
      go = { "^//go:build\\b", "^//\\s*\\+build\\b" },
    },
    reexport_at_origin = "never",
    visibility_promotion = "minimal",
    update_callers = true,
    enforce_boundaries = "error",
    allow_existing_target = true,
  },
}
```

## Steps

1. **Item selection:** finds each named item with its doc comments, attributes, and paired Rust `impl` blocks.
2. **Import splitting:** splits source imports into moved-only, shared, and kept-only groups.
   Drops imports that already exist in an existing target file.
3. **Header copy:** copies top license blocks, Software Package Data Exchange (SPDX) lines, build tags, shebangs, and pragmas into new files.
4. **Access and callers:** widens private shared items in `"minimal"` mode, or blocks in `"none"` mode.
   Adds missing Rust parent `mod` lines, source re-exports, and caller import updates.
5. **Layer guard:** checks the post-edit graph in `kiban-arch` for new layer, forbidden, protected, or cycle rules.
6. **Optional LSP check:** queries `textDocument/references` when an external language server runs.
   Raises confidence from `0.85` (`"tree-sitter"`) to `0.97` (`"tree-sitter+lsp"`).
