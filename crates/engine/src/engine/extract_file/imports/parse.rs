//! Import statement parsers and path helpers for `extract-to-file`.

use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf},
};

use kiban_syntax::{Node, Tree, lang::Language};

use super::{
    GoImportAlias, GoImportSpec, ImportStmtShape, ParsedImportStmt, RustUseMode, TsBinding,
    TsImportMode, go_import_dedup_key,
};
use crate::engine::extract_file::visibility::parse_rust_module;

pub(super) fn collect_existing_import_keys(
    lang: Language,
    file_path: &str,
    text: &str,
    tree: &Tree,
) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for stmt in parse_import_statements(lang, text, tree) {
        match stmt.shape {
            ImportStmtShape::RustUse {
                visibility: _,
                leaves,
                mode,
            } => {
                if mode == RustUseMode::Glob {
                    let canonical = adjust_rust_use_for_target(file_path, &stmt.raw_line);
                    keys.insert(format!("rust:{canonical}"));
                }
                for (path, _) in leaves {
                    let canonical = resolve_rust_relative_path(file_path, &path);
                    keys.insert(format!("rust:{canonical}"));
                }
            }
            ImportStmtShape::TsNamed {
                mode: _,
                default_binding,
                specifier,
                bindings,
            } => {
                if let Some(def) = default_binding {
                    keys.insert(format!("ts:{specifier}:{def}"));
                }
                for b in bindings {
                    keys.insert(format!("ts:{specifier}:{}", b.local_name));
                }
            }
            ImportStmtShape::TsSingle {
                local_name: Some(name),
                specifier,
            } => {
                keys.insert(format!("ts:{specifier}:{name}"));
            }
            ImportStmtShape::TsSingle {
                local_name: None,
                specifier: _,
            } => {}
            ImportStmtShape::GoImport { specs } => {
                for s in specs {
                    keys.insert(go_import_dedup_key(&s));
                }
            }
        }
    }
    keys
}

pub(super) fn parse_import_statements(
    lang: Language,
    source: &str,
    tree: &Tree,
) -> Vec<ParsedImportStmt> {
    let root = tree.root_node();
    let mut cursor = root.walk();
    let mut out = Vec::new();

    for child in root.named_children(&mut cursor) {
        let Some(shape) = parse_one_import(lang, child, source) else {
            continue;
        };
        let raw_line = child
            .utf8_text(source.as_bytes())
            .unwrap_or("")
            .trim()
            .to_owned();
        let end_byte = consume_trailing_newline(source, child.end_byte());
        out.push(ParsedImportStmt {
            start_byte: child.start_byte(),
            end_byte,
            raw_line,
            shape,
        });
    }
    out
}

fn parse_one_import(lang: Language, node: Node<'_>, source: &str) -> Option<ImportStmtShape> {
    let raw = node.utf8_text(source.as_bytes()).ok()?.trim();
    match (lang, node.kind()) {
        (Language::Rust, "use_declaration") => Some(parse_rust_use_stmt(raw)),
        (Language::TypeScript | Language::Tsx, "import_statement") => parse_ts_import_stmt(raw),
        (Language::Go, "import_declaration") => parse_go_import_stmt(raw),
        _ => None,
    }
}

fn parse_rust_use_stmt(raw: &str) -> ImportStmtShape {
    let trimmed = raw.trim().trim_end_matches(';').trim();
    let (visibility, rest) = split_rust_vis_prefix(trimmed);
    let body = rest.strip_prefix("use ").unwrap_or(rest).trim();
    if body.ends_with("::*") || body.contains("::*") {
        return ImportStmtShape::RustUse {
            visibility: visibility.to_owned(),
            leaves: Vec::new(),
            mode: RustUseMode::Glob,
        };
    }
    let expanded = expand_rust_use_tree("", body);
    let leaves = expanded
        .into_iter()
        .filter_map(|path| {
            let local = rust_leaf_local_name(&path)?;
            Some((path, local))
        })
        .collect();
    ImportStmtShape::RustUse {
        visibility: visibility.to_owned(),
        leaves,
        mode: RustUseMode::Explicit,
    }
}

