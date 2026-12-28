//! Per-language raw import extraction for module graph construction.

use std::collections::BTreeSet;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::Path;

use kiban_index::FileIndexEntry;
use kiban_syntax::lang::Language;

use super::RawImport;

#[cfg(test)]
pub(super) fn extract_raw_imports(repo_root: &Path, entry: &FileIndexEntry) -> Vec<RawImport> {
    let full = repo_root.join(&entry.path);
    let source = fs::read_to_string(full).unwrap_or_default();
    extract_raw_imports_from_source(&source, entry)
}

pub(super) fn extract_raw_imports_from_source(
    source: &str,
    entry: &FileIndexEntry,
) -> Vec<RawImport> {
    let mut out = Vec::new();
    if source.is_empty() {
        for imp in &entry.imports {
            out.push(RawImport {
                specifier: imp.clone(),
                line: 1,
                is_barrel_reexport: false,
                is_dynamic: false,
            });
        }
        return out;
    }

    if let Some(builtin) = entry.lang.as_builtin() {
        match builtin {
            Language::Rust => extract_rust_imports(source, &mut out),
            Language::TypeScript | Language::Tsx => extract_ts_imports(source, &mut out),
            Language::Go => extract_go_imports(source, &mut out),
            Language::Swift => extract_swift_imports(source, &mut out),
            Language::Nix => extract_nix_imports(source, &mut out),
            Language::Bash => extract_shell_imports(source, &mut out),
            Language::Luau => extract_luau_imports(source, &mut out),
            Language::Toml | Language::Yaml => {}
        }
    }

    // Merge any stub-level imports not caught by the line scanner.
    let existing: BTreeSet<String> = out.iter().map(|r| r.specifier.clone()).collect();
    for imp in &entry.imports {
        let cleaned = imp
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ';');
        if !cleaned.is_empty() && !existing.contains(cleaned) {
            out.push(RawImport {
                specifier: cleaned.to_owned(),
                line: 1,
                is_barrel_reexport: false,
                is_dynamic: false,
            });
        }
    }
    out
}

fn extract_rust_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        let line_no = idx + 1;
        if line.starts_with("//") {
            continue;
        }
        if let Some(rest) = strip_rust_vis(line).strip_prefix("use ") {
            let spec = rest.trim_end_matches(';').trim();
            if !spec.is_empty() {
                out.push(RawImport {
                    specifier: spec.to_owned(),
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        } else if let Some(rest) = strip_rust_vis(line).strip_prefix("mod ")
            && let Some(name) = rest.strip_suffix(';')
        {
            let clean = name.trim();
            if !clean.is_empty() {
                out.push(RawImport {
                    specifier: format!("mod::{clean}"),
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
    }
}

fn strip_rust_vis(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix("pub ") {
        return rest.trim_start();
    }
    if let Some(rest) = line.strip_prefix("pub(")
        && let Some((_, after)) = rest.split_once(')')
    {
        return after.trim_start();
    }
    line
}

fn extract_ts_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        let line_no = idx + 1;
        if line.starts_with("//") {
            continue;
        }
        let is_barrel = line.starts_with("export *");
        if (line.starts_with("import ") || line.starts_with("export "))
            && let Some(spec) = extract_quoted_after(line, " from ")
        {
            out.push(RawImport {
                specifier: spec,
                line: line_no,
                is_barrel_reexport: is_barrel,
                is_dynamic: false,
            });
            continue;
        }
        if line.starts_with("import ")
            && let Some(spec) = first_quoted(line)
        {
            out.push(RawImport {
                specifier: spec,
                line: line_no,
                is_barrel_reexport: false,
                is_dynamic: false,
            });
            continue;
        }
        if let Some(pos) = line.find("require(") {
            let tail = line.get(pos + "require(".len()..).unwrap_or("");
            if let Some(spec) = leading_quoted(tail) {
                out.push(RawImport {
                    specifier: spec,
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            } else {
                out.push(RawImport {
                    specifier: "<dynamic-require>".to_owned(),
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: true,
                });
            }
        }
        if let Some(pos) = line.find("import(") {
            let tail = line.get(pos + "import(".len()..).unwrap_or("");
            if let Some(spec) = leading_quoted(tail) {
                out.push(RawImport {
                    specifier: spec,
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            } else {
                out.push(RawImport {
                    specifier: "<dynamic-import>".to_owned(),
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: true,
                });
            }
        }
    }
}

fn extract_go_imports(source: &str, out: &mut Vec<RawImport>) {
    let mut in_block = false;
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        let line_no = idx + 1;
        if line.starts_with("//") {
            continue;
        }
        if line.starts_with("import (") {
            in_block = true;
            continue;
        }
        if in_block {
            if line.starts_with(')') {
                in_block = false;
                continue;
            }
            if let Some(spec) = first_quoted(line) {
                out.push(RawImport {
                    specifier: spec,
                    line: line_no,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        } else if line.starts_with("import ")
            && let Some(spec) = first_quoted(line)
        {
            out.push(RawImport {
                specifier: spec,
                line: line_no,
                is_barrel_reexport: false,
                is_dynamic: false,
            });
        }
    }
}

fn extract_swift_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("import ") {
            let name = rest.split_whitespace().next().unwrap_or("").trim();
            if !name.is_empty() {
                out.push(RawImport {
                    specifier: name.to_owned(),
                    line: idx + 1,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
    }
}

fn extract_nix_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if line.starts_with('#') {
            continue;
        }
        if let Some(pos) = line.find("import ") {
            let rest = line.get(pos + "import ".len()..).unwrap_or("").trim();
            let token = rest
                .split(|c: char| c.is_whitespace() || c == ';' || c == ')')
                .next()
                .unwrap_or("");
            if !token.is_empty() {
                out.push(RawImport {
                    specifier: token.to_owned(),
                    line: idx + 1,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
    }
}

fn extract_shell_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if line.starts_with('#') {
            continue;
        }
        let target = line
            .strip_prefix("source ")
            .or_else(|| line.strip_prefix(". "));
        if let Some(rest) = target {
            let token = rest
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_matches(|c| c == '"' || c == '\'');
            if !token.is_empty() {
                out.push(RawImport {
                    specifier: token.to_owned(),
                    line: idx + 1,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
    }
}

fn extract_luau_imports(source: &str, out: &mut Vec<RawImport>) {
    for (idx, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if line.starts_with("--") {
            continue;
        }
        if let Some(pos) = line.find("require(") {
            let tail = line.get(pos + "require(".len()..).unwrap_or("");
            if let Some(spec) = leading_quoted(tail) {
                out.push(RawImport {
                    specifier: spec,
                    line: idx + 1,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
    }
}

fn extract_quoted_after(line: &str, marker: &str) -> Option<String> {
    let pos = line.find(marker)?;
    let tail = line.get(pos + marker.len()..)?;
    first_quoted(tail)
}

fn first_quoted(text: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(start) = text.find(quote) {
            let rest = text.get(start + 1..)?;
            if let Some(end) = rest.find(quote) {
                return rest.get(..end).map(str::to_owned);
            }
        }
    }
    None
}

fn leading_quoted(text: &str) -> Option<String> {
    let trimmed = text.trim_start();
    let quote = trimmed.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = trimmed.get(1..)?;
    let end = rest.find(quote)?;
    rest.get(..end).map(str::to_owned)
}
