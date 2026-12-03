//! Checks for Rust file sizes, folder counts, and test layout.

mod limits;
mod manifest;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use kiban_core::cache::FileStructureSummary;
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::rust_scope::is_cfg_test_only_attribute;
use kiban_syntax::{Node, Tree};
use serde_json::Value;

use self::limits::{evaluate_dir_limits, evaluate_file_limits, load_baseline};
use self::manifest::evaluate_integration_binaries;
use crate::files::DiscoveredFile;

/// Rule ID emitted by native Rust structure checks.
pub const RUST_STRUCTURE_RULE: &str = "rust/structure";

pub(super) const BASELINE_REL_PATH: &str = ".kiban/baseline.toml";

const RUST_STRUCTURE_ALIAS: &str = "rust:structure";
const RUST_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
    "rust-crate",
    "rust-workspace",
];

const DEFAULT_WARN_LINES: usize = 500;
const DEFAULT_FAIL_LINES: usize = 800;
const DEFAULT_MAX_DIR_FILES: usize = 12;

#[derive(Debug)]
pub(super) struct AllowEntry {
    pub(super) reason: String,
    pub(super) max_lines: Option<usize>,
    pub(super) max_files: Option<usize>,
}

#[derive(Debug)]
pub(super) struct StructureConfig {
    pub(super) warn_lines: usize,
    pub(super) fail_lines: usize,
    pub(super) max_dir_files: usize,
    pub(super) single_integration_binary: bool,
    pub(super) allow: BTreeMap<String, AllowEntry>,
    pub(super) missing_reason_paths: Vec<String>,
}

/// Returns true when the Rust structure rule is active for `plan`.
#[must_use]
pub fn is_structure_active(plan: &Plan) -> bool {
    let pack_on = plan
        .packs
        .iter()
        .any(|pack| RUST_PACKS.contains(&pack.as_str()));
    pack_on
        && !plan.disabled.contains(RUST_STRUCTURE_RULE)
        && !plan.disabled.contains(RUST_STRUCTURE_ALIAS)
}

/// Collects line counts and moved test targets from one parsed Rust tree.
#[must_use]
pub fn summarize_rust_file(path: &str, tree: &Tree, source: &[u8]) -> FileStructureSummary {
    let text = String::from_utf8_lossy(source);
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    let mut inline_test_lines = 0usize;
    let mut moved_test_targets = Vec::new();
    let mut prod_mod_targets = Vec::new();

    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        let mut descend = true;

        if node.kind() == "mod_item" {
            let is_test_mod = has_cfg_test_only_attr(node, source);
            if node.child_by_field_name("body").is_some() {
                if is_test_mod {
                    let mut start_row = node.start_position().row;
                    while start_row > 0 && lines[start_row - 1].trim_start().starts_with("#[") {
                        start_row -= 1;
                    }
                    let end_row = node.end_position().row;
                    inline_test_lines += end_row.saturating_sub(start_row) + 1;
                    collect_nested_mod_targets(path, node, source, &mut moved_test_targets);
                    descend = false;
                }
            } else if let Some(name_node) = node.child_by_field_name("name")
                && let Ok(mod_name) = name_node.utf8_text(source)
            {
                let explicit = explicit_path_attr(node, source);
                let enclosing = enclosing_inline_mods(node, source);
                let candidates =
                    resolve_module_candidates(path, &enclosing, mod_name, explicit.as_deref());
                if is_test_mod {
                    moved_test_targets.extend(candidates);
                } else {
                    prod_mod_targets.extend(candidates);
                }
            }
        }

        if descend && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return FileStructureSummary {
                    total_lines,
                    inline_test_lines,
                    moved_test_targets,
                    prod_mod_targets,
                };
            }
        }
    }
}

