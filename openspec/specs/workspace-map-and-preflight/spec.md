# `workspace-map-and-preflight` Specification

## Purpose

Defines `kiban map` (PageRank symbol maps, shared helper hotspots, and cross-module name collision checks) and sub-30 ms `kiban preflight` blast-radius reports.

## Requirements

### Requirement: Zero-dep Personalized PageRank repo map

`kiban map` SHALL rank repo files and decls using Compressed Sparse Row (CSR) Personalized PageRank over `kiban-index` with no external graph crates.
The scale factor `sqrt(num_refs)` SHALL be computed once per symbol outside the definer loop.
All weight rules, damping factors, step caps, and default token caps SHALL be tunable in `.kiban/init.luau` and CLI flags.

#### Scenario: Focus files boost linked symbols in map

- **WHEN** a user runs `kiban map --focus crates/engine/src/rules.rs --tokens 1024`.
- **THEN** decls referenced by or tied to `rules.rs` rank above unrelated modules and total output stays within `1024` tokens.

#### Scenario: Multi-definer weight stays stable across loop order

- **WHEN** a symbol has three defining files and ten calling files.
- **THEN** each definer edge gets the same `sqrt(10)` scale no matter the definer loop order.

### Requirement: File-context, module-API, and Shared Utility Hotspots views

`kiban map` SHALL support `--file-context <path>` to print only cross-file decls used by `<path>`.
It SHALL support `--module-api <module>` to print exported decls for one module.
Maps SHALL include a tunable Shared Utility Hotspots section listing high-fan-in helpers and cross-crate stem clashes.

#### Scenario: File context skips unused repo symbols

- **WHEN** a user runs `kiban map --file-context src/handler.rs`.
- **THEN** the output shows signatures of cross-file items used by `src/handler.rs` and skips unused files.

#### Scenario: Shared Utility Hotspots lists high-fan-in helpers

- **WHEN** `kiban map` renders a multi-crate repo with shared helper functions.
- **THEN** the hotspots section lists top fan-in helpers with their defining module and caller count.

### Requirement: Cross-case symbol and signature clash checks

`kiban-map` SHALL split names across `camelCase`, `PascalCase`, `snake_case`, and `kebab-case`, strip tunable affixes, and score hits by stem overlap, Ukkonen bigrams, and signature arity.
Clash limits, affix lists, stopwords, and `allow` entries SHALL be tunable in `.kiban/init.luau` and CLI flags.

#### Scenario: Cross-case helper clash spotted across crates

- **WHEN** one crate defines `validateToken(token, audience)` and another defines `validate_token(tok, aud)`.
- **THEN** the check flags the cross-case copy with both sites and the overlap score.

#### Scenario: Allowed or stopword names stay silent

- **WHEN** two unrelated modules each define `new()` or a symbol listed in `collisions.allow`.
- **THEN** the check does not flag them as a helper clash.

### Requirement: Sub-30 ms `kiban preflight` gate

`kiban preflight` SHALL accept `--target <path> --name <ident>` with optional `--signature` and `--snippet` (or stdin).
It SHALL return symbol clashes, snippet clone hits with shared-copy hints, declared and observed boundary previews, and blast-radius reports.
On a warm `kiban-index`, `kiban preflight` SHALL target under `30 ms` and emit both plain text and JSON output.

#### Scenario: Preflight stops helper rewrite before coding

- **WHEN** a writer runs `kiban preflight --target crates/engine/src/new.rs --name atomic_write_file`.
- **THEN** `kiban preflight` shows the existing `atomic_write` helper, its home crate, and its caller count in under `30 ms` on a warm index.

#### Scenario: Preflight warns on new dir edges and shows blast radius

- **WHEN** `kiban preflight` checks an edit to an existing helper or a snippet that adds a dir-to-dir import unseen in the repo.
- **THEN** output lists direct and indirect callers, hit test files, and an observed-boundary notice.
