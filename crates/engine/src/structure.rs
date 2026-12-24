//! Checks for Rust file sizes, folder counts, and test layout.

mod cargo_guards;
mod limits;
mod manifest;
mod polyglot;

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::Path;

use kiban_core::cache::FileStructureSummary;
use kiban_core::diagnostic::{Diagnostic, Span};
use kiban_core::error::KibanError;
use kiban_core::fs_path::parent_dir;
use kiban_core::pack::RUST_PACKS;
use kiban_core::plan::{Plan, Severity};
use kiban_syntax::rust_scope::is_cfg_test_only_attribute;
use kiban_syntax::{Node, Tree};
use serde::Deserialize;

use self::cargo_guards::{
    CargoParentPathOptions, FixtureSuffixOptions, MuslAllocatorOptions,
    evaluate_cargo_parent_paths, evaluate_fixture_suffixes, evaluate_musl_allocator,
};
pub use self::limits::BaselineFile;
pub(crate) use self::limits::load_baseline;
use self::limits::{
    LineLimitScope, classify_test_only_files, evaluate_dir_limits, evaluate_line_limits,
};
use self::manifest::{evaluate_integration_binaries, manifest_crate_roots};
pub use self::polyglot::{CODE_STRUCTURE_RULE, evaluate_polyglot_structure};
use crate::checks::{ThresholdPair, ThresholdSpec, parse_rule_config};
use crate::files::DiscoveredFile;

/// Rule ID emitted by native Rust structure checks.
pub const RUST_STRUCTURE_RULE: &str = "rust/structure";

pub(super) const BASELINE_REL_PATH: &str = ".kiban/baseline.toml";

const RUST_STRUCTURE_ALIAS: &str = "rust:structure";
const DEFAULT_WARN_LINES: usize = 500;
const DEFAULT_FAIL_LINES: usize = 800;
const DEFAULT_TEST_WARN_LINES: usize = 500;
const DEFAULT_TEST_FAIL_LINES: usize = 800;
const DEFAULT_WARN_DIR_FILES: usize = 8;
const DEFAULT_MAX_DIR_FILES: usize = 12;

#[derive(Debug)]
pub(super) struct AllowEntry {
    pub(super) reason: String,
    pub(super) max_lines: Option<usize>,
    pub(super) max_files: Option<usize>,
}

