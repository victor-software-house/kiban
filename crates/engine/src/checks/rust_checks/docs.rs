//! Rust doc checks (`rust/docs`).

use std::{fs, path::Path};

use kiban_core::{diagnostic::Diagnostic, error::KibanError, plan::Severity};
use regex::Regex;
use toml::{Value as TomlValue, map::Map as TomlMap};

use super::{RUST_DOCS_RULE, is_fixture_manifest};
use crate::{
    checks::{file_diag, line_span},
    files::DiscoveredFile,
};

/// Checks `docs.rs` metadata, `#![cfg_attr(docsrs, feature(doc_cfg))]`, and
/// ensures pedantic and missing-error/panic doc lints stay at default levels.
///
/// # Errors
///
/// Fails with [`KibanError`] when reading files or compiling patterns fails.
pub fn check_rust_docs(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();
    let patterns = DocsLintPatterns::compile()?;

    for file in discovered {
        let path = &file.display_path;
        let is_manifest = path == "Cargo.toml" || path.ends_with("/Cargo.toml");
        if is_manifest && !is_fixture_manifest(path) {
            let raw =
                fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
            if let Ok(doc) = toml::from_str::<TomlValue>(&raw) {
                check_manifest_docs_rs(repo_root, path, &doc, &mut out)?;
            }
        }

        if is_docs_lint_scan_target(path) {
            let raw =
                fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
            scan_lint_downgrades(path, &raw, &patterns, &mut out);
        }
    }

    Ok(out)
}

fn check_manifest_docs_rs(
    repo_root: &Path,
    manifest_rel: &str,
    doc: &TomlValue,
    out: &mut Vec<Diagnostic>,
) -> Result<(), KibanError> {
    let crate_dir = manifest_rel
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    let Some((pkg, lib_rel)) = doc
        .get("package")
        .and_then(TomlValue::as_table)
        .filter(|pkg| !is_unpublished(pkg))
        .and_then(|pkg| Some((pkg, resolve_lib_root(repo_root, crate_dir, doc)?)))
    else {
        return Ok(());
    };

    let pkg_name = pkg
        .get("name")
        .and_then(TomlValue::as_str)
        .unwrap_or(manifest_rel);
    let docs_rs = pkg
        .get("metadata")
        .and_then(|m| m.get("docs"))
        .and_then(|d| d.get("rs"))
        .and_then(TomlValue::as_table);

    let has_features_cfg = docs_rs.is_some_and(|tbl| {
        tbl.get("all-features").and_then(TomlValue::as_bool) == Some(true)
            || tbl.get("features").is_some_and(TomlValue::is_array)
    });
    let has_cap_lints_warn = docs_rs
        .and_then(|tbl| tbl.get("rustdoc-args"))
        .and_then(TomlValue::as_array)
        .is_some_and(|args| {
            args.array_windows().any(|[first, second]| {
                first.as_str() == Some("--cap-lints") && second.as_str() == Some("warn")
            })
        });

    if !has_features_cfg || !has_cap_lints_warn {
        out.push(file_diag(
            RUST_DOCS_RULE,
            manifest_rel,
            Severity::Error,
            format!("[package.metadata.docs.rs] needs features and --cap-lints warn in {pkg_name}"),
            None,
        ));
    }

    let has_non_default_features = doc
        .get("features")
        .and_then(TomlValue::as_table)
        .is_some_and(|tbl| tbl.keys().any(|k| k != "default"));
    if has_non_default_features {
        let lib_abs = repo_root.join(&lib_rel);
        if lib_abs.is_file() {
            let content =
                fs::read_to_string(&lib_abs).map_err(|err| KibanError::io(&lib_abs, err))?;
            if !content.contains("#![cfg_attr(docsrs, feature(doc_cfg))]") {
                out.push(file_diag(
                    RUST_DOCS_RULE,
                    &lib_rel,
                    Severity::Error,
                    format!("no #![cfg_attr(docsrs, feature(doc_cfg))] in {lib_rel}"),
                    None,
                ));
            }
        }
    }

    Ok(())
}

