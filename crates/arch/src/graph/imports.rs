//! Per-language raw import extraction for module graph construction.

use std::collections::BTreeSet;
#[cfg(test)]
use std::{fs, path::Path};

use kiban_index::FileIndexEntry;
use kiban_syntax::{Node, Parser, Tree, lang::Language};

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
            Language::TypeScript | Language::Tsx => extract_ts_imports(source, builtin, &mut out),
            Language::Go => extract_go_imports(source, &mut out),
            Language::Python => extract_python_imports(source, &mut out),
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
    line.strip_prefix("pub ")
        .or_else(|| {
            line.strip_prefix("pub(")
                .and_then(|rest| rest.split_once(')').map(|(_, after)| after))
        })
        .map_or(line, str::trim_start)
}

fn extract_ts_imports(source: &str, lang: Language, out: &mut Vec<RawImport>) {
    let Some(tree) = parse_ts_tree(source, lang) else {
        return;
    };
    let bytes = source.as_bytes();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "import_statement" | "import_require_clause" => {
                if let Some(specifier) = node
                    .child_by_field_name("source")
                    .and_then(|src| unquote_ts_string(src, bytes))
                {
                    out.push(RawImport {
                        specifier,
                        line: node.start_position().row + 1,
                        is_barrel_reexport: false,
                        is_dynamic: false,
                    });
                }
            }
            "export_statement" => {
                if let Some(src) = node.child_by_field_name("source")
                    && let Some(specifier) = unquote_ts_string(src, bytes)
                {
                    out.push(RawImport {
                        specifier,
                        line: node.start_position().row + 1,
                        is_barrel_reexport: is_ts_barrel_export(node, src.start_byte()),
                        is_dynamic: false,
                    });
                }
            }
            "call_expression" => {
                if let Some(raw) = extract_ts_call_import(node, bytes) {
                    out.push(raw);
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

pub(super) fn parse_ts_tree(source: &str, lang: Language) -> Option<Tree> {
    let mut parser = Parser::new();
    let grammar = lang.try_grammar()?;
    parser.set_language(&grammar).ok()?;
    parser.parse(source, None)
}

fn is_ts_barrel_export(node: Node<'_>, source_start: usize) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| {
        child.start_byte() < source_start && matches!(child.kind(), "*" | "namespace_export")
    })
}

fn extract_ts_call_import(node: Node<'_>, bytes: &[u8]) -> Option<RawImport> {
    let callee = node.child_by_field_name("function")?;
    let dynamic_label = match (callee.kind(), slice_node_text(callee, bytes)) {
        ("identifier", Some("require")) => "<dynamic-require>",
        ("import", Some("import")) => "<dynamic-import>",
        _ => return None,
    };
    let line = node.start_position().row + 1;
    let first_arg = node
        .child_by_field_name("arguments")
        .filter(|args| args.kind() == "arguments")
        .and_then(|args| {
            let mut cursor = args.walk();
            args.named_children(&mut cursor)
                .find(|child| child.kind() != "comment")
        });
    match first_arg {
        Some(arg) if arg.kind() == "string" => {
            unquote_ts_string(arg, bytes).map(|specifier| RawImport {
                specifier,
                line,
                is_barrel_reexport: false,
                is_dynamic: false,
            })
        }
        _ => Some(RawImport {
            specifier: dynamic_label.to_owned(),
            line,
            is_barrel_reexport: false,
            is_dynamic: true,
        }),
    }
}

fn unquote_ts_string(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let raw = slice_node_text(node, bytes)?.trim();
    let unquoted = raw
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            raw.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })?;
    (!unquoted.is_empty()).then(|| unquoted.to_owned())
}

