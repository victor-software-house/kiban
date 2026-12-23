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

-- Static Tree-sitter parse tables account for 9.9 MB of unpacked .rodata until
-- dynamic grammars land; compressed size enforces the strict 3.5 MB cap.
size_budget {
  compressed_max_bytes = 3500000,
  unpacked_max_bytes = 17000000,
  compression_level = 9,
  warn_ratio = 0.95,
}
