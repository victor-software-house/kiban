repo {
  default_branch = "main",
  generated = {
    "crates/cli/tests/fixtures/**",
    "crates/core/src/pack/generated.rs",
  },
}

use {
  "@std/rust-workspace",
  "@std/workflows",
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
        "crates/arch | crates/map | crates/stm | crates/duplicates | crates/luau",
        "crates/index",
        "crates/syntax",
        "crates/core",
      },
      because = "Keep kiban crate dependencies strictly layered from core up to CLI.",
    },
  },
}

-- Static Tree-sitter parse tables take 9.95 MB of unpacked .rodata until
-- dynamic grammars land. S7 adds intent-drift outliers, resource symmetry,
-- dual-root reachability, and health scoring (measured 3,968,101 B gzip-9).
size_budget {
  compressed_max_bytes = 4050000,
  unpacked_max_bytes = 18000000,
  compression_level = 9,
  warn_ratio = 0.95,
}
