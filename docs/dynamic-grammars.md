# Dynamic Tree-sitter Grammars

`kiban` links nine static Tree-sitter grammars to stay small.
Teams working with extra languages can plug in local shared libraries at run time.
The loader uses direct OS calls with no network fetches and no extra crates.

## Configuration

Declare dynamic grammars inside `.kiban/init.luau` with `grammars { ... }` or `configure "grammars" { ... }`:

```luau
grammars {
  search_paths = { ".kiban/grammars" },
  on_missing = "warn",
  on_abi_mismatch = "error",
  disable_dynamic = false,
  dynamic = {
    sql = {
      library = {
        darwin_arm64 = "libtree_sitter_sql.dylib",
        linux_x64 = "libtree_sitter_sql.so",
      },
      symbol = "tree_sitter_sql",
      extensions = { "sql" },
      filenames = {},
      sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
      statement_containers = { "program", "statement" },
      comment_prefixes = { "--" },
      delimiter_kinds = { ",", ";" },
      ignore_node_kinds = { "comment" },
    },
  },
}
```

Each entry in `grammars.dynamic.<lang_id>` accepts these keys:

- `library`: an explicit path, a bare filename resolved inside `search_paths`, or a target map keyed by host (`darwin_arm64`, `linux_x64`, `linux_arm64`, `windows_x64`).
- `symbol`: exported C function name, defaulting to `tree_sitter_<lang_id>`.
- `extensions` and `filenames`: path match rules for files in that language.
- `sha256`: optional 64-character hex digest checked before opening the library.
- `statement_containers`, `comment_prefixes`, `delimiter_kinds`, and `ignore_node_kinds`: syntax profiles for clones, templates, indexing, and inline disables.

## Safety and Trust Checks

Before calling `dlopen` or `LoadLibraryW`, the loader runs three checks:

1. Resolve `library` from an explicit path or `search_paths`.
   `kiban` never scans the working folder unless listed.
2. Verify the `sha256` hash on disk when configured.
   A hash mismatch blocks loading before any native code runs.
3. Look up the C entry point, verify a non-null `TSLanguage` pointer, and check its ABI version against Tree-sitter's supported range.

A failed lookup or bad ABI unloads the library immediately and emits a diagnostic.
Validated handles stay open until process exit so language pointers remain valid across worker threads.

Shared libraries run native constructors on load.
Manual CLI commands (`kiban check`, `kiban ast`, `kiban test-rule`, `kiban search`, `kiban rewrite`) load configured grammars directly unless `--no-dynamic-grammars` is set.
Inside `kiban lsp`, untrusted repos skip all dynamic loads and emit `kiban/dynamic-grammar-untrusted` until `kiban trust` runs.
When a dynamic grammar is absent or blocked, configured external language servers still run as a fallback.

## CLI Flags and Environment Variables

CLI flags beat environment variables, which beat `.kiban/init.luau`:

- `--grammar-dir <DIR>` (`KIBAN_GRAMMAR_DIR`): prepend a local search folder (repeatable).
- `--no-dynamic-grammars`: disable dynamic grammar loading for the current run.
- `--on-missing-grammar <LEVEL>` (`KIBAN_ON_MISSING_GRAMMAR`): set missing-library severity (`ignore`, `warn`, or `error`).
