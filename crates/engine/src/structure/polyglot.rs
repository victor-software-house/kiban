//! File and folder line caps for non-Rust code.

use std::{collections::BTreeMap, fs, path::Path};

use globset::GlobSet;
use kiban_core::{
    diagnostic::{Diagnostic, Span},
    error::KibanError,
    fs_path::parent_dir,
    pack::CODE_PACKS,
    plan::{Plan, Severity},
};
use serde::Deserialize;

use crate::{
    checks::parse_rule_config,
    files::{DiscoveredFile, compile_glob_set},
};

/// Rule ID emitted by polyglot non-Rust file and directory structure checks.
pub const CODE_STRUCTURE_RULE: &str = "code/structure";

/// Line and folder limits for one language or glob override.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct LimitCap {
    pub(super) warn_lines: Option<usize>,
    pub(super) max_lines: Option<usize>,
    pub(super) warn_dir_files: Option<usize>,
    pub(super) max_dir_files: Option<usize>,
}

impl LimitCap {
    const fn new(
        warn_lines: Option<usize>,
        max_lines: Option<usize>,
        warn_dir_files: Option<usize>,
        max_dir_files: Option<usize>,
    ) -> Self {
        Self {
            warn_lines,
            max_lines,
            warn_dir_files,
            max_dir_files,
        }
    }
}

/// Glob-scoped override entry for non-Rust structure limits.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct GlobLimitOverride {
    pub(super) glob: String,
    #[serde(default)]
    pub(super) warn_lines: Option<usize>,
    #[serde(default)]
    pub(super) max_lines: Option<usize>,
    #[serde(default)]
    pub(super) warn_dir_files: Option<usize>,
    #[serde(default)]
    pub(super) max_dir_files: Option<usize>,
}

impl GlobLimitOverride {
    const fn cap(&self) -> LimitCap {
        LimitCap::new(
            self.warn_lines,
            self.max_lines,
            self.warn_dir_files,
            self.max_dir_files,
        )
    }
}

/// Declarative settings for `configure "code/structure" { ... }`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CodeStructureOptions {
    warn_lines: Option<usize>,
    max_lines: Option<usize>,
    warn_dir_files: Option<usize>,
    max_dir_files: Option<usize>,
    languages: BTreeMap<String, LimitCap>,
    overrides: Vec<GlobLimitOverride>,
}

impl CodeStructureOptions {
    const fn cap(&self) -> LimitCap {
        LimitCap::new(
            self.warn_lines,
            self.max_lines,
            self.warn_dir_files,
            self.max_dir_files,
        )
    }
}

struct CompiledGlobOverride {
    matcher: GlobSet,
    cap: LimitCap,
}

/// Evaluates declarative file-line and folder-count limits for non-Rust source
/// languages (TypeScript, JavaScript, Go, Swift, Nix, Shell, and Luau).
///
/// # Errors
///
/// Fails with [`KibanError::Plan`] or [`KibanError::Eval`] when config fields
/// or override globs are invalid.
pub fn evaluate_polyglot_structure(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
) -> Result<Vec<Diagnostic>, KibanError> {
    let pack_on = plan
        .packs
        .iter()
        .any(|pack| CODE_PACKS.contains(&pack.as_str()));
    if !pack_on
        || plan.disabled.contains(CODE_STRUCTURE_RULE)
        || !plan.overrides.contains_key(CODE_STRUCTURE_RULE)
    {
        return Ok(Vec::new());
    }

    let opts: CodeStructureOptions = parse_rule_config(plan, CODE_STRUCTURE_RULE)?;
    let global_cap = opts.cap();
    let compiled_overrides: Vec<CompiledGlobOverride> = opts
        .overrides
        .into_iter()
        .map(|ov| {
            let cap = ov.cap();
            let matcher = compile_glob_set(&[ov.glob])?;
            Ok(CompiledGlobOverride { matcher, cap })
        })
        .collect::<Result<Vec<_>, KibanError>>()?;

    let mut out = Vec::new();
    let mut dir_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut dir_caps: BTreeMap<(String, String), (Option<usize>, Option<usize>)> = BTreeMap::new();

    for file in discovered {
        let rel = file.display_path.as_str();
        let Some(lang_key) = non_rust_lang_key(rel) else {
            continue;
        };
        let cap = resolve_cap(
            lang_key,
            rel,
            &global_cap,
            &opts.languages,
            &compiled_overrides,
        );
        let dir = parent_dir(rel).to_owned();
        let bucket = (lang_key.to_owned(), dir);
        let file_dir_cap = (cap.warn_dir_files, cap.max_dir_files);
        dir_caps
            .entry(bucket.clone())
            .and_modify(|(warn, max)| {
                *warn = strictest_cap(*warn, file_dir_cap.0);
                *max = strictest_cap(*max, file_dir_cap.1);
            })
            .or_insert(file_dir_cap);
        *dir_counts.entry(bucket).or_insert(0) += 1;

        if cap.warn_lines.is_none() && cap.max_lines.is_none() {
            continue;
        }
        let Ok(text) = fs::read_to_string(repo_root.join(rel)) else {
            continue;
        };
        let lines = text.lines().count();
        check_metric(rel, lines, "lines", cap.warn_lines, cap.max_lines, &mut out);
    }

    for ((lang_key, dir), count) in dir_counts {
        let (warn_dir_files, max_dir_files) = dir_caps
            .get(&(lang_key, dir.clone()))
            .copied()
            .unwrap_or((None, None));
        check_metric(
            if dir.is_empty() { "." } else { &dir },
            count,
            "source files",
            warn_dir_files,
            max_dir_files,
            &mut out,
        );
    }

    Ok(out)
}

