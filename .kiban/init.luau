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
-- dynamic grammars land. S5 adds kiban-arch (boundaries, Kosaraju cycles,
-- DSM, containment, and #L anchor checks; measured 3,834,604 B gzip-9).
size_budget {
  compressed_max_bytes = 3950000,
  unpacked_max_bytes = 17500000,
  compression_level = 9,
  warn_ratio = 0.95,
}
