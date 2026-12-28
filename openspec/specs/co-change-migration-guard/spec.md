# `co-change-migration-guard` Specification

## Purpose

Detect missing co-change partners, leftover migrated symbols, and shallow git history.

## Requirements

### Requirement: Bounded Git Co-Change Partner Checks

`kiban` SHALL read up to `window_commits` non-merge local git commits and SHALL skip commits over `max_files_per_commit`.
It SHALL flag edited files missing a partner that meets `min_co_change_count` and `min_confidence`.

#### Scenario: Missing high-confidence partner emits a report

- **WHEN** `src/schema.rs` and `docs/schema.md` changed together in `8` of `10` commits touching `src/schema.rs`, `min_co_change_count = 5`, `min_confidence = 0.70`, and a diff edits only `src/schema.rs`
- **THEN** `kiban check --changed` flags `docs/schema.md` with its `80%` coupling ratio

#### Scenario: Bulk refactor commit drops out of pairing

- **WHEN** a commit edits `45` files and `max_files_per_commit` is `30`
- **THEN** the co-change miner skips that commit so unrelated files do not pair up

### Requirement: Declarative and Heuristic Migration Guards

`kiban` SHALL flag partial symbol migrations using `history.migrations.rules` and optional heuristic scans, listing remaining call sites from `kiban-index`.

#### Scenario: Declarative rule flags remaining call sites

- **WHEN** `.kiban/init.luau` sets a migration from `legacy_parse` to `parse_v2` with `allow_remaining = 0` and two calls to `legacy_parse` remain in scope
- **THEN** `kiban check` emits an unfinished-migration report naming `parse_v2` and both sites

#### Scenario: Heuristic guard flags a partial diff migration

- **WHEN** `heuristic_enabled = true`, `min_migrated_sites = 3`, a diff changes three calls from `old_helper` to `new_helper`, and one `old_helper` call stays in the repo
- **THEN** `kiban check --changed` warns and lists the remaining `old_helper` site

### Requirement: Shallow-History Evidence Honesty

`kiban` SHALL check for shallow clones in git and histories shorter than `min_history_commits`.
It SHALL emit `on_shallow_history` and SHALL exit non-zero under `--require-evidence`.

#### Scenario: Shallow CI clone reports degraded coverage

- **WHEN** `kiban check --changed --co-change` runs on a shallow clone (`depth = 1`) with `on_shallow_history = "warn"`
- **THEN** `kiban` warns about degraded history instead of claiming full co-change coverage

#### Scenario: Strict CI fails on shallow history

- **WHEN** CI runs `kiban check --changed --co-change --require-evidence` on a shallow clone
- **THEN** `kiban` exits non-zero with a coverage-gap error

### Requirement: Full Config and Cached Pair Maps

`kiban` SHALL expose all windows, thresholds, decay values, pair exemptions, migration rules, and severities in `.kiban/init.luau` and CLI flags.
It SHALL cache mined pair maps by `HEAD` hash and config hash.

#### Scenario: Exempted pair suppresses the report

- **WHEN** `.kiban/init.luau` lists `{ a = "Cargo.toml", b = "README.md", reason = "independent edits" }` in `allow_pairs`
- **THEN** editing `Cargo.toml` without `README.md` emits no co-change report

#### Scenario: Unchanged HEAD reuses the cached map

- **WHEN** `kiban check --changed --co-change` runs twice at the same `HEAD` with unchanged config
- **THEN** the second run reads `.kiban/cache/` without running `git log` again