fn split_rust_vis_prefix(trimmed: &str) -> (&str, &str) {
    if let Some(rest) = trimmed.strip_prefix("pub(")
        && let Some(close) = rest.find(')')
    {
        let vis_end = "pub(".len() + close + 1;
        let vis = trimmed.get(..vis_end).unwrap_or("");
        let tail = trimmed.get(vis_end..).unwrap_or("").trim_start();
        return (vis, tail);
    }
    trimmed
        .strip_prefix("pub ")
        .map_or(("", trimmed), |rest| ("pub", rest.trim_start()))
}

fn expand_rust_use_tree(prefix: &str, expr: &str) -> Vec<String> {
    let trimmed = expr.trim();
    match (find_top_level_char(trimmed, '{'), trimmed.rfind('}')) {
        (None, _) => {
            if trimmed == "self" {
                (!prefix.is_empty())
                    .then(|| prefix.to_owned())
                    .into_iter()
                    .collect()
            } else if prefix.is_empty() {
                vec![trimmed.to_owned()]
            } else {
                vec![format!("{prefix}::{trimmed}")]
            }
        }
        (Some(_), None) => vec![trimmed.to_owned()],
        (Some(open), Some(close)) => {
            let head = trimmed
                .get(..open)
                .unwrap_or("")
                .trim()
                .trim_end_matches("::");
            let next_prefix = match (prefix.is_empty(), head.is_empty()) {
                (true, true) => String::new(),
                (true, false) => head.to_owned(),
                (false, true) => prefix.to_owned(),
                (false, false) => format!("{prefix}::{head}"),
            };
            let inner = trimmed.get(open + 1..close).unwrap_or("");
            let mut out = Vec::new();
            for part in split_top_level_commas(inner) {
                if !part.is_empty() {
                    out.extend(expand_rust_use_tree(&next_prefix, part));
                }
            }
            out
        }
    }
}

fn rust_leaf_local_name(path: &str) -> Option<String> {
    if let Some((_, alias)) = path.rsplit_once(" as ") {
        let clean = alias.trim();
        return (!clean.is_empty() && clean != "_").then(|| clean.to_owned());
    }
    let last = path.rsplit("::").next()?.trim();
    (!last.is_empty() && last != "*").then(|| last.to_owned())
}

fn parse_ts_import_stmt(raw: &str) -> Option<ImportStmtShape> {
    let trimmed = raw.trim().trim_end_matches(';').trim();
    let rest = trimmed.strip_prefix("import")?.trim();
    let (mode, after_type) = rest
        .strip_prefix("type ")
        .map_or((TsImportMode::Runtime, rest), |tail| {
            (TsImportMode::TypeOnly, tail.trim_start())
        });

    let Some((clause, from_tail)) = after_type.rsplit_once(" from ") else {
        let spec = strip_quotes(after_type)?;
        return Some(ImportStmtShape::TsSingle {
            local_name: None,
            specifier: spec.to_owned(),
        });
    };
    let specifier = strip_quotes(from_tail.trim())?.to_owned();
    let clause = clause.trim();

    if clause.starts_with('{') && clause.ends_with('}') {
        Some(ImportStmtShape::TsNamed {
            mode,
            default_binding: None,
            specifier,
            bindings: parse_ts_named_bindings(clause),
        })
    } else {
        let mixed = clause
            .split_once(',')
            .map(|(d, n)| (d.trim(), n.trim()))
            .filter(|(d, n)| {
                !d.is_empty()
                    && !d.contains('{')
                    && !d.contains('*')
                    && n.starts_with('{')
                    && n.ends_with('}')
            });
        if let Some((default_name, named)) = mixed {
            Some(ImportStmtShape::TsNamed {
                mode,
                default_binding: Some(default_name.to_owned()),
                specifier,
                bindings: parse_ts_named_bindings(named),
            })
        } else {
            let local_name = clause.strip_prefix("* as ").map_or_else(
                || (!clause.contains('{') && !clause.contains(',')).then(|| clause.to_owned()),
                |ns| Some(ns.trim().to_owned()),
            );
            Some(ImportStmtShape::TsSingle {
                local_name,
                specifier,
            })
        }
    }
}

