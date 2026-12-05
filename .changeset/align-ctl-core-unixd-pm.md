---
kiban: patch
---

Use `ctl-core` 0.8.0, `unixd-os` 0.0.7, and `pm` pack discovery.

- Run CLI parsing, `--usage-spec`, `completion`, `describe`, `skill`, and `mcp` through `ctl-core`.
- Save `EvalCache` and `TrustStore` with `unixd-os` private modes, symlink checks, and file locks, and harden stdio servers.
- Normalize `@`-prefixed pack dirs and read out-of-tree `pm` state pack roots when `pm.toml` exists.
