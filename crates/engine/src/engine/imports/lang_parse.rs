//! Parses import nodes per language and tags their module kind.

use kiban_syntax::{Node, lang::Language};

use super::extract::{
    ImportBindings, ImportEntry, ImportOrigin, ImportSpan, TsSpecifier, TsStatementSyntax,
    node_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RustAttrPresence {
    Plain,
    Attributed,
}

pub(super) fn build_import_entry(
    lang: Language,
    node: Node<'_>,
    source: &str,
    span: ImportSpan,
) -> ImportEntry {
    match lang {
        Language::TypeScript | Language::Tsx => build_ts_entry(node, source, span),
        Language::Rust => build_rust_entry(node, source, span),
        Language::Swift => build_swift_entry(node, source, span),
        Language::Luau => build_luau_entry(node, source, span),
        Language::Go
        | Language::Python
        | Language::Bash
        | Language::Nix
        | Language::Toml
        | Language::Yaml => build_opaque_entry(node, source, span),
    }
}

pub(super) fn build_go_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    let alias = node
        .child_by_field_name("name")
        .map(|n| node_text(n, source).trim().to_owned());
    let raw_path = node
        .child_by_field_name("path")
        .map_or("", |n| node_text(n, source).trim());
    let module_path = raw_path
        .trim_matches(|ch| ch == '"' || ch == '`')
        .to_owned();
    let is_side_effect = alias.as_deref() == Some("_");
    let origin = classify_go_origin(&module_path);
    let bound_name = match alias.as_deref() {
        Some("_" | ".") => None,
        Some(custom) => Some(custom.to_owned()),
        None => module_path.rsplit('/').next().map(str::to_owned),
    };

    ImportEntry {
        span,
        statement_text: stmt_text,
        module_path,
        origin,
        is_side_effect,
        bindings: ImportBindings::Opaque {
            bound_names: bound_name.into_iter().collect(),
        },
    }
}

fn build_ts_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    let raw_source = node
        .child_by_field_name("source")
        .map_or("", |n| node_text(n, source).trim());
    let quote = if raw_source.starts_with('\'') { '\'' } else { '"' };
    let module_path = raw_source
        .trim_matches(|ch| ch == '"' || ch == '\'')
        .to_owned();
    let origin = classify_ts_origin(&module_path);

    let mut cursor = node.walk();
    let clause = node
        .children(&mut cursor)
        .find(|child| child.kind() == "import_clause");
    let is_side_effect = clause.is_none();
    let syntax = TsStatementSyntax {
        type_only: stmt_text
            .strip_prefix("import")
            .is_some_and(|rest| rest.trim_start().starts_with("type ")),
        quote,
        has_semicolon: stmt_text.ends_with(';'),
    };
    let has_attributes = has_ts_import_attributes(node, source);
    let bindings = if has_attributes {
        ImportBindings::Opaque {
            bound_names: Vec::new(),
        }
    } else {
        clause.map_or_else(
            || ImportBindings::Opaque {
                bound_names: Vec::new(),
            },
            |clause_node| parse_ts_clause(clause_node, source, syntax),
        )
    };

    ImportEntry {
        span,
        statement_text: stmt_text,
        module_path,
        origin,
        is_side_effect,
        bindings,
    }
}

fn has_ts_import_attributes(node: Node<'_>, source: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .any(|child| child.kind() == "import_attribute")
        || node.child_by_field_name("source").is_some_and(|src_node| {
            let tail = source
                .get(src_node.end_byte()..node.end_byte())
                .unwrap_or("")
                .trim()
                .trim_end_matches(';')
                .trim();
            !tail.is_empty()
        })
}

