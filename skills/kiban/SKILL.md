---
name: kiban
description: "Run repo lint rules, Luau checks, Git hooks, and the kiban LSP server."
---

# kiban

`kiban` runs code rules, file checks, spec checks, and Git hooks in one pass.
It builds in Tree-sitter grammars and a sandboxed Luau runtime for repo rules and packs.

## Scope

Use `kiban` in repos that have `kiban.luau` or `.kiban/`.
Run `kiban --help` or `kiban <command> --help` to see the flags for each verb.

## Rules

- Keep Phase 1 files (`kiban.luau`, `.kiban/*.luau`) pure and free of IO.
- Put custom packs under `.kiban/packs/`, `.pm/kiban/`, `$KIBAN_PACKS_DIR`, or `<prefix>/share/kiban/`.
- Built-in `@std/*` packs always win over custom packs with the same name.
- Run `kiban trust` before repo Phase 2 hooks run inside `kiban lsp`.

## Common verbs

| Command | Action |
| :--- | :--- |
| `kiban plan [--json] [--tools] [--profile <name>]` | Read Phase 1 config and print the plan or needed tools |
| `kiban check [--format terminal\|github\|json] [--fix] [--changed]` | Run active native rules and Luau checks |
| `kiban fix [--changed]` | Apply fixes and formatters matching `kiban lsp` |
| `kiban commit-msg (<file> \| --stdin \| --rev <range>)` | Check commit messages against repo policy |
| `kiban hook <head\|pushed\|lockfile>` | Run native Git pre-push hooks |
| `kiban ide setup [--json]` | Write merged Luau types and baseline JSON Schema |
| `kiban lsp [--dir <path>]` | Start the LSP server over stdio |
| `kiban trust [--status \| --revoke \| --list]` | Manage trust for repo LSP callbacks |