pub(super) fn slice_node_text<'a>(node: Node<'_>, bytes: &'a [u8]) -> Option<&'a str> {
    bytes
        .get(node.start_byte()..node.end_byte())
        .and_then(|slice| str::from_utf8(slice).ok())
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

fn extract_python_imports(source: &str, out: &mut Vec<RawImport>) {
    let Some(tree) = parse_ts_tree(source, Language::Python) else {
        return;
    };
    let bytes = source.as_bytes();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        match node.kind() {
            "import_statement" => {
                let mut walk = node.walk();
                for name in node.children_by_field_name("name", &mut walk) {
                    let target = if name.kind() == "aliased_import" {
                        name.child_by_field_name("name").unwrap_or(name)
                    } else {
                        name
                    };
                    if let Some(spec) = slice_node_text(target, bytes).map(str::trim)
                        && !spec.is_empty()
                    {
                        out.push(RawImport {
                            specifier: spec.to_owned(),
                            line: node.start_position().row + 1,
                            is_barrel_reexport: false,
                            is_dynamic: false,
                        });
                    }
                }
            }
            "import_from_statement" => extract_python_import_from(node, bytes, out),
            "call" => {
                if let Some(raw) = extract_python_dynamic_import(node, bytes) {
                    out.push(raw);
                }
            }
            _ => {}
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn extract_python_import_from(node: Node<'_>, bytes: &[u8], out: &mut Vec<RawImport>) {
    let line = node.start_position().row + 1;
    let mut wc = node.walk();
    let is_wildcard = node
        .named_children(&mut wc)
        .any(|child| child.kind() == "wildcard_import");
    let Some(raw_mod) = node
        .child_by_field_name("module_name")
        .and_then(|mod_node| slice_node_text(mod_node, bytes))
        .map(str::trim)
        .filter(|m| !m.is_empty())
    else {
        return;
    };
    if is_wildcard {
        out.push(RawImport {
            specifier: raw_mod.to_owned(),
            line,
            is_barrel_reexport: true,
            is_dynamic: false,
        });
    } else {
        let dots_only = raw_mod.chars().all(|ch| ch == '.');
        let mut nc = node.walk();
        let mut emitted = false;
        for imported in node.children_by_field_name("name", &mut nc) {
            let target = if imported.kind() == "aliased_import" {
                imported.child_by_field_name("name").unwrap_or(imported)
            } else {
                imported
            };
            if let Some(sym) = slice_node_text(target, bytes).map(str::trim)
                && !sym.is_empty()
            {
                emitted = true;
                let specifier =
                    if dots_only { format!("{raw_mod}{sym}") } else { format!("{raw_mod}.{sym}") };
                out.push(RawImport {
                    specifier,
                    line,
                    is_barrel_reexport: false,
                    is_dynamic: false,
                });
            }
        }
        if !emitted {
            out.push(RawImport {
                specifier: raw_mod.to_owned(),
                line,
                is_barrel_reexport: false,
                is_dynamic: false,
            });
        }
    }
}

fn extract_python_dynamic_import(node: Node<'_>, bytes: &[u8]) -> Option<RawImport> {
    let callee = slice_node_text(node.child_by_field_name("function")?, bytes)?.trim();
    if callee != "__import__" && !callee.ends_with(".import_module") && callee != "import_module" {
        return None;
    }
    let line = node.start_position().row + 1;
    let first_arg = node.child_by_field_name("arguments").and_then(|args| {
        let mut walk = args.walk();
        args.named_children(&mut walk)
            .find(|child| child.kind() != "comment")
    });
    match first_arg {
        Some(arg) if arg.kind() == "string" => {
            let literal = unquote_ts_string(arg, bytes);
            let is_dynamic = literal.is_none();
            Some(RawImport {
                specifier: literal.unwrap_or_else(|| "<dynamic-import>".to_owned()),
                line,
                is_barrel_reexport: false,
                is_dynamic,
            })
        }
        _ => Some(RawImport {
            specifier: "<dynamic-import>".to_owned(),
            line,
            is_barrel_reexport: false,
            is_dynamic: true,
        }),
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

pub(super) fn first_quoted(text: &str) -> Option<String> {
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
