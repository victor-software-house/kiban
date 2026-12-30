# Staged Template Cutover Guide

`kiban` ships native rule checks for Rust, Shell, Nix, and Swift.
It also ships `rust/structure`, `code/structure`, and strict mode profiles.

## Stage 1: Turn On Native Rules in `.kiban/init.luau`

Keep your old linter files in place while you turn on native packs.

```luau
repo {
  default_branch = "main",
  strict = false,
}

use {
  "@std/rust-workspace",
  "@std/shell",
  "@std/nix",
  "@std/swift",
  "@std/mise",
  "@std/openspec",
}
```

Run `kiban check --format json` and compare hits with the old linter output.
Tune per-rule caps or globs in `.kiban/init.luau` when a repo needs them.

## Native `@std/rust` Hygiene Rules

`@std/rust` includes native checks for path depth, control-flow ladders, field projection, pass-through wrappers, import grouping, error formatting, and relative climbs.
It also includes checks for `bok` derives, declarative text macros and builders, and snapshot test assertions.
Every rule honors `disable`, `severity` (`"error"`, `"warn"`, or `"off"`), and `allow` patterns, plus rule-specific limits:

```luau
configure "rust/max-path-segments" { max_segments = 2 }
configure "rust/no-long-if-else-chain" { min_branches = 3, severity = "warn" }
configure "rust/no-collection-push-ladder" { min_calls = 4, severity = "warn" }
configure "rust/no-early-return-ladder" { warn_guards = 2, min_guards = 3 }
configure "rust/no-manual-field-projection" { warn_fields = 2, min_fields = 3 }
configure "rust/no-duplicate-serde-bok" {
  severity = "error",
  exempt_derives = { "JsonSchema", "schemars" },
  enum_serde_keys = { "rename_all", "rename", "alias", "try_from", "into" },
  variant_serde_keys = { "rename", "alias" },
}
configure "rust/no-bok-passthrough-method" {
  severity = "error",
  forwarded_methods = { "as_str", "parse_str" },
  exempt_methods = {},
}
configure "rust/no-repeated-bok-default" { min_fields = 4, severity = "warn" }
configure "rust/no-redundant-bok-default-option" { severity = "error" }
configure "rust/no-manual-enum-str-match" {
  min_variants = 3,
  as_str_methods = { "as_str", "as_wire", "as_key", "as_name", "to_str", "wire_name" },
  parse_methods = { "parse", "parse_str", "from_str", "from_wire", "from_key", "from_name", "try_from_str" },
}
configure "rust/no-manual-with-setter-ladder" { min_methods = 3, prefix = "with_" }
configure "rust/no-static-toml-lazylock" {
  severity = "warn",
  embed_parse_fns = { "toml::from_str", "serde_yaml::from_str", "serde_saphyr::from_str", "saphyr::from_str" },
}
configure "rust/no-format-in-text-dsl" {
  severity = "error",
  macros = { "text", "doc", "skill", "topic" },
  plain_fns = { "Text::plain" },
}
configure "rust/no-imperative-text-builder" {
  severity = "warn",
  constructors = { "Text::new", "Document::new", "List::bullets", "List::numbered" },
}
configure "rust/no-indoc-assert-eq" {
  severity = "warn",
  fixture_support_globs = { "**/test_support/**", "**/tests/it/common/**" },
}
```

Set `warn_guards = 0` or `warn_fields = 0` to keep only the error tier.

## Stage 2: Turn On Strict Mode

Turn advisory checks into errors once old hits are fixed or baselined.

```luau
repo {
  default_branch = "main",
  strict = true,
}
```

You can also add `"@std/strict-gates"` inside `use { ... }`.
Strict mode turns Tier-3 clones, outliers, groups, axis checks, dead code, and mute audits into errors.
Explicit per-rule settings in `.kiban/init.luau` still win over strict defaults.

## Stage 3: Drop Old Config Files in Shared Templates

Update the shared repo template to call `kiban check` once downstream repos pass.
Then drop `.ast-grep/rules`, `sgconfig.yml`, and `structure-baseline.toml` in one template update.
Keep template-managed files until the template moves, so drift checks stay green.

## Non-Rust Line and Folder Caps

Set file and folder caps for TypeScript, JavaScript, Go, Swift, Nix, Shell, and Luau with `code/structure`.

```luau
configure "code/structure" {
  warn_lines = 500,
  max_lines = 800,
  warn_dir_files = 8,
  max_dir_files = 12,
  languages = {
    swift = { warn_lines = 400, max_lines = 700 },
  },
  overrides = {
    { glob = "src/generated/**", max_lines = 0 },
  },
}
```
