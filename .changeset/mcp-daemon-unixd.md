---
"kiban": patch
---

Add an opt-in `mcp-daemon` Cargo feature for `kiban mcp --daemon`.
It shares warm repo caches over one private Unix socket, watches files with `Poller`, trims caches on memory pressure, and installs `launchd` or `systemd --user` units.