fn strictest_cap(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.min(y)),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    }
}

fn resolve_cap(
    lang_key: &str,
    rel_path: &str,
    global: &LimitCap,
    by_lang: &BTreeMap<String, LimitCap>,
    overrides: &[CompiledGlobOverride],
) -> LimitCap {
    let base = lookup_lang_cap(by_lang, lang_key).map_or(*global, |cap| overlay_cap(*global, cap));
    overrides
        .iter()
        .filter(|ov| ov.matcher.is_match(rel_path))
        .fold(base, |acc, ov| overlay_cap(acc, &ov.cap))
}

fn lookup_lang_cap<'a>(by_lang: &'a BTreeMap<String, LimitCap>, key: &str) -> Option<&'a LimitCap> {
    let aliases: &[&str] = match key {
        "typescript" => &["typescript", "ts", "tsx", "javascript", "js"],
        "go" => &["go"],
        "swift" => &["swift"],
        "nix" => &["nix"],
        "shell" => &["shell", "bash", "sh"],
        "luau" => &["luau"],
        _ => &[key],
    };
    aliases.iter().find_map(|alias| by_lang.get(*alias))
}

fn overlay_cap(base: LimitCap, over: &LimitCap) -> LimitCap {
    LimitCap {
        warn_lines: over.warn_lines.or(base.warn_lines),
        max_lines: over.max_lines.or(base.max_lines),
        warn_dir_files: over.warn_dir_files.or(base.warn_dir_files),
        max_dir_files: over.max_dir_files.or(base.max_dir_files),
    }
}

fn check_metric(
    target: &str,
    actual: usize,
    unit: &str,
    warn: Option<usize>,
    max: Option<usize>,
    out: &mut Vec<Diagnostic>,
) {
    match (warn, max) {
        (_, Some(limit)) if limit > 0 && actual > limit => {
            out.push(polyglot_diag(
                target,
                Severity::Error,
                format!("{target}: {actual} {unit} exceeds limit {limit}"),
            ));
        }
        (Some(w), Some(limit)) if w > 0 && limit > 0 && actual > w => {
            out.push(polyglot_diag(
                target,
                Severity::Warn,
                format!("{target}: {actual} {unit} (warns over {w}, fails over {limit})"),
            ));
        }
        (Some(w), _) if w > 0 && actual > w => {
            out.push(polyglot_diag(
                target,
                Severity::Warn,
                format!("{target}: {actual} {unit} (warns over {w})"),
            ));
        }
        _ => {}
    }
}

fn non_rust_lang_key(rel: &str) -> Option<&'static str> {
    let ext = Path::new(rel).extension()?.to_str()?;
    match ext.to_ascii_lowercase().as_str() {
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Some("typescript"),
        "go" => Some("go"),
        "swift" => Some("swift"),
        "nix" => Some("nix"),
        "sh" | "bash" => Some("shell"),
        "luau" => Some("luau"),
        _ => None,
    }
}

fn polyglot_diag(path: &str, severity: Severity, message: String) -> Diagnostic {
    Diagnostic {
        rule_id: CODE_STRUCTURE_RULE.to_owned(),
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
        note: Some(r#"Split cohesive modules or adjust configure "code/structure"."#.to_owned()),
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}
