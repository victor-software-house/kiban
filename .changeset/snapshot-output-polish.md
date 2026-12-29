---
"kiban": patch
---

Clean up output across refactor patches, matrices, Luau stubs, help text, and native lint rules:

- Keep original line breaks and indent in helper bodies made by `kiban refactor`.
- Add a blank line after an inserted cross-file import when non-import code follows.
- Drop repeated file and folder paths from `rust/structure`, `code/structure`, and `rust/cargo-comments` messages.
- Stop repeating the module path twice in `kiban arch --explain`.
- Start native Rust, Nix, Shell, and Swift lint messages with lowercase text.
- Trim trailing spaces in ASCII matrix rows and indent HTML matrix output with dark mode and a legend.
- Indent `std.d.luau` fields with two spaces and strip stray backticks from CLI help lines.
