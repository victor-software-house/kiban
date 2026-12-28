configure "history" {
  on_shallow_history = "error",
  co_change = {
    enabled = true,
    severity = "error",
    window_commits = 300,
    min_history_commits = 15,
    max_files_per_commit = 20,
    min_co_change_count = 4,
    min_confidence = 0.75,
    decay_half_life_commits = 40,
    ignore_paths = {},
    allow_pairs = {
      { a = "Cargo.toml", b = "README.md", reason = "independent edits" },
    },
  },
  migrations = {
    enabled = true,
    severity = "warn",
    heuristic_enabled = true,
    heuristic_window_commits = 25,
    min_migrated_sites = 4,
    max_remaining_report = 12,
    rules = {
      {
        from = "legacy_parse",
        to = "parse_v2",
        allow_remaining = 1,
        scope = "src/**/*.rs",
        reason = "finish parser rollout",
      },
    },
  },
}