/// Runs Rust line limits, folder counts, baseline checks, and test binary
/// layout rules.
///
/// Never edits or deletes `.kiban/baseline.toml`.
///
/// # Errors
///
/// Fails with [`KibanError`] when workspace member globs are invalid.
pub fn evaluate_rust_structure(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    summaries: &BTreeMap<String, FileStructureSummary>,
) -> Result<Vec<Diagnostic>, KibanError> {
    if !is_structure_active(plan) {
        return Ok(Vec::new());
    }

    let config = parse_structure_config(plan);
    let mut out = Vec::new();

    let config_path = plan
        .sources
        .first()
        .map_or(".kiban/init.luau", String::as_str);
    for path in &config.missing_reason_paths {
        out.push(structure_diag(
            config_path,
            Severity::Error,
            format!("rust/structure allow entry for {path:?} requires a non-empty reason"),
            Some("Add a plain reason string explaining the permanent exception.".to_owned()),
        ));
    }

    let moved_targets: BTreeSet<&str> = summaries
        .values()
        .flat_map(|summary| summary.moved_test_targets.iter().map(String::as_str))
        .collect();
    let prod_targets: BTreeSet<&str> = summaries
        .values()
        .flat_map(|summary| summary.prod_mod_targets.iter().map(String::as_str))
        .collect();

    let mut measured: BTreeMap<&str, usize> = BTreeMap::new();
    for (path, summary) in summaries {
        let test_only_moved = moved_targets.contains(path.as_str())
            && !prod_targets.contains(path.as_str())
            && !is_crate_root_file(path);
        if !has_src_component(path) || test_only_moved {
            continue;
        }
        let non_test = summary
            .total_lines
            .saturating_sub(summary.inline_test_lines);
        measured.insert(path.as_str(), non_test);
    }

    let mut dir_counts: BTreeMap<String, usize> = BTreeMap::new();
    for path in measured.keys() {
        let dir = parent_dir(path);
        *dir_counts.entry(dir.to_owned()).or_insert(0) += 1;
    }

    let baseline = load_baseline(repo_root, &mut out);
    evaluate_file_limits(&measured, &config, &baseline.files, &mut out);
    evaluate_dir_limits(&dir_counts, &config, &baseline.directories, &mut out);

    if config.single_integration_binary {
        out.extend(evaluate_integration_binaries(repo_root, discovered)?);
    }

    Ok(out)
}

pub(super) fn structure_diag(
    path: &str,
    severity: Severity,
    message: String,
    note: Option<String>,
) -> Diagnostic {
    Diagnostic {
        rule_id: RUST_STRUCTURE_RULE.to_owned(),
        path: path.to_owned(),
        span: Span {
            byte_start: 0,
            byte_end: 0,
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
        },
        severity,
        message,
        note,
        fix: None,
    }
}

fn parse_structure_config(plan: &Plan) -> StructureConfig {
    let raw = plan
        .overrides
        .get(RUST_STRUCTURE_RULE)
        .or_else(|| plan.overrides.get(RUST_STRUCTURE_ALIAS));

    let warn_lines = read_opt_usize(raw, "warn")
        .or_else(|| read_opt_usize(raw, "warn_lines"))
        .unwrap_or(DEFAULT_WARN_LINES);
    let fail_lines = read_opt_usize(raw, "fail")
        .or_else(|| read_opt_usize(raw, "max_lines"))
        .unwrap_or(DEFAULT_FAIL_LINES);
    let max_dir_files = read_opt_usize(raw, "max_dir_files").unwrap_or(DEFAULT_MAX_DIR_FILES);
    let single_integration_binary = raw
        .and_then(|val| val.get("single_integration_binary"))
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let mut allow = BTreeMap::new();
    let mut missing_reason_paths = Vec::new();
    if let Some(entries) = raw
        .and_then(|val| val.get("allow"))
        .and_then(Value::as_object)
    {
        for (path, entry) in entries {
            let reason = entry
                .get("reason")
                .and_then(Value::as_str)
                .map_or_default(str::trim);
            if reason.is_empty() {
                missing_reason_paths.push(path.clone());
                continue;
            }
            let max_lines = entry
                .get("max_lines")
                .or_else(|| entry.get("cap"))
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            let max_files = entry
                .get("max_files")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok());
            allow.insert(
                path.clone(),
                AllowEntry {
                    reason: reason.to_owned(),
                    max_lines,
                    max_files,
                },
            );
        }
    }

    StructureConfig {
        warn_lines,
        fail_lines,
        max_dir_files,
        single_integration_binary,
        allow,
        missing_reason_paths,
    }
}