fn parse_ts_named_bindings(braced: &str) -> Vec<TsBinding> {
    let inner = braced.get(1..braced.len().saturating_sub(1)).unwrap_or("");
    inner
        .split(',')
        .filter_map(|item| {
            let clean = item.trim();
            if clean.is_empty() {
                return None;
            }
            let no_type = clean.strip_prefix("type ").unwrap_or(clean).trim();
            let local_name = no_type
                .rsplit_once(" as ")
                .map_or(no_type, |(_, alias)| alias.trim())
                .to_owned();
            Some(TsBinding {
                raw: clean.to_owned(),
                local_name,
            })
        })
        .collect()
}

fn parse_go_import_stmt(raw: &str) -> Option<ImportStmtShape> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix("import")?.trim();
    let mut specs = Vec::new();
    if let Some(inner) = rest.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        for line in inner.lines() {
            if let Some(spec) = parse_go_import_spec(line) {
                specs.push(spec);
            }
        }
    } else if let Some(spec) = parse_go_import_spec(rest) {
        specs.push(spec);
    }
    (!specs.is_empty()).then_some(ImportStmtShape::GoImport { specs })
}

fn parse_go_import_spec(line: &str) -> Option<GoImportSpec> {
    let clean = line.split("//").next().unwrap_or("").trim();
    if clean.is_empty() {
        return None;
    }
    let quote_start = clean.find('"')?;
    let tail = clean.get(quote_start + 1..)?;
    let quote_end = tail.find('"')?;
    let pkg_path = tail.get(..quote_end)?.to_owned();
    let raw_alias = clean.get(..quote_start).unwrap_or("").trim();
    let (alias, local_name) = match raw_alias {
        "." => (GoImportAlias::Dot, ".".to_owned()),
        "_" => (GoImportAlias::Blank, "_".to_owned()),
        "" => (GoImportAlias::Named, go_default_package_name(&pkg_path)),
        explicit => (GoImportAlias::Named, explicit.to_owned()),
    };
    Some(GoImportSpec {
        raw_spec: clean.to_owned(),
        pkg_path,
        local_name,
        alias,
    })
}

fn go_default_package_name(pkg_path: &str) -> String {
    let mut parts: Vec<&str> = pkg_path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() > 1 && parts.last().is_some_and(|seg| is_go_major_version_seg(seg)) {
        let _ = parts.pop();
    }
    let last = parts.last().copied().unwrap_or(pkg_path);
    let stripped = last
        .rsplit_once(".v")
        .filter(|(base, ver)| {
            !base.is_empty() && !ver.is_empty() && ver.bytes().all(|b| b.is_ascii_digit())
        })
        .map_or(last, |(base, _)| base);
    stripped.to_owned()
}

