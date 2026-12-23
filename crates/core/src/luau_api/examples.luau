-- Example .kiban/init.luau covering all configurable blocks.

repo {
  default_branch = "main",
  generated = { "**/generated/**" },
}

use { "@std/rust", "@std/markdown" }
disable { "rust/print-macro" }

ignore {
  { paths = { "fixtures/**" }, reason = "test fixtures", on_unused = "warn" },
}

sanity {
  max_per_rule_per_file = 20,
  max_total_per_file = 50,
}

size_budget {
  compressed_max_bytes = 3950000,
  unpacked_max_bytes = 12000000,
  compression_level = 9,
  warn_ratio = 0.90,
}

configure "duplicates" {
  min_tokens = 30,
  min_statements = 4,
  near_miss_threshold = 0.80,
}

configure "refactor" {
  roi_multiplier = 1.75,
  max_total_params = 5,
  max_divergence_params = 3,
  best_effort = true,
  prune_dead_writes = true,
}

configure "arch" {
  boundaries = {
    {
      name = "layers",
      mode = "layers",
      layers = { "crates/core/**", "crates/engine/**", "crates/cli/**" },
    },
  },
}

configure "stm" {
  auto_parenthesize = true,
  min_confidence = 0.85,
}

configure "mcp" {
  tool_mask = "*",
  default_page_tokens = 1200,
}

rule "custom/no-raw-query" {
  lang = "rust",
  files = { "crates/**/*.rs" },
  pattern = "db.query($SQL)",
  severity = "error",
  message = "use parameterized query builder instead of db.query",
}

check "custom/lockfile" {
  globs = { "Cargo.toml" },
  tools = { "cargo" },
  cmd = { "cargo", "metadata", "--locked", "--no-deps" },
}

tool "custom-fmt" { bin = "rustfmt", globs = { "**/*.rs" } }
component "core" { path = "crates/core", use = { "@std/rust" } }
profile "ci" { format = "github", run = { "all" } }
overlay "strict" { run = { "custom/no-raw-query" } }