fn parse_ts_clause(clause: Node<'_>, source: &str, syntax: TsStatementSyntax) -> ImportBindings {
    let mut default_binding = None;
    let mut namespace_binding = None;
    let mut named = Vec::new();
    let mut cursor = clause.walk();
    for child in clause.named_children(&mut cursor) {
        match child.kind() {
            "identifier" => {
                default_binding = Some(node_text(child, source).trim().to_owned());
            }
            "namespace_import" => {
                let mut ns_cursor = child.walk();
                if let Some(ident) = child
                    .named_children(&mut ns_cursor)
                    .find(|n| n.kind() == "identifier")
                {
                    namespace_binding = Some(node_text(ident, source).trim().to_owned());
                }
            }
            "named_imports" => collect_ts_named_specifiers(child, source, &mut named),
            _ => {}
        }
    }
    ImportBindings::TypeScript {
        syntax,
        default_binding,
        namespace_binding,
        named,
    }
}

fn collect_ts_named_specifiers(node: Node<'_>, source: &str, named: &mut Vec<TsSpecifier>) {
    let mut cursor = node.walk();
    for spec in node.named_children(&mut cursor) {
        if spec.kind() != "import_specifier" {
            continue;
        }
        let raw_spec = node_text(spec, source).trim();
        let type_only = raw_spec.starts_with("type ");
        let imported = spec
            .child_by_field_name("name")
            .map_or_default(|n| node_text(n, source).trim().to_owned());
        let local = spec
            .child_by_field_name("alias")
            .map(|n| node_text(n, source).trim().to_owned());
        if !imported.is_empty() {
            named.push(TsSpecifier {
                type_only,
                imported,
                local,
            });
        }
    }
}

fn build_rust_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    let visibility = extract_rust_visibility(node, source, &stmt_text);
    let arg_text = node
        .child_by_field_name("argument")
        .map_or("", |n| node_text(n, source).trim())
        .to_owned();
    let module_path = arg_text
        .split('{')
        .next()
        .unwrap_or(arg_text.as_str())
        .trim_end_matches("::")
        .trim()
        .to_owned();
    let origin = classify_rust_origin(&arg_text);
    let attr_presence = if span
        .leading_trivia
        .iter()
        .any(|line| line.starts_with("#["))
    {
        RustAttrPresence::Attributed
    } else {
        RustAttrPresence::Plain
    };
    let bindings = parse_rust_use_bindings(&arg_text, &visibility, attr_presence);

    ImportEntry {
        span,
        statement_text: stmt_text,
        module_path: if module_path.is_empty() { arg_text } else { module_path },
        origin,
        is_side_effect: false,
        bindings,
    }
}

fn extract_rust_visibility(node: Node<'_>, source: &str, stmt_text: &str) -> String {
    let mut cursor = node.walk();
    node.children(&mut cursor)
        .find(|child| child.kind() == "visibility_modifier")
        .map(|vis_node| node_text(vis_node, source).trim())
        .or_else(|| {
            let trimmed = stmt_text.trim_start();
            trimmed
                .starts_with("pub")
                .then(|| trimmed.split_once(" use "))
                .flatten()
                .map(|(before_use, _)| before_use.trim())
        })
        .unwrap_or("")
        .to_owned()
}

fn parse_rust_use_bindings(
    arg_text: &str,
    visibility: &str,
    attr_presence: RustAttrPresence,
) -> ImportBindings {
    let trimmed = arg_text.trim();
    if attr_presence == RustAttrPresence::Attributed
        || trimmed.contains('*')
        || trimmed.contains('\n')
    {
        return ImportBindings::Opaque {
            bound_names: Vec::new(),
        };
    }
    parse_mergeable_rust_use(trimmed, visibility).unwrap_or_else(|| ImportBindings::Opaque {
        bound_names: vec![
            trimmed
                .split(" as ")
                .last()
                .unwrap_or(trimmed)
                .trim()
                .to_owned(),
        ],
    })
}

fn parse_mergeable_rust_use(trimmed: &str, visibility: &str) -> Option<ImportBindings> {
    if let Some((prefix, rest)) = trimmed.split_once("::{")
        && let Some(inner) = rest.strip_suffix('}')
        && !inner.contains('{')
    {
        let members = inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        return Some(ImportBindings::RustUse {
            visibility: visibility.to_owned(),
            prefix: prefix.trim().to_owned(),
            members,
            mergeable: true,
        });
    }
    trimmed
        .rsplit_once("::")
        .filter(|(prefix, leaf)| !prefix.contains('{') && !leaf.contains('{'))
        .map(|(prefix, leaf)| ImportBindings::RustUse {
            visibility: visibility.to_owned(),
            prefix: prefix.trim().to_owned(),
            members: vec![leaf.trim().to_owned()],
            mergeable: true,
        })
}

