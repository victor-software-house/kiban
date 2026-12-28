# Design

## Context

The [validation roadmap][roadmap] queues `extract-to-file` as follow-up F2 after `EditPlan` (S4), `kiban-arch` (S5), and `kiban-lsp-client` (S8).
Large files gather helper code that belongs in sibling files.
Automating file splits lets humans and agents break up modules while keeping imports, headers, visibility, and layer rules clean.

## Goals and Non-Goals

**Goals:**

- Move one or more top-level items from a source file into a new or existing target file through a pure multi-file `EditPlan`.
- Split source imports into exact `adds` for the target file and `deletes` for the source file.
- Copy matching headers (license blocks, Software Package Data Exchange (SPDX) lines, build tags, and pragmas) to new files.
- Check moved module edges against `kiban-arch` rules and cycles before emitting a plan.
- Make every option tunable in `.kiban/init.luau` and CLI flags.

**Non-Goals:**

- Rewriting function bodies for complex type changes beyond imports and visibility.
- Expanding macros without an active `kiban-lsp-client` session.

## Config Surface

Every option ships a default and accepts overrides in `.kiban/init.luau` under `refactor.extract_to_file` and via CLI flags:

- `preserve_headers`: bool, default `true`; flags `--preserve-headers` and `--no-preserve-headers`.
- `header_patterns`: list of regex or comment kinds (SPDX lines, license headers, build tags, shebangs) per language.
- `reexport_at_origin`: `"never" | "public_only" | "always"`, default `"never"`; flag `--reexport`.
- `visibility_promotion`: `"minimal" | "none"`, default `"minimal"` to widen private items used by the source file.
- `update_callers`: bool, default `true`; flags `--update-callers` and `--no-update-callers`.
- `enforce_boundaries`: `"error" | "warn" | "ignore"`, default `"error"`; flag `--allow-boundary-violation`.
- `allow_existing_target`: bool, default `true`, allowing moves into an existing file.

## Design

### Item Selection and Visibility

Users pick items by name (`--source <file> --symbol <name>... --target <file>`) or by range in `kiban lsp`.
`kiban` finds each top-level node with its attached doc comments and attributes.

Next, the planner checks cross-calls between moved code and kept code:

1. Moved items called by kept code need wider visibility plus a source import, or an origin re-export.
2. Kept private items called by moved code need wider visibility plus a target import.
   When `visibility_promotion = "none"`, the planner returns a clear reason instead of broken code.

### Exact Import Splitting

For each import in the source file, the planner computes two use sets from Tree-sitter scopes (or `kiban-lsp-client` when active):

- `used_by_moved`: names read inside moved items.
- `used_by_kept`: names read anywhere in the kept part of the source file.

Each import falls into one of three cases:

- Used only by moved code: add to the target file and drop from the source file.
- Used by both: add to the target file and keep in the source file.
- Used only by kept code: leave unchanged in the source file.

When the target file already exists, the planner drops imports that the target file already declares.

### Headers and Architecture Guard

When creating a new file with `preserve_headers = true`, the planner reads leading comments, build tags, and pragmas matching `header_patterns`.
It writes those lines at the top of the new file with a blank line below them.

Before finishing the plan, the planner simulates the new edges in `kiban-arch`.
If the move adds a cycle or breaks a `layers`, `forbidden`, or `independence` rule, the planner blocks the move under `"error"` mode.
Under `"warn"` mode, it emits the plan with the boundary warning attached.

### Multi-File EditPlan

The engine returns one `EditPlan` with content hashes, sorted byte edits, new-file entries, unified diffs, and an evidence tag.
`kiban refactor extract-file` shows the diff by default and writes files atomically only with `--apply`.

## Risks and Trade-Offs

- **Macro calls:** Offline Tree-sitter parsing cannot see hidden calls inside macros.
  `kiban` marks offline plans with lower confidence and raises confidence when `kiban-lsp-client` is active.
- **Module wiring:** Languages with explicit module items (like Rust `mod`) need a line in the parent module file.
  The planner includes that edit in the same `EditPlan`.

[roadmap]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
