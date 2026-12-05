# Changelog

## kiban 0.0.2

- Use `ctl-core` 0.8.0, `unixd-os` 0.0.7, and `pm` pack discovery ([`2a80bc7`](https://github.com/victor-software-house/kiban/commit/2a80bc77063c7b9c7a5a9739873225b9da497de4)).

  - Run CLI parsing, `--usage-spec`, `completion`, `describe`, `skill`, and `mcp` through `ctl-core`.
  - Save `EvalCache` and `TrustStore` with `unixd-os` private modes, symlink checks, and file locks, and harden stdio servers.
  - Normalize `@`-prefixed pack dirs and read out-of-tree `pm` state pack roots when `pm.toml` exists.

## kiban 0.0.1

- Ship the `kiban` CLI, Luau pack host, LSP server, usage spec, and skill ([`374338f`](https://github.com/victor-software-house/kiban/commit/374338fb7636dfd5091eb4b66c3b480b3661ce77)).
