# extract-to-file Specification

## Purpose

Move items into a new or existing file while updating imports, visibility, callers, and module links.

## Requirements

### Requirement: Exact Import Splitting

`kiban` SHALL split source imports across moved and kept code.
Moved-only imports SHALL move to the target file, shared imports SHALL stay in both files, and kept-only imports SHALL stay unchanged.

#### Scenario: Moved-only import transfers cleanly

- **WHEN** a user moves `parse_header`, which alone uses `import { Buffer } from "node:buffer"`, into `header.ts`
- **THEN** the `EditPlan` adds that import to `header.ts` and drops it from the source file

#### Scenario: Shared import stays in both files

- **WHEN** both `parse_header` and a kept function use `Url`
- **THEN** the `EditPlan` keeps the `Url` import in the source file and adds it to `header.ts`

### Requirement: Configurable Header Copying

`kiban` SHALL copy leading headers matching `header_patterns` into new target files when `preserve_headers` is true, and SHALL omit them when false.

#### Scenario: License and build tag copy to a new file

- **WHEN** a Go file starts with a license comment and `//go:build linux` and a user moves a function into a new file with `preserve_headers = true`
- **THEN** the new file starts with the same license comment and build tag

#### Scenario: CLI flag skips header copying

- **WHEN** a user runs `kiban refactor extract-file --no-preserve-headers`
- **THEN** the new target file omits the source file header

### Requirement: Visibility, Callers, and Origin Re-Exports

`kiban` SHALL update visibility, caller imports, and origin re-exports based on `visibility_promotion`, `update_callers`, and `reexport_at_origin` in `.kiban/init.luau` and CLI flags.

#### Scenario: Private item widens when source code calls it

- **WHEN** a private Rust function used by kept code moves to a sibling file with `visibility_promotion = "minimal"`
- **THEN** the `EditPlan` widens it to `pub(super)` or `pub(crate)` and adds a sibling import in the source file

#### Scenario: Origin re-export keeps public callers working

- **WHEN** a public item moves with `reexport_at_origin = "public_only"`
- **THEN** the `EditPlan` adds a re-export in the source file so outside callers still compile

### Requirement: Boundary and Cycle Checks

`kiban` SHALL test new module edges in `kiban-arch` before emitting an `EditPlan` and SHALL enforce `enforce_boundaries` when a move adds a cycle or broken boundary.

#### Scenario: Move breaking a layer rule fails

- **WHEN** moving an item adds an edge from `core` to `cli` that breaks a `layers` rule under `enforce_boundaries = "error"`
- **THEN** `kiban` blocks the plan and names the broken rule

#### Scenario: Boundary warning allowed under warn mode

- **WHEN** `enforce_boundaries = "warn"` is set and a move adds a warning edge
- **THEN** `kiban` emits the `EditPlan` along with the warning
