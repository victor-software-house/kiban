# Changelog

## kiban [0.0.4](https://github.com/victor-software-house/kiban/compare/v0.0.3...v0.0.4) - 2026-12-23

### Changed

- Allow indented code blocks inside `ctl-core` `doc!`, `skill!`, and `topic!` macros under `rust/no-bare-multiline-string` ([`2750638`](https://github.com/victor-software-house/kiban/commit/2750638b223e2eb07c077639b8fae80959931728)).

### Breaking

- Move `kiban` to `ctl-core` `0.9.0-rc.9` with structured docs and native `kiban skill` topics (`packs`, `ide`).
  Pack `share/skills/kiban/SKILL.md` in release tarballs via `packslip`, and drop `skills/kiban/SKILL.md` ([`a8dcabd`](https://github.com/victor-software-house/kiban/commit/a8dcabd67ed25a930b33dbaaf5094e2b560cd298)).

## kiban [0.0.3](https://github.com/victor-software-house/kiban/compare/v0.0.2...v0.0.3) - 2026-12-21

- Upgrade `unixd-os` to `0.1.0-rc.2`.
  Reading a private file owned by another user now returns nothing ([`7d99c4a`](https://github.com/victor-software-house/kiban/commit/7d99c4adb3af354f8c07447219dfd0bc7dc1af48)).

## kiban [0.0.2](https://github.com/victor-software-house/kiban/compare/v0.0.1...v0.0.2) - 2026-12-18

- Use `ctl-core` 0.8.0, `unixd-os` 0.0.7, and `pm` pack discovery ([`2a80bc7`](https://github.com/victor-software-house/kiban/commit/2a80bc77063c7b9c7a5a9739873225b9da497de4)).

  - Run CLI parsing, `--usage-spec`, `completion`, `describe`, `skill`, and `mcp` through `ctl-core`.
  - Save `EvalCache` and `TrustStore` with `unixd-os` private modes, symlink checks, and file locks, and harden stdio servers.
  - Normalize `@`-prefixed pack dirs and read out-of-tree `pm` state pack roots when `pm.toml` exists.
- Upgrade `ctl-core` to `0.9.0-rc.7`.
  Check `.config/pm.toml` when finding `pm` packs.
  Load `.config/kiban.luau` and `.config/kiban/`.
  Search up to the repo root when `--dir` is not set ([`59a5703`](https://github.com/victor-software-house/kiban/commit/59a57030cd9bf1ba9cb930b8dc377aabbb9a780f)).

## kiban 0.0.1

- Ship the `kiban` CLI, Luau pack host, LSP server, usage spec, and skill ([`374338f`](https://github.com/victor-software-house/kiban/commit/374338fb7636dfd5091eb4b66c3b480b3661ce77)).
