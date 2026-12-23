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
-- dynamic grammars land. S4 adds kiban-stm, EditPlan diffs, search/rewrite,
-- and lazy LSP codeAction/resolve (measured 3,738,745 B gzip-9).
size_budget {
  compressed_max_bytes = 3850000,
  unpacked_max_bytes = 17500000,
  compression_level = 9,
  warn_ratio = 0.95,
}
