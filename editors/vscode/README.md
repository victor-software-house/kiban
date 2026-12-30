# Kiban for Visual Studio Code

Inspect cross-file clones and check layer rules right inside your editor.
Spot drift and preview helper fixes without leaving your files.

All checks run through `kiban lsp` so editor hits match CLI runs.

## Features

- **Clone diff view**: click any clone group to see holes and gaps side by side.
- **Extract preview**: run **Preview Extract Helper** from the diff bar, lens, or tree.
- **Duplicates tree**: sort clone groups by saved lines, tier, or file path, and baseline or ignore entries inline.
- **Rules and drift tree**: view health scores, layer hits, cycles with side-by-side breaker navigation, drift, and dead code.
- **Hotspots tree**: find shared helpers and name clashes before adding new code.
- **Matrix view**: set depth, filter by glob or cycle, jump to lines, and save HTML.

## Setup

The add-on finds `kiban` in this order:

1. `kiban.path` setting.
2. `mise which kiban` when `mise` is present.
3. Local bin dirs (`~/.local/bin`, `~/.cargo/bin`, `/opt/homebrew/bin`, `/usr/local/bin`) and search paths.
4. A checked release download (`kiban.autoDownload`).

## Settings

| Setting                          | Default    | Purpose                                            |
| :------------------------------- | :--------- | :------------------------------------------------- |
| `kiban.enable`                   | `true`     | Turn Kiban on or off.                              |
| `kiban.path`                     | `""`       | Path to the `kiban` tool.                          |
| `kiban.autoDownload`             | `"prompt"` | Download mode (`prompt`, `always`, `never`).       |
| `kiban.enableWithoutConfig`      | `false`    | Start without `kiban.luau` or `.kiban/`.           |
| `kiban.codeLens.duplicates`      | `true`     | Show Compare and Extract links over clones.        |
| `kiban.diff.contextLines`        | `3`        | Extra lines shown around clone diffs.              |
| `kiban.diff.showHoleDecorations` | `true`     | Mark holes and gaps in clone diffs.                |
| `kiban.lsp.externalBridge`       | `"auto"`   | Let `kiban lsp` link to other servers.             |
| `kiban.trace.server`             | `"off"`    | Log server traffic (`off`, `messages`, `verbose`). |
