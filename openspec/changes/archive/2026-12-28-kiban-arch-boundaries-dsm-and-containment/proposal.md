# Proposal

## Motivation

Single-file rules and clone checks do not stop bad imports, cycles, or copied code.
Teams still add upward layer edges, Cargo feature loops, stale waivers, and broken `#L` doc links.

The [roadmap][roadmap-adr] places boundary checks, a Dependency Structure Matrix (DSM), and containment rules in slice S5.
This change builds them in a new `kiban-arch` crate.

## Changes

- Add `kiban-arch` to [Cargo.toml][cargo-toml] on top of `kiban-index` graphs and `kiban-duplicates` matchers.
- Parse imports across Rust, TypeScript, JavaScript, Go, Swift, Nix, Shell, and Luau.
  Include Cargo crates, `[features]` edges, barrel `export *` walks, and external nodes.
- Add `.kiban/init.luau` rules for `layers`, `forbidden`, `independence`, `$1` slices, `protected`, `required`, and Stable Dependencies Principle (SDP) checks.
  Allow `because` notes and inline allow or deny test pairs.
- Add iterative Kosaraju strongly connected component (SCC) checks and minimum-cut cycle-breaker picks.
  Detect transitive Cargo `[features]` loops and test features enabled by prod crates.
- Add zero-config observed boundary checks, diff guards, evidence reports with `--require-evidence`, and incremental `kiban arch dsm` output (`json`, `ascii`, `html`).
- Add zero-import `containment` rules over Tier 1/2/3 clone matchers with `allow` lists and idle-rule checks.
- Add Markdown and OpenSpec relative `#L<line>` and `#L<start>-L<end>` link checks.
- Expose all caps, thresholds, rules, and defaults in [.kiban/init.luau][kiban-init] and CLI flags.

## Capabilities

### New Capabilities

- `architecture-boundaries`: Module graphs, boundary rules, Kosaraju SCC cycle breakers, Cargo feature loops, observed edges, diff guards, evidence reports, DSM output, and `#L` checks.
- `code-containment`: Zero-import `containment` rules over Tier 1/2/3 clone matchers with `allow` lists and idle checks.

### Modified Capabilities

None.

## Impact

- Adds `crates/arch` (`kiban-arch`) with zero heavy graph crates.
- Adds `kiban arch` and shared rules in `kiban check` and `kiban lsp`.
- Updates [skill.rs][cli-skill], `CommandMeta`, [AGENTS.md][agents-md], `docs/`, rustdoc, and `.changeset/` in lockstep.
- Checks `kiban`'s own crate layers while staying under `3.5 MB` gzip-9.

[agents-md]: ../../../../AGENTS.md
[cargo-toml]: ../../../../Cargo.toml
[cli-skill]: ../../../../crates/cli/src/cli/skill.rs
[kiban-init]: ../../../../.kiban/init.luau
[roadmap-adr]: ../../../decisions/2026-12-23-whole-codebase-validation-roadmap.md
