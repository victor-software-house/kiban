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
-- dynamic grammars land. S3 adds kiban-map, symbol clash checks, and
-- kiban preflight (+89 KB gzip-9 over S2; measured 3,676,405 B gzip-9).
size_budget {
  compressed_max_bytes = 3750000,
  unpacked_max_bytes = 17500000,
  compression_level = 9,
  warn_ratio = 0.95,
}