fn read_opt_usize(val: Option<&Value>, key: &str) -> Option<usize> {
    val?.get(key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
}

fn has_cfg_test_only_attr(mod_node: Node<'_>, source: &[u8]) -> bool {
    let mut sib = mod_node.prev_sibling();
    while let Some(cur) = sib {
        if cur.kind() == "attribute_item" {
            if cur.utf8_text(source).is_ok_and(is_cfg_test_only_attribute) {
                return true;
            }
            sib = cur.prev_sibling();
            continue;
        }
        if matches!(cur.kind(), "line_comment" | "block_comment") {
            sib = cur.prev_sibling();
            continue;
        }
        break;
    }
    false
}

fn explicit_path_attr(mod_node: Node<'_>, source: &[u8]) -> Option<String> {
    let mut sib = mod_node.prev_sibling();
    while let Some(cur) = sib {
        if cur.kind() == "attribute_item" {
            if let Ok(text) = cur.utf8_text(source)
                && let Some(path_val) = parse_path_attribute(text)
            {
                return Some(path_val.to_owned());
            }
            sib = cur.prev_sibling();
            continue;
        }
        if matches!(cur.kind(), "line_comment" | "block_comment") {
            sib = cur.prev_sibling();
            continue;
        }
        break;
    }
    None
}

fn parse_path_attribute(attr_text: &str) -> Option<&str> {
    let inner = attr_text
        .trim()
        .strip_prefix("#[")?
        .strip_suffix(']')?
        .trim();
    let rest = inner.strip_prefix("path")?.trim();
    let value = rest.strip_prefix('=')?.trim();
    value.strip_prefix('"')?.strip_suffix('"')
}

fn collect_nested_mod_targets(
    owner_path: &str,
    root: Node<'_>,
    source: &[u8],
    out: &mut Vec<String>,
) {
    let mut stack = vec![root];
    while let Some(cur) = stack.pop() {
        if cur.id() != root.id()
            && cur.kind() == "mod_item"
            && cur.child_by_field_name("body").is_none()
            && let Some(name_node) = cur.child_by_field_name("name")
            && let Ok(mod_name) = name_node.utf8_text(source)
        {
            let explicit = explicit_path_attr(cur, source);
            let enclosing = enclosing_inline_mods(cur, source);
            out.extend(resolve_module_candidates(
                owner_path,
                &enclosing,
                mod_name,
                explicit.as_deref(),
            ));
        }
        let mut cursor = cur.walk();
        for child in cur.children(&mut cursor) {
            stack.push(child);
        }
    }
}

fn enclosing_inline_mods(node: Node<'_>, source: &[u8]) -> Vec<String> {
    let mut segments = Vec::new();
    let mut parent = node.parent();
    while let Some(cur) = parent {
        if cur.kind() == "mod_item"
            && cur.child_by_field_name("body").is_some()
            && let Some(name_node) = cur.child_by_field_name("name")
            && let Ok(name) = name_node.utf8_text(source)
        {
            segments.push(explicit_path_attr(cur, source).unwrap_or_else(|| name.to_owned()));
        }
        parent = cur.parent();
    }
    segments.reverse();
    segments
}

fn resolve_module_candidates(
    owner_path: &str,
    enclosing_mods: &[String],
    mod_name: &str,
    explicit: Option<&str>,
) -> Vec<String> {
    let owner_dir = parent_dir(owner_path);
    let file_name = owner_path
        .rsplit_once('/')
        .map_or(owner_path, |(_, name)| name);
    let mut base = if matches!(file_name, "lib.rs" | "main.rs" | "mod.rs") {
        owner_dir.to_owned()
    } else {
        let stem = file_name.strip_suffix(".rs").unwrap_or(file_name);
        join_posix(owner_dir, stem)
    };
    for segment in enclosing_mods {
        base = normalize_rel_path(&base, segment);
    }
    if let Some(rel) = explicit {
        let explicit_base = if enclosing_mods.is_empty() {
            owner_dir
        } else {
            &base
        };
        return vec![normalize_rel_path(explicit_base, rel)];
    }
    vec![
        normalize_rel_path(&base, &format!("{mod_name}.rs")),
        normalize_rel_path(&base, &format!("{mod_name}/mod.rs")),
    ]
}

fn normalize_rel_path(base: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in base.split('/').chain(rel.split('/')) {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn join_posix(dir: &str, leaf: &str) -> String {
    if dir.is_empty() {
        leaf.to_owned()
    } else {
        format!("{dir}/{leaf}")
    }
}

fn has_src_component(rel_path: &str) -> bool {
    rel_path.split('/').any(|part| part == "src")
}

fn is_crate_root_file(rel_path: &str) -> bool {
    matches!(
        rel_path.rsplit_once('/').map_or(rel_path, |(_, name)| name),
        "lib.rs" | "main.rs"
    )
}

fn parent_dir(rel_path: &str) -> &str {
    rel_path.rsplit_once('/').map_or("", |(parent, _)| parent)
}
