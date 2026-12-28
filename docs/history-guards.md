# Git Co-Change and Migration Guards

`kiban` reads local git history and `kiban-index` to catch two diff bugs that import graphs miss.
It flags edits that skip a tightly linked partner file.
It also flags partial symbol swaps that leave old calls behind.

## Config in `.kiban/init.luau`

Both guards default to off and `"warn"` level.
Set them inside `configure "history" { ... }`:

```luau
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
    decay_half_life_commits = 100,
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
      {
        from = "legacy_parse",
        to = "parse_v2",
        allow_remaining = 0,
        scope = "crates/**/*.rs",
        reason = "finish parser rollout",
      },
    },
  },
}
```

## CLI Flags and Order

CLI flags beat `KIBAN_*` env vars.
Env vars beat `.kiban/init.luau`.
Config values beat built-in defaults.

| Flag | Env var | Effect |
| :--- | :--- | :--- |
| `--co-change` | `KIBAN_CO_CHANGE` | Turn on co-change checks on diff runs. |
| `--no-co-change` | unbound | Force co-change checks off. |
| `--co-change-window <n>` | `KIBAN_CO_CHANGE_WINDOW` | Override `window_commits`. |
| `--migration-guard` | `KIBAN_MIGRATION_GUARD` | Turn on migration guards. |
| `--no-migration-guard` | unbound | Force migration guards off. |
| `--require-evidence` | `KIBAN_REQUIRE_EVIDENCE` | Fail when parse or history data is incomplete. |

## Caching and Shallow Clones

The miner streams `git log --no-merges --name-only -n <window_commits>` in one pass, skips commits over `max_files_per_commit` files, and writes sparse pair maps to `.kiban/cache/cochange-<hash>.bin`.
The cache key combines `HEAD` and the config hash, so repeat runs at the same `HEAD` skip `git log`.
Deleted files drop out.

On a shallow clone (`git rev-parse --is-shallow-repository`) or a repo under `min_history_commits`, `kiban` sets `EvidenceStatus::DegradedHistory`.
It then emits `arch/history/shallow` at `on_shallow_history`.
With `--require-evidence`, `kiban check` emits an `arch/evidence` error and exits non-zero.
