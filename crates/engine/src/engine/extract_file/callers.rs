//! Caller import updates when moved symbols have no source re-export.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Component, Path, PathBuf},
};

use kiban_core::plan::ByteEdit;
use kiban_syntax::lang::Language;

use super::{
    imports::relative_ts_module_spec,
    visibility::{parse_rust_module, rust_use_prefix},
};

/// Scans files for imports of `moved_symbols` from `source_path`.
/// Returns per-file [`ByteEdit`] lists that point those imports to
/// `target_path`.
#[must_use]
pub(crate) fn plan_caller_updates(
    lang: Language,
    source_path: &str,
    target_path: &str,
    moved_symbols: &BTreeSet<String>,
    workspace_sources: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<ByteEdit>> {
    if moved_symbols.is_empty() {
        return BTreeMap::new();
    }
    let mut updates: BTreeMap<String, Vec<ByteEdit>> = BTreeMap::new();
    for (caller_path, caller_src) in workspace_sources {
        if caller_path == source_path || caller_path == target_path {
            continue;
        }
        let edits = match lang {
            Language::Rust => update_rust_caller(
                caller_path,
                caller_src,
                source_path,
                target_path,
                moved_symbols,
            ),
            Language::TypeScript | Language::Tsx => update_ts_caller(
                caller_path,
                caller_src,
                source_path,
                target_path,
                moved_symbols,
            ),
            Language::Go
            | Language::Bash
            | Language::Nix
            | Language::Toml
            | Language::Yaml
            | Language::Luau
            | Language::Swift => Vec::new(),
        };
        if !edits.is_empty() {
            updates.insert(caller_path.clone(), edits);
        }
    }
    updates
}

fn update_ts_caller(
    caller_path: &str,
    caller_src: &str,
    source_path: &str,
    target_path: &str,
    moved_symbols: &BTreeSet<String>,
) -> Vec<ByteEdit> {
    let source_key = normalize_ts_key(source_path);
    let target_spec = relative_ts_module_spec(caller_path, target_path);
    let mut edits = Vec::new();
    let mut offset = 0usize;

    for raw_line in caller_src.split_inclusive('\n') {
        let line_len = raw_line.len();
        let trimmed = raw_line.trim();
        if let Some(replacement) = rewrite_ts_import_line(
            trimmed,
            caller_path,
            &source_key,
            &target_spec,
            moved_symbols,
        ) {
            let line_ending = if raw_line.ends_with("\r\n") {
                "\r\n"
            } else if raw_line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            edits.push(ByteEdit {
                start: offset,
                end: offset + line_len,
                replacement: format!("{replacement}{line_ending}"),
            });
        }
        offset += line_len;
    }
    edits
}

fn rewrite_ts_import_line(
    trimmed: &str,
    caller_path: &str,
    source_key: &str,
    target_spec: &str,
    moved_symbols: &BTreeSet<String>,
) -> Option<String> {
    let rest = trimmed
        .strip_prefix("import ")?
        .trim_end_matches(';')
        .trim();
    let (is_type, after_type) = rest
        .strip_prefix("type ")
        .map_or((false, rest), |tail| (true, tail.trim_start()));
    let (clause, from_part) = after_type.rsplit_once(" from ")?;
    let spec = strip_quotes(from_part.trim())
        .filter(|s| s.starts_with("./") || s.starts_with("../"))
        .filter(|s| resolve_ts_relative(caller_path, s) == source_key)?;
    let inner = clause
        .trim()
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))?;

    let mut kept = Vec::new();
    let mut moved = Vec::new();
    for entry in inner.split(',') {
        let clean = entry.trim();
        if clean.is_empty() {
            continue;
        }
        let no_type = clean.strip_prefix("type ").unwrap_or(clean).trim();
        let imported_name = no_type
            .split_once(" as ")
            .map_or(no_type, |(orig, _)| orig.trim());
        if moved_symbols.contains(imported_name) {
            moved.push(clean);
        } else {
            kept.push(clean);
        }
    }
    let type_kw = if is_type { "type " } else { "" };
    match (moved.is_empty(), kept.is_empty()) {
        (true, _) => None,
        (false, true) => Some(format!(
            r#"import {type_kw}{{ {} }} from "{target_spec}";"#,
            moved.join(", ")
        )),
        (false, false) => Some(
            [
                format!(
                    r#"import {type_kw}{{ {} }} from "{spec}";"#,
                    kept.join(", ")
                ),
                format!(
                    r#"import {type_kw}{{ {} }} from "{target_spec}";"#,
                    moved.join(", ")
                ),
            ]
            .join("\n"),
        ),
    }
}

