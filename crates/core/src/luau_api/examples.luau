-- Example .kiban/init.luau covering all configurable blocks.

repo {
  default_branch = "main",
  generated = { "**/generated/**" },
}

use { "@std/rust", "@std/shell" }
disable { "rust/print-macro" }

ignore {
  nested_enabled = true,
  nested_filename = ".kibanignore",
  { paths = { "fixtures/**" }, reason = "test fixtures", on_unused = "warn" },
}

sanity {
  max_per_rule_per_file = 20,
  max_total_per_file = 50,
}

task_queue {
  enabled = true,
  sources = { "tasks.yaml" },
  schema = {
    items_path = "tasks",
    id_field = "id",
    status_field = "status",
    criteria_field = "acceptance_criteria",
    open_statuses = { "open", "queued", "in_progress", "blocked" },
    closed_statuses = { "done", "closed", "cancelled", "wontfix" },
  },
  on_unknown_task = "error",
  on_closed_task = "error",
  on_missing_removal_criteria = "warn",
  require_task_for_rules = { "arch/*" },
  require_task_on_ignore = false,
  on_missing_source = "error",
}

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
      statement_containers = { "program", "statement" },
      comment_prefixes = { "--" },
      delimiter_kinds = { ",", ";" },
      ignore_node_kinds = { "comment" },
      skip_node_kinds = { "import_statement" },
    },
  },
}

size_budget {
  compressed_max_bytes = 3950000,
  unpacked_max_bytes = 12000000,
  compression_level = 9,
  warn_ratio = 0.90,
}

artifacts {
  scip = { "index.scip" },
  lookup_tables = { "target/symbols.lookup.json" },
  compiler_json = {
    {
      path = "target/cargo-check.json",
      format = "cargo",
      severity_map = { warning = "warn" },
    },
  },
  on_stale = "warn",
  on_missing = "warn",
  max_artifact_bytes = 134217728,
  trust_unverified_hashes = false,
}

configure "duplicates" {
  warn_tokens = 24,
  warn_lines = 5,
  tier3_min_sim = 0.75,
}

configure "refactor" {
  roi_multiplier = 1.75,
  max_total_params = 5,
  max_divergence_params = 3,
  best_effort = true,
  prune_dead_writes = true,
  extract_to_file = {
    preserve_headers = true,
    reexport_at_origin = "never",
    visibility_promotion = "minimal",
    update_callers = true,
    enforce_boundaries = "error",
    allow_existing_target = true,
  },
}

configure "architecture" {
  layers = {
    {
      name = "layers",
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

configure "history" {
  on_shallow_history = "warn",
  co_change = {
    enabled = true,
    severity = "warn",
    window_commits = 500,
    min_history_commits = 20,
    max_files_per_commit = 30,
    min_co_change_count = 5,
    min_confidence = 0.70,
    ignore_paths = { "Cargo.lock" },
    allow_pairs = {
      { a = "Cargo.toml", b = "README.md", reason = "independent edits" },
    },
  },
  migrations = {
    enabled = true,
    severity = "warn",
    heuristic_enabled = false,
    heuristic_window_commits = 50,
    min_migrated_sites = 3,
    max_remaining_report = 20,
    rules = {
      { from = "legacy_parse", to = "parse_v2", allow_remaining = 0, scope = "crates/**/*.rs" },
    },
  },
}

organize_imports {
  enabled = true,
  group_strategy = "preserve_blank_lines",
  sort_mode = "auto",
  default_sort_mode = "lex_insensitive",
  min_sort_confidence = 0.75,
  side_effect_boundary = true,
  merge_duplicates = true,
  remove_unused = false,
  auto_import = {
    prefer_direct_over_barrel = true,
    avoid_scc_cycles = true,
  },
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
