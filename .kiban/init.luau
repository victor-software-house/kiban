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

-- Static Tree-sitter parse tables take 9.95 MB of unpacked .rodata until
-- dynamic grammars land. S2 links kiban-index, three-tier clones, baselines,
-- and live cross-file LSP (+104 KB gzip-9 over S1).
size_budget {
  compressed_max_bytes = 3650000,
  unpacked_max_bytes = 17000000,
  compression_level = 9,
  warn_ratio = 0.95,
}