fn update_rust_caller(
    caller_path: &str,
    caller_src: &str,
    source_path: &str,
    target_path: &str,
    moved_symbols: &BTreeSet<String>,
) -> Vec<ByteEdit> {
    let src_loc = parse_rust_module(source_path);
    let caller_loc = parse_rust_module(caller_path);
    if src_loc.crate_prefix != caller_loc.crate_prefix {
        return Vec::new();
    }
    let rel_src = rust_use_prefix(caller_path, source_path);
    let crate_src = if src_loc.segments.is_empty() {
        "crate".to_owned()
    } else {
        format!("crate::{}", src_loc.segments.join("::"))
    };
    let rel_tgt = rust_use_prefix(caller_path, target_path);

    let mut edits = Vec::new();
    let mut offset = 0usize;
    for raw_line in caller_src.split_inclusive('\n') {
        let line_len = raw_line.len();
        let trimmed = raw_line.trim();
        if let Some(replacement) = rewrite_rust_use_line(
            trimmed,
            &[rel_src.as_str(), crate_src.as_str()],
            &rel_tgt,
            moved_symbols,
        ) {
            let line_ending = if raw_line.ends_with("\r\n") {
                "\r\n"
            } else if raw_line.ends_with('\n') {
                "\n"
            } else {
                ""
            };
            edits.push(ByteEdit {
                start: offset,
                end: offset + line_len,
                replacement: format!("{replacement}{line_ending}"),
            });
        }
        offset += line_len;
    }
    edits
}

fn rewrite_rust_use_line(
    trimmed: &str,
    source_prefixes: &[&str],
    target_prefix: &str,
    moved_symbols: &BTreeSet<String>,
) -> Option<String> {
    let (vis, body) = split_vis_use(trimmed)?;
    let vis_pfx = if vis.is_empty() { String::new() } else { format!("{vis} ") };

    for &src_prefix in source_prefixes {
        let prefix_sep = format!("{src_prefix}::");
        let Some(tail) = body.strip_prefix(&prefix_sep) else {
            continue;
        };
        if let Some(inner) = tail.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
            let mut kept = Vec::new();
            let mut moved = Vec::new();
            for item in inner.split(',') {
                let clean = item.trim();
                if clean.is_empty() {
                    continue;
                }
                let orig = clean
                    .split_once(" as ")
                    .map_or(clean, |(lhs, _)| lhs.trim());
                if moved_symbols.contains(orig) {
                    moved.push(clean);
                } else {
                    kept.push(clean);
                }
            }
            if moved.is_empty() {
                return None;
            }
            let moved_stmt = format_use_group(&vis_pfx, target_prefix, &moved);
            if kept.is_empty() {
                return Some(moved_stmt);
            }
            let kept_stmt = format_use_group(&vis_pfx, src_prefix, &kept);
            return Some([kept_stmt, moved_stmt].join("\n"));
        }

        let orig = tail
            .split_once(" as ")
            .map_or_else(|| tail.trim(), |(lhs, _)| lhs.trim());
        if moved_symbols.contains(orig) {
            return Some(format!("{vis_pfx}use {target_prefix}::{};", tail.trim()));
        }
    }
    None
}

fn split_vis_use(trimmed: &str) -> Option<(&str, &str)> {
    let no_semi = trimmed.strip_suffix(';')?;
    if let Some(rest) = no_semi.strip_prefix("pub(")
        && let Some(close) = rest.find(')')
    {
        let end = "pub(".len() + close + 1;
        let vis = no_semi.get(..end)?;
        let body = no_semi
            .get(end..)?
            .trim_start()
            .strip_prefix("use ")?
            .trim();
        return Some((vis, body));
    }
    if let Some(rest) = no_semi.strip_prefix("pub ") {
        let body = rest.trim_start().strip_prefix("use ")?.trim();
        return Some(("pub", body));
    }
    let body = no_semi.strip_prefix("use ")?.trim();
    Some(("", body))
}

fn format_use_group(vis_pfx: &str, module_prefix: &str, items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [single] => format!("{vis_pfx}use {module_prefix}::{single};"),
        many => format!("{vis_pfx}use {module_prefix}::{{{}}};", many.join(", ")),
    }
}

fn resolve_ts_relative(caller_path: &str, spec: &str) -> String {
    let dir = Path::new(caller_path)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let joined = dir.join(spec);
    let mut stack: Vec<String> = Vec::new();
    for comp in joined.components() {
        match comp {
            Component::Normal(s) => stack.push(s.to_string_lossy().into_owned()),
            Component::ParentDir => {
                let _ = stack.pop();
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    let joined_path: PathBuf = stack.into_iter().collect();
    normalize_ts_key(&joined_path.to_string_lossy().replace('\\', "/"))
}

fn normalize_ts_key(path: &str) -> String {
    let norm = path.replace('\\', "/");
    for ext in [".tsx", ".ts", ".mts", ".cts"] {
        if let Some(base) = norm.strip_suffix(ext) {
            return base.to_owned();
        }
    }
    norm
}

fn strip_quotes(text: &str) -> Option<&str> {
    text.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
}
