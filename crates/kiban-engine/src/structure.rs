//! Checks for Rust file sizes, folder counts, and test layout.

mod limits;
mod manifest;

use std::collections::BTreeMap;
use std::path::Path;

use kiban_core::cache::FileStructureSummary;
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::rust_scope::is_cfg_test_only_attribute;
use kiban_syntax::{Node, Tree};
use serde::Deserialize;

pub use self::limits::BaselineFile;
use self::limits::{
    classify_test_only_files, evaluate_dir_limits, evaluate_file_limits, load_baseline,
};
use self::manifest::{evaluate_integration_binaries, manifest_crate_roots};
use crate::checks::parse_rule_config;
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
const DEFAULT_WARN_DIR_FILES: usize = 8;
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
    pub(super) warn_dir_files: usize,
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

    let config = parse_structure_config(plan)?;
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

    let manifest_roots = manifest_crate_roots(repo_root, discovered);
    let test_only_files = classify_test_only_files(summaries, &manifest_roots);

    let mut measured: BTreeMap<&str, usize> = BTreeMap::new();
    for (path, summary) in summaries {
        if !has_src_component(path) || test_only_files.contains(path.as_str()) {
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

const fn default_warn_lines() -> usize {
    DEFAULT_WARN_LINES
}

const fn default_fail_lines() -> usize {
    DEFAULT_FAIL_LINES
}

const fn default_warn_dir_files() -> usize {
    DEFAULT_WARN_DIR_FILES
}

const fn default_max_dir_files() -> usize {
    DEFAULT_MAX_DIR_FILES
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowEntryOptions {
    #[serde(default)]
    reason: String,
    #[serde(default, alias = "cap")]
    max_lines: Option<usize>,
    #[serde(default)]
    max_files: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StructureOptions {
    #[serde(default = "default_warn_lines", alias = "warn")]
    warn_lines: usize,
    #[serde(default = "default_fail_lines", alias = "fail")]
    max_lines: usize,
    #[serde(default = "default_warn_dir_files")]
    warn_dir_files: usize,
    #[serde(default = "default_max_dir_files")]
    max_dir_files: usize,
    #[serde(default = "default_true")]
    single_integration_binary: bool,
    #[serde(default)]
    allow: BTreeMap<String, AllowEntryOptions>,
}

impl Default for StructureOptions {
    fn default() -> Self {
        Self {
            warn_lines: DEFAULT_WARN_LINES,
            max_lines: DEFAULT_FAIL_LINES,
            warn_dir_files: DEFAULT_WARN_DIR_FILES,
            max_dir_files: DEFAULT_MAX_DIR_FILES,
            single_integration_binary: true,
            allow: BTreeMap::new(),
        }
    }
}

fn parse_structure_config(plan: &Plan) -> Result<StructureConfig, KibanError> {
    let opts: StructureOptions = parse_rule_config(plan, RUST_STRUCTURE_RULE)?;
    if opts.max_lines > 0 && opts.warn_lines > opts.max_lines {
        return Err(KibanError::Plan(format!(
            "{RUST_STRUCTURE_RULE}: max_lines ({}) must be at least warn_lines ({})",
            opts.max_lines, opts.warn_lines
        )));
    }
    if opts.max_dir_files > 0 && opts.warn_dir_files > opts.max_dir_files {
        return Err(KibanError::Plan(format!(
            "{RUST_STRUCTURE_RULE}: max_dir_files ({}) must be at least warn_dir_files ({})",
            opts.max_dir_files, opts.warn_dir_files
        )));
    }

    let mut allow = BTreeMap::new();
    let mut missing_reason_paths = Vec::new();
    for (path, entry) in opts.allow {
        let reason = entry.reason.trim();
        if reason.is_empty() {
            missing_reason_paths.push(path);
            continue;
        }
        allow.insert(
            path,
            AllowEntry {
                reason: reason.to_owned(),
                max_lines: entry.max_lines,
                max_files: entry.max_files,
            },
        );
    }

    Ok(StructureConfig {
        warn_lines: opts.warn_lines,
        fail_lines: opts.max_lines,
        warn_dir_files: opts.warn_dir_files,
        max_dir_files: opts.max_dir_files,
        single_integration_binary: opts.single_integration_binary,
        allow,
        missing_reason_paths,
    })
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
        let explicit_base = if enclosing_mods.is_empty() { owner_dir } else { &base };
        return vec![normalize_rel_path(explicit_base, rel)];
    }
    vec![
        normalize_rel_path(&base, &format!("{mod_name}.rs")),
        normalize_rel_path(&base, &format!("{mod_name}/mod.rs")),
    ]
}

pub(super) fn normalize_rel_path(base: &str, rel: &str) -> String {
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
    if dir.is_empty() { leaf.to_owned() } else { format!("{dir}/{leaf}") }
}

fn has_src_component(rel_path: &str) -> bool {
    rel_path.split('/').any(|part| part == "src")
}

fn parent_dir(rel_path: &str) -> &str {
    rel_path.rsplit_once('/').map_or("", |(parent, _)| parent)
}