fn is_unpublished(pkg: &TomlMap<String, TomlValue>) -> bool {
    match pkg.get("publish") {
        Some(TomlValue::Boolean(false)) => true,
        Some(TomlValue::Array(arr)) => arr.is_empty(),
        _ => false,
    }
}

fn resolve_lib_root(repo_root: &Path, crate_dir: &str, doc: &TomlValue) -> Option<String> {
    if let Some(lib_tbl) = doc.get("lib").and_then(TomlValue::as_table) {
        let rel = lib_tbl
            .get("path")
            .and_then(TomlValue::as_str)
            .unwrap_or("src/lib.rs");
        return Some(join_rel(crate_dir, rel));
    }
    let default_rel = join_rel(crate_dir, "src/lib.rs");
    repo_root
        .join(&default_rel)
        .is_file()
        .then_some(default_rel)
}

fn join_rel(dir: &str, leaf: &str) -> String {
    if dir.is_empty() { leaf.to_owned() } else { format!("{dir}/{leaf}") }
}

fn is_docs_lint_scan_target(path: &str) -> bool {
    let ext_match = Path::new(path).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("rs")
            || ext.eq_ignore_ascii_case("toml")
            || ext.eq_ignore_ascii_case("sh")
    });
    ext_match || path.starts_with("mise-tasks/") || path.starts_with(".config/mise/")
}

struct DocsLintPatterns {
    missing_doc_attr: Regex,
    missing_doc_key: Regex,
    pedantic_attr: Regex,
    pedantic_allow: Regex,
    pedantic_table: Regex,
}

impl DocsLintPatterns {
    fn compile() -> Result<Self, KibanError> {
        let map_err = |err: regex::Error| KibanError::operation("docs regex", err);
        Ok(Self {
            missing_doc_attr: Regex::new(
                r"clippy\s*::\s*missing[-_](?:errors|panics)[-_]doc",
            )
            .map_err(map_err)?,
            missing_doc_key: Regex::new(
                r#"(?:^|[^A-Za-z0-9_-])["']?missing[-_](?:errors|panics)[-_]doc["']?\s*(?:]|=|\.)"#,
            )
            .map_err(map_err)?,
            pedantic_attr: Regex::new(r"clippy\s*::\s*pedantic\b").map_err(map_err)?,
            pedantic_allow: Regex::new(
                r#"(?:^|[^A-Za-z0-9_-])["']?pedantic["']?(?:\s*\.\s*level)?\s*=\s*(?:["']allow|\{[^}]*level\s*=\s*["']allow)"#,
            )
            .map_err(map_err)?,
            pedantic_table: Regex::new(r"\[(?:workspace\.)?lints\.clippy\.pedantic]")
                .map_err(map_err)?,
        })
    }

    fn matches(&self, line: &str) -> bool {
        self.missing_doc_attr.is_match(line)
            || self.missing_doc_key.is_match(line)
            || self.pedantic_attr.is_match(line)
            || self.pedantic_allow.is_match(line)
            || self.pedantic_table.is_match(line)
    }
}

fn scan_lint_downgrades(
    path: &str,
    source: &str,
    patterns: &DocsLintPatterns,
    out: &mut Vec<Diagnostic>,
) {
    for (idx, line) in source.lines().enumerate() {
        if patterns.matches(line) {
            out.push(Diagnostic {
                rule_id: RUST_DOCS_RULE.to_owned(),
                path: path.to_owned(),
                span: line_span(source, idx + 1),
                severity: Severity::Error,
                message:
                    "keep clippy::missing_{errors,panics}_doc and pedantic at their default levels"
                        .to_owned(),
                note: None,
                fix: None,
                related: Vec::new(),
                rich_message: None,
                rich_note: None,
            });
        }
    }
}