fn is_go_major_version_seg(seg: &str) -> bool {
    seg.strip_prefix('v')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// Rewrites a TypeScript relative import path from `source_path` to
/// `target_path`. Package imports stay the same.
#[must_use]
pub(crate) fn adjust_ts_specifier(source_path: &str, target_path: &str, spec: &str) -> String {
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return spec.to_owned();
    }
    let src_dir = Path::new(source_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let resolved = normalize_path(&src_dir.join(spec));
    relative_ts_module_spec(target_path, &resolved.to_string_lossy())
}

/// Builds a TypeScript relative import path from `from_file` to `to_file`.
/// Strips `.ts`, `.tsx`, `.mts`, and `.cts` suffixes.
#[must_use]
pub(crate) fn relative_ts_module_spec(from_file: &str, to_file: &str) -> String {
    let from_dir = Path::new(from_file)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let stripped_to = strip_ts_ext(to_file);
    let from_parts = split_norm_components(from_dir);
    let to_parts = split_norm_components(Path::new(&stripped_to));

    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let ups = from_parts.len().saturating_sub(common);
    let mut parts: Vec<String> = Vec::new();
    for _ in 0..ups {
        parts.push("..".to_owned());
    }
    for seg in to_parts.get(common..).unwrap_or(&[]) {
        parts.push(seg.clone());
    }
    let joined = parts.join("/");
    if joined.starts_with("../") || joined.starts_with("./") {
        joined
    } else {
        format!("./{joined}")
    }
}

pub(super) fn adjust_rust_path_for_target(source_path: &str, use_path: &str) -> String {
    resolve_rust_relative_path(source_path, use_path)
}

pub(super) fn adjust_rust_use_for_target(source_path: &str, raw_use: &str) -> String {
    let parsed = raw_use.trim().strip_suffix(';').and_then(|no_semi| {
        let (vis, rest) = split_rust_vis_prefix(no_semi.trim());
        rest.strip_prefix("use ").map(|body| (vis, body.trim()))
    });
    let Some((vis, body)) = parsed else {
        return raw_use.to_owned();
    };
    let adjusted = resolve_rust_relative_path(source_path, body);
    if vis.is_empty() {
        format!("use {adjusted};")
    } else {
        format!("{vis} use {adjusted};")
    }
}

fn resolve_rust_relative_path(file_path: &str, use_path: &str) -> String {
    let trimmed = use_path.trim();
    let (path_part, alias_part) = if trimmed.contains('{') {
        (trimmed, None)
    } else {
        trimmed
            .split_once(" as ")
            .map_or((trimmed, None), |(lhs, rhs)| (lhs.trim(), Some(rhs.trim())))
    };
    let is_relative = path_part == "self"
        || path_part == "super"
        || path_part.starts_with("self::")
        || path_part.starts_with("super::");
    if !is_relative {
        return use_path.to_owned();
    }

    let loc = parse_rust_module(file_path);
    let mut base: Vec<&str> = loc.segments.iter().map(String::as_str).collect();
    let mut rest = path_part;
    loop {
        if rest == "self" {
            rest = "";
            break;
        }
        if rest == "super" {
            if base.pop().is_none() {
                return use_path.to_owned();
            }
            rest = "";
            break;
        }
        if let Some(tail) = rest.strip_prefix("self::") {
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("super::") {
            if base.pop().is_none() {
                return use_path.to_owned();
            }
            rest = tail;
        } else {
            break;
        }
    }

    let resolved = match (base.is_empty(), rest.is_empty()) {
        (true, true) => "crate".to_owned(),
        (true, false) => format!("crate::{rest}"),
        (false, true) => format!("crate::{}", base.join("::")),
        (false, false) => format!("crate::{}::{rest}", base.join("::")),
    };
    match alias_part {
        Some(alias) => format!("{resolved} as {alias}"),
        None => resolved,
    }
}

pub(in crate::engine::extract_file) fn strip_ts_ext(path: &str) -> String {
    for ext in [".tsx", ".ts", ".mts", ".cts"] {
        if let Some(base) = path.strip_suffix(ext) {
            return base.to_owned();
        }
    }
    path.to_owned()
}

pub(in crate::engine::extract_file) fn normalize_path(path: &Path) -> PathBuf {
    let mut stack: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => stack.push(seg.to_string_lossy().into_owned()),
            Component::ParentDir => {
                let _ = stack.pop();
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    stack.into_iter().collect()
}

fn split_norm_components(path: &Path) -> Vec<String> {
    let norm = normalize_path(path);
    norm.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => None,
        })
        .collect()
}

pub(in crate::engine::extract_file) fn strip_quotes(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| {
            trimmed
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
        })
}

pub(in crate::engine::extract_file) fn consume_trailing_newline(source: &str, pos: usize) -> usize {
    let rest = source.get(pos..).unwrap_or("");
    if rest.starts_with("\r\n") {
        pos + 2
    } else if rest.starts_with('\n') {
        pos + 1
    } else {
        pos
    }
}

fn find_top_level_char(text: &str, target: char) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '{' if depth == 0 && target == '{' => return Some(idx),
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if c == target && depth == 0 => return Some(idx),
            _ => {}
        }
    }
    None
}

fn split_top_level_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(text.get(start..idx).unwrap_or("").trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = text.get(start..).unwrap_or("").trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}
