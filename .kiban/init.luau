repo {
  default_branch = "main",
  generated = {
    "crates/cli/tests/fixtures/**",
    "crates/core/src/pack/generated.rs",
  },
}

use {
  "@std/rust-workspace",
  "@std/mise",
  "@std/openspec",
  "@std/shell",
}

configure "comments/no-history" {
  allow_patterns = { "Phase [12]" },
}

configure "architecture" {
  cycle_severity = "warn",
  layers = {
    {
      name = "kiban-crate-layers",
      layers = {
        "crates/cli",
        "crates/engine",
        "crates/arch | crates/map | crates/stm | crates/duplicates | crates/lsp-client | crates/luau",
        "crates/index",
        "crates/syntax",
        "crates/core",
      },
      because = "Keep kiban crate dependencies strictly layered from core up to CLI.",
    },
  },
}

-- Nine built-in Tree-sitter parse tables take ~10 MB of unpacked .rodata.
-- Follow-ups F1-F7 (nested ignores, extract-to-file, organize-imports, SCIP
-- artifacts, dynamic grammar loader, task queue, git history guards) measure
-- ~4.52 MB gzip-9 and ~18.13 MB unpacked on Linux x86_64.
size_budget {
  compressed_max_bytes = 4650000,
  unpacked_max_bytes = 19000000,
  compression_level = 9,
  warn_ratio = 0.95,
}