#[derive(Debug)]
pub(in crate::structure) struct StructureConfig {
    pub(in crate::structure) warn_lines: usize,
    pub(in crate::structure) fail_lines: usize,
    pub(in crate::structure) test_warn_lines: usize,
    pub(in crate::structure) test_fail_lines: usize,
    pub(in crate::structure) warn_dir_files: usize,
    pub(in crate::structure) max_dir_files: usize,
    pub(in crate::structure) single_integration_binary: bool,
    pub(in crate::structure) cargo_parent_paths: CargoParentPathOptions,
    pub(in crate::structure) fixture_suffixes: FixtureSuffixOptions,
    pub(in crate::structure) musl_allocator: MuslAllocatorOptions,
    pub(in crate::structure) allow: BTreeMap<String, AllowEntry>,
    pub(in crate::structure) missing_reason_paths: Vec<String>,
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
                    while let Some(prev_row) = start_row.checked_sub(1)
                        && lines
                            .get(prev_row)
                            .is_some_and(|line| line.trim_start().starts_with("#["))
                    {
                        start_row = prev_row;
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
    let mut measured_tests: BTreeMap<&str, usize> = BTreeMap::new();
    for (path, summary) in summaries {
        if has_src_component(path) {
            if test_only_files.contains(path.as_str()) {
                measured_tests.insert(path.as_str(), summary.total_lines);
            } else {
                let non_test = summary
                    .total_lines
                    .saturating_sub(summary.inline_test_lines);
                measured.insert(path.as_str(), non_test);
            }
        } else if has_tests_component(path) {
            measured_tests.insert(path.as_str(), summary.total_lines);
        }
    }

    let mut dir_counts: BTreeMap<String, usize> = BTreeMap::new();
    for path in measured.keys() {
        let dir = parent_dir(path);
        *dir_counts.entry(dir.to_owned()).or_insert(0) += 1;
    }

    let baseline = load_baseline(repo_root, &mut out);
    evaluate_line_limits(
        LineLimitScope::Source,
        &measured,
        &config,
        &baseline.files,
        &mut out,
    );
    evaluate_line_limits(
        LineLimitScope::Test,
        &measured_tests,
        &config,
        &baseline.test_files,
        &mut out,
    );
    evaluate_dir_limits(&dir_counts, &config, &baseline.directories, &mut out);

    if config.single_integration_binary {
        out.extend(evaluate_integration_binaries(repo_root, discovered)?);
    }
    evaluate_cargo_parent_paths(
        repo_root,
        discovered,
        &config.cargo_parent_paths,
        &config.fixture_suffixes.fixture_globs,
        &mut out,
    )?;
    evaluate_fixture_suffixes(discovered, &config.fixture_suffixes, &mut out)?;
    evaluate_musl_allocator(repo_root, discovered, &config.musl_allocator, &mut out)?;

    Ok(out)
}

pub(super) fn structure_diag(
    path: &str,
    severity: Severity,
    message: String,
    note: Option<String>,
) -> Diagnostic {
    Diagnostic::builder()
        .rule_id(RUST_STRUCTURE_RULE)
        .path(path)
        .span(Span {
            byte_start: 0,
            byte_end: 0,
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
        })
        .severity(severity)
        .message(message)
        .maybe_note(note)
        .build()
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
#[serde(default, deny_unknown_fields)]
struct StructureOptions {
    #[serde(alias = "warn")]
    warn_lines: Option<usize>,
    #[serde(alias = "fail")]
    max_lines: Option<usize>,
    test_warn_lines: Option<usize>,
    test_max_lines: Option<usize>,
    warn_dir_files: Option<usize>,
    max_dir_files: Option<usize>,
    #[serde(default = "default_true")]
    single_integration_binary: bool,
    cargo_parent_paths: CargoParentPathOptions,
    fixture_suffixes: FixtureSuffixOptions,
    musl_allocator: MuslAllocatorOptions,
    allow: BTreeMap<String, AllowEntryOptions>,
}

impl Default for StructureOptions {
    fn default() -> Self {
        Self {
            warn_lines: None,
            max_lines: None,
            test_warn_lines: None,
            test_max_lines: None,
            warn_dir_files: None,
            max_dir_files: None,
            single_integration_binary: true,
            cargo_parent_paths: CargoParentPathOptions::default(),
            fixture_suffixes: FixtureSuffixOptions::default(),
            musl_allocator: MuslAllocatorOptions::default(),
            allow: BTreeMap::new(),
        }
    }
}

fn parse_structure_config(plan: &Plan) -> Result<StructureConfig, KibanError> {
    let opts: StructureOptions = parse_rule_config(plan, RUST_STRUCTURE_RULE)?;
    let lines = ThresholdPair::resolve(ThresholdSpec {
        rule: RUST_STRUCTURE_RULE,
        warn_key: "warn_lines",
        fail_key: "max_lines",
        warn: opts.warn_lines,
        fail: opts.max_lines,
        default_warn: DEFAULT_WARN_LINES,
        default_fail: DEFAULT_FAIL_LINES,
        upper_bound: None,
    })?;
    let test_lines = ThresholdPair::resolve(ThresholdSpec {
        rule: RUST_STRUCTURE_RULE,
        warn_key: "test_warn_lines",
        fail_key: "test_max_lines",
        warn: opts.test_warn_lines,
        fail: opts.test_max_lines,
        default_warn: DEFAULT_TEST_WARN_LINES,
        default_fail: DEFAULT_TEST_FAIL_LINES,
        upper_bound: None,
    })?;
    let dirs = ThresholdPair::resolve(ThresholdSpec {
        rule: RUST_STRUCTURE_RULE,
        warn_key: "warn_dir_files",
        fail_key: "max_dir_files",
        warn: opts.warn_dir_files,
        fail: opts.max_dir_files,
        default_warn: DEFAULT_WARN_DIR_FILES,
        default_fail: DEFAULT_MAX_DIR_FILES,
        upper_bound: None,
    })?;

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
        warn_lines: lines.warn.map_or(0, NonZeroUsize::get),
        fail_lines: lines.fail.map_or(0, NonZeroUsize::get),
        test_warn_lines: test_lines.warn.map_or(0, NonZeroUsize::get),
        test_fail_lines: test_lines.fail.map_or(0, NonZeroUsize::get),
        warn_dir_files: dirs.warn.map_or(0, NonZeroUsize::get),
        max_dir_files: dirs.fail.map_or(0, NonZeroUsize::get),
        single_integration_binary: opts.single_integration_binary,
        cargo_parent_paths: opts.cargo_parent_paths,
        fixture_suffixes: opts.fixture_suffixes,
        musl_allocator: opts.musl_allocator,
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

fn has_tests_component(rel_path: &str) -> bool {
    rel_path.split('/').any(|part| part == "tests")
}