fn build_swift_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    let module_path = stmt_text.split_whitespace().last().unwrap_or("").to_owned();
    let origin = if matches!(
        module_path.as_str(),
        "Foundation" | "Swift" | "Darwin" | "Glibc" | "Combine" | "SwiftUI" | "AppKit" | "Metal"
    ) {
        ImportOrigin::Stdlib
    } else {
        ImportOrigin::External
    };
    ImportEntry {
        span,
        statement_text: stmt_text,
        module_path,
        origin,
        is_side_effect: false,
        bindings: ImportBindings::Opaque {
            bound_names: Vec::new(),
        },
    }
}

fn build_luau_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    let quoted = extract_luau_require_literal(&stmt_text);
    let is_side_effect = quoted.is_none();
    let module_path = quoted.unwrap_or_else(|| stmt_text.clone());
    let origin = if module_path.starts_with("./") || module_path.starts_with("../") {
        ImportOrigin::Relative
    } else if module_path.starts_with('@') {
        ImportOrigin::Workspace
    } else {
        ImportOrigin::External
    };
    let bound_name = stmt_text
        .strip_prefix("local ")
        .and_then(|rest| rest.split('=').next())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    ImportEntry {
        span,
        statement_text: stmt_text,
        module_path,
        origin,
        is_side_effect,
        bindings: ImportBindings::Opaque {
            bound_names: bound_name.into_iter().collect(),
        },
    }
}

fn build_opaque_entry(node: Node<'_>, source: &str, span: ImportSpan) -> ImportEntry {
    let stmt_text = node_text(node, source).trim().to_owned();
    ImportEntry {
        span,
        statement_text: stmt_text.clone(),
        module_path: stmt_text,
        origin: ImportOrigin::External,
        is_side_effect: false,
        bindings: ImportBindings::Opaque {
            bound_names: Vec::new(),
        },
    }
}

fn classify_ts_origin(specifier: &str) -> ImportOrigin {
    match specifier {
        s if s.starts_with("./") || s.starts_with("../") => ImportOrigin::Relative,
        s if s.starts_with("node:")
            || matches!(
                s,
                "fs" | "path"
                    | "os"
                    | "url"
                    | "crypto"
                    | "http"
                    | "https"
                    | "stream"
                    | "util"
                    | "events"
            ) =>
        {
            ImportOrigin::Stdlib
        }
        s if s.starts_with("~/") || s.starts_with("@/") => ImportOrigin::Workspace,
        _ => ImportOrigin::External,
    }
}

fn classify_rust_origin(specifier: &str) -> ImportOrigin {
    let root = specifier.split("::").next().unwrap_or(specifier).trim();
    match root {
        "std" | "core" | "alloc" | "proc_macro" | "test" => ImportOrigin::Stdlib,
        "self" | "super" => ImportOrigin::Relative,
        "crate" => ImportOrigin::Workspace,
        _ => ImportOrigin::External,
    }
}

fn classify_go_origin(specifier: &str) -> ImportOrigin {
    if specifier.starts_with("./") || specifier.starts_with("../") {
        return ImportOrigin::Relative;
    }
    let first = specifier.split('/').next().unwrap_or(specifier);
    if first.contains('.') { ImportOrigin::External } else { ImportOrigin::Stdlib }
}

fn extract_luau_require_literal(stmt_text: &str) -> Option<String> {
    let (_, after_req) = stmt_text.split_once("require(")?;
    let arg = after_req.trim_start();
    let quote = arg.chars().next().filter(|&ch| ch == '"' || ch == '\'')?;
    let rest = arg.get(1..)?;
    let end = rest.find(quote)?;
    let trailing = rest.get(end + 1..)?.trim_start();
    trailing
        .starts_with(')')
        .then(|| rest.get(..end).unwrap_or("").to_owned())
}
