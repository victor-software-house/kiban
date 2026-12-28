# clone-detection Specification

## Purpose

Defines three-tier clone detection (exact, parameterized, and gapped near-miss), structural shape baselines with Dice tiebreaking, and `--baseline-from-ref` regression gating.

## Requirements

### Requirement: Five-space normalization and algebraic norm rules

`kiban-duplicates` SHALL map names into five Scope-Partitioned Parameterized Syntax Tree (SPST) lexical spaces (`Value`, `Member`, `Label`, `Type`, `SelfName`).
It SHALL apply `O(N)` Baker renaming closed on the lowest common ancestor for `Value` while keeping callees and ops by default.

Configured commutative ops and mirrored relational ops SHALL normalize before hashing.
All spaces, op sets, and skeleton modes SHALL be tunable in `.kiban/init.luau`.

#### Scenario: Distinct callees stay apart by default

- **WHEN** two blocks call `encode_json(user)` and `decode_json(item)` with the same local shape.
- **THEN** `kiban-duplicates` keeps their hashes distinct unless structural-skeleton mode is turned on.

#### Scenario: Commutative and mirrored exprs match

- **WHEN** one function writes `a + b < limit` and another writes `limit > y + x`.
- **THEN** algebraic norm rules and Baker renaming produce hashes that match for both subtrees.

### Requirement: Language noise guards and unlimited prefix-sum windows

`kiban-duplicates` SHALL give zero weight to delimiter leaves and compute `O(N)` prefix-sum token-weight windows without fixed `12`-statement or `256`-container caps.
Default noise guards SHALL disable sibling statement windows inside class or trait member lists.
For Swift, guards SHALL skip bodyless stored or protocol props, ignore `.swiftinterface` files, and split dual-label params.

#### Scenario: Large block over 256 statements gets checked

- **WHEN** a file contains a 300-statement block with a copied 20-statement run.
- **THEN** Tier-1 prefix-sum checks spot the full 20-statement clone without cutting it short.

#### Scenario: Swift stored props and dual labels obey noise guards

- **WHEN** two Swift structs declare bodyless stored props or functions with distinct external arg labels.
- **THEN** stored props stay out of clone hits and distinct external arg labels do not merge.

### Requirement: Tier-2 gapped chains and Tier-3 near-miss checks

`kiban-duplicates` SHALL link Tier-1 hits across bounded statement or line gaps while keeping cross-gap variable bijection parity.
For Tier-3 near-miss and reordered clones, it SHALL apply rarest-first prefix filters and positional bounds.

It SHALL run tri-state triage with AST checks on borderline pairs.
It SHALL also apply boilerplate filters and maximum spanning tree (MST) grouping.

#### Scenario: One added log line matches as a Tier-2 gapped clone

- **WHEN** a copied function adds one log line inside a matching block within `max_gap_stmts`.
- **THEN** Tier-2 chaining reports one gapped clone with checked cross-gap variable bijection.

#### Scenario: Reordered statements match as a Tier-3 clone

- **WHEN** a copied helper reorders unrelated statements while staying above `tier3_min_sim`.
- **THEN** Tier-3 positional filters and tri-state triage report the near-miss clone group.

### Requirement: Shared-copy hint for clone groups

Every clone group SHALL include a ranked canonical-copy hint.
Ranking SHALL use tunable weights for exported status, shared module home, and incoming caller fan-in.

#### Scenario: Canonical-copy hint picks the shared helper

- **WHEN** an exported shared crate with high caller fan-in and a private leaf module both define a copied function.
- **THEN** the clone hit names the exported shared copy as the recommended helper.

#### Scenario: Custom weights change canonical ranking

- **WHEN** `.kiban/init.luau` changes `duplicates.canonical_weights` to favor a core module.
- **THEN** canonical-copy ranking follows those configured weights.

### Requirement: Three-tier structural baselines with Dice tiebreaks

Baseline checks SHALL try Tier-1 `exact`, Tier-2 `shift_tolerant`, and Tier-3 `structural` hashes in order.
Tier-3 SHALL use rule ID, enclosing scope, depth-2 AST-shape hash, and an extract file-drop sub-tier.
Ties SHALL break via a 5-signal Dice and longest common subsequence (LCS) cascade with tunable floor and weights.

#### Scenario: Line shift and move keep a baseline match

- **WHEN** a baselined hit shifts down 15 lines after edits above it or moves inside a refactored function.
- **THEN** Tier-2 or Tier-3 matching keeps the baseline hit without flagging a fake new error.

#### Scenario: Tied Tier-2 hits resolve via Dice-LCS

- **WHEN** two baseline rows match a hit at Tier 2 with distinct nearby context lines.
- **THEN** the 5-signal Dice-LCS cascade picks the higher-score row every time.

### Requirement: Zero-file PR gating via `--baseline-from-ref`

`kiban check --baseline-from-ref <git-ref>` SHALL gate PR drift against `<git-ref>` with no committed baseline file.
Any temp detached git worktree used for full-tree checks SHALL turn off hooks, skip Large File Storage (LFS) smudge, and clean up on exit.

#### Scenario: Zero-file PR gate against base branch

- **WHEN** a user runs `kiban check --baseline-from-ref main` with one new clone and one old clone on `main`.
- **THEN** `kiban` flags only the new clone and removes the temp git worktree on exit.

#### Scenario: Clean worktree cleanup on check failure

- **WHEN** `kiban check --baseline-from-ref main` exits non-zero due to new hits.
- **THEN** no orphan temp worktree dir stays left under the cache path.
