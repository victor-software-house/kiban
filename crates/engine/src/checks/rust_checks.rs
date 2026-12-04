//! Native Rust repository checks (`rust/toolchain`, `rust/docs`,
//! `rust/features`, `rust/versions`, and `rust/semver`).

use std::path::Path;
use std::process::Command;
use std::{env, fmt, fs};

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use regex::Regex;
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use toml::Value as TomlValue;
use toml::map::Map as TomlMap;

use super::{
    Selector, file_diag, line_span, normalize_id, pack_or_selector_active, parse_rule_config,
    rule_selected,
};
use crate::files::DiscoveredFile;

const RUST_PACKS: &[&str] = &[
    "@std/rust",
    "@std/rust-crate",
    "@std/rust-workspace",
    "rust",
];

/// Rule ID for pinned Rust toolchain agreement across `mise.toml`,
/// `rust-toolchain.toml`, and `Cargo.toml`.
pub const RUST_TOOLCHAIN_RULE: &str = "rust/toolchain";
/// Rule ID for docs.rs metadata, `doc_cfg`, and pedantic/doc-lint guards.
pub const RUST_DOCS_RULE: &str = "rust/docs";
/// Rule ID for compiling advertised Cargo feature sets.
pub const RUST_FEATURES_RULE: &str = "rust/features";
/// Rule ID for manifest version checks via `verctl check versions`.
pub const RUST_VERSIONS_RULE: &str = "rust/versions";
/// Rule ID for public API compatibility via `verctl semver`.
pub const RUST_SEMVER_RULE: &str = "rust/semver";

/// Evaluates active native Rust checks (`rust/toolchain`, `rust/docs`, and
/// when explicitly selected, `rust/features`, `rust/versions`, `rust/semver`).
///
/// # Errors
///
/// Fails with [`KibanError`] when reading repository files fails.
pub fn evaluate_rust_checks(
    repo_root: &Path,
    plan: &Plan,
    discovered: &[DiscoveredFile],
    selectors: &[Selector],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();

    if pack_or_selector_active(plan, selectors, RUST_PACKS, "rust") {
        if rule_selected(plan, selectors, RUST_TOOLCHAIN_RULE)
            && should_run_in_process_rust_check(repo_root, selectors, RUST_TOOLCHAIN_RULE)
        {
            out.extend(check_rust_toolchain(repo_root, discovered)?);
        }
        if rule_selected(plan, selectors, RUST_DOCS_RULE)
            && should_run_in_process_rust_check(repo_root, selectors, RUST_DOCS_RULE)
        {
            out.extend(check_rust_docs(repo_root, discovered)?);
        }
    }

    // Subprocess-backed Rust checks run only when explicitly targeted by a
    // selector so offline AST checks stay fast and zero-subprocess by default.
    if explicit_selector_match(selectors, plan, RUST_FEATURES_RULE) {
        out.extend(run_rust_features(repo_root, plan)?);
    }
    if explicit_selector_match(selectors, plan, RUST_VERSIONS_RULE) {
        out.extend(run_rust_versions(repo_root)?);
    }
    if explicit_selector_match(selectors, plan, RUST_SEMVER_RULE) {
        out.extend(run_rust_semver(repo_root)?);
    }

    Ok(out)
}

fn should_run_in_process_rust_check(
    repo_root: &Path,
    selectors: &[Selector],
    rule_id: &str,
) -> bool {
    if selectors.iter().any(|sel| sel.matches_id(rule_id)) {
        return true;
    }
    repo_root.join("Cargo.toml").is_file()
}

fn explicit_selector_match(selectors: &[Selector], plan: &Plan, rule_id: &str) -> bool {
    !selectors.is_empty()
        && selectors.iter().any(|sel| {
            let text = normalize_id(sel.as_str());
            text != "all" && !text.ends_with('*') && sel.matches_id(rule_id)
        })
        && rule_selected(plan, selectors, rule_id)
}

/// Checks that `mise.toml`, `rust-toolchain.toml`, and every workspace
/// `Cargo.toml` `rust-version` pin the exact same stable Rust version.
///
/// # Errors
///
/// Fails with [`KibanError`] when reading manifest files fails.
pub fn check_rust_toolchain(
    repo_root: &Path,
    discovered: &[DiscoveredFile],
) -> Result<Vec<Diagnostic>, KibanError> {
    let mut out = Vec::new();
    let mise_rust = read_mise_rust_version(repo_root)?;
    let toolchain_channel = read_rust_toolchain_channel(repo_root)?;

    if let (Some(mise_ver), Some(tc_ver)) = (&mise_rust, &toolchain_channel)
        && mise_ver != tc_ver
    {
        out.push(file_diag(
            RUST_TOOLCHAIN_RULE,
            "rust-toolchain.toml",
            Severity::Error,
            format!("mise.toml pins rust {mise_ver}, but rust-toolchain.toml pins {tc_ver}"),
            Some("Align [tools].rust in mise.toml with [toolchain].channel.".to_owned()),
        ));
    }

    let Some(expected_version) = toolchain_channel.or(mise_rust) else {
        return Ok(out);
    };

    let root_manifest_path = repo_root.join("Cargo.toml");
    let root_workspace_rust_version = if root_manifest_path.is_file() {
        let raw = fs::read_to_string(&root_manifest_path)
            .map_err(|err| KibanError::io(&root_manifest_path, err))?;
        toml::from_str::<toml::Value>(&raw).ok().and_then(|doc| {
            doc.get("workspace")?
                .get("package")?
                .get("rust-version")?
                .as_str()
                .map(str::to_owned)
        })
    } else {
        None
    };

    for file in discovered {
        let is_manifest =
            file.display_path == "Cargo.toml" || file.display_path.ends_with("/Cargo.toml");
        if !is_manifest || is_fixture_manifest(&file.display_path) {
            continue;
        }
        let raw = fs::read_to_string(&file.path).map_err(|err| KibanError::io(&file.path, err))?;
        let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        let Some(pkg) = doc.get("package").and_then(toml::Value::as_table) else {
            continue;
        };
        let pkg_name = pkg
            .get("name")
            .and_then(toml::Value::as_str)
            .unwrap_or(&file.display_path);
        let actual = resolve_rust_version(pkg, root_workspace_rust_version.as_deref());
        if actual.as_deref() != Some(expected_version.as_str()) {
            let found = actual.as_deref().unwrap_or("<missing>");
            out.push(file_diag(
                RUST_TOOLCHAIN_RULE,
                &file.display_path,
                Severity::Error,
                format!(
                    "rust-version in {pkg_name} is {found}, differing from pinned stable {expected_version}"
                ),
                None,
            ));
        }
    }

    Ok(out)
}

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
            if let Ok(doc) = toml::from_str::<toml::Value>(&raw) {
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
    doc: &toml::Value,
    out: &mut Vec<Diagnostic>,
) -> Result<(), KibanError> {
    let Some(pkg) = doc.get("package").and_then(toml::Value::as_table) else {
        return Ok(());
    };
    if is_unpublished(pkg) {
        return Ok(());
    }

    let crate_dir = manifest_rel
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    let lib_rel = resolve_lib_root(repo_root, crate_dir, doc);
    let Some(lib_rel) = lib_rel else {
        return Ok(());
    };

    let pkg_name = pkg
        .get("name")
        .and_then(toml::Value::as_str)
        .unwrap_or(manifest_rel);
    let docs_rs = pkg
        .get("metadata")
        .and_then(|m| m.get("docs"))
        .and_then(|d| d.get("rs"))
        .and_then(toml::Value::as_table);

    let has_features_cfg = docs_rs.is_some_and(|tbl| {
        tbl.get("all-features").and_then(toml::Value::as_bool) == Some(true)
            || tbl.get("features").is_some_and(toml::Value::is_array)
    });
    let has_cap_lints_warn = docs_rs
        .and_then(|tbl| tbl.get("rustdoc-args"))
        .and_then(toml::Value::as_array)
        .is_some_and(|args| {
            args.windows(2).any(|pair| {
                pair[0].as_str() == Some("--cap-lints") && pair[1].as_str() == Some("warn")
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
        .and_then(toml::Value::as_table)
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

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RustFeaturesOptions {
    #[serde(default)]
    sets: Vec<FeatureSetEntry>,
}

#[derive(Debug)]
struct FeatureSetEntry(Vec<String>);

impl<'de> Deserialize<'de> for FeatureSetEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor;

        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = FeatureSetEntry;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a feature name string or list of feature names")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(FeatureSetEntry(vec![v.to_owned()]))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<String>()? {
                    items.push(item);
                }
                Ok(FeatureSetEntry(items))
            }
        }

        deserializer.deserialize_any(EntryVisitor)
    }
}

/// Runs `cargo check --locked --workspace --all-targets --no-default-features`
/// plus any feature sets configured under `configure "rust/features"`.
///
/// # Errors
///
/// Fails with [`KibanError`] if `configure "rust/features"` is invalid or
/// `cargo` cannot be spawned.
pub fn run_rust_features(repo_root: &Path, plan: &Plan) -> Result<Vec<Diagnostic>, KibanError> {
    let opts: RustFeaturesOptions = parse_rule_config(plan, RUST_FEATURES_RULE)?;
    let sets: Vec<Vec<String>> = opts
        .sets
        .into_iter()
        .map(|entry| entry.0)
        .filter(|items| !items.is_empty())
        .collect();

    let mut out = Vec::new();
    if let Some(diag) = run_cargo_feature_check(repo_root, None)? {
        out.push(diag);
        return Ok(out);
    }
    for set in sets {
        let joined = set.join(",");
        if let Some(diag) = run_cargo_feature_check(repo_root, Some(&joined))? {
            out.push(diag);
            break;
        }
    }
    Ok(out)
}

fn run_cargo_feature_check(
    repo_root: &Path,
    features: Option<&str>,
) -> Result<Option<Diagnostic>, KibanError> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(repo_root)
        .env("CARGO_TARGET_DIR", "target/features")
        .args([
            "check",
            "--locked",
            "--workspace",
            "--all-targets",
            "--no-default-features",
        ]);
    if let Some(feat) = features {
        cmd.args(["--features", feat]);
    }
    let output = cmd
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to execute cargo check: {err}")))?;
    if output.status.success() {
        return Ok(None);
    }
    let label = features.map_or_else(
        || "--no-default-features".to_owned(),
        |feat| format!("--no-default-features --features {feat}"),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let summary = stderr
        .lines()
        .find(|l| l.starts_with("error"))
        .unwrap_or("cargo check failed");
    Ok(Some(file_diag(
        RUST_FEATURES_RULE,
        "Cargo.toml",
        Severity::Error,
        format!("cargo check ({label}) failed: {summary}"),
        None,
    )))
}

/// Runs `verctl check versions` when a release config is present.
///
/// # Errors
///
/// Fails with [`KibanError`] if `verctl` cannot be spawned.
pub fn run_rust_versions(repo_root: &Path) -> Result<Vec<Diagnostic>, KibanError> {
    if let Ok(explicit) = env::var("VERCTL_CONFIG")
        && !explicit.is_empty()
    {
        if !repo_root.join(&explicit).is_file() {
            return Ok(vec![file_diag(
                RUST_VERSIONS_RULE,
                &explicit,
                Severity::Error,
                format!("VERCTL_CONFIG={explicit} names no file"),
                None,
            )]);
        }
    } else if !repo_root.join(".ctl/ver.yaml").is_file() {
        return Ok(Vec::new());
    }

    run_verctl_subcommand(
        repo_root,
        RUST_VERSIONS_RULE,
        &["check", "versions"],
        ".ctl/ver.yaml",
    )
}

/// Runs `verctl semver` against the repository's release config.
///
/// # Errors
///
/// Fails with [`KibanError`] if `verctl` cannot be spawned.
pub fn run_rust_semver(repo_root: &Path) -> Result<Vec<Diagnostic>, KibanError> {
    let config = env::var("VERCTL_CONFIG")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ".ctl/ver.yaml".to_owned());
    if !repo_root.join(&config).is_file() {
        return Ok(vec![file_diag(
            RUST_SEMVER_RULE,
            &config,
            Severity::Error,
            format!("no {config}: semver needs a release config"),
            None,
        )]);
    }
    run_verctl_subcommand(repo_root, RUST_SEMVER_RULE, &["semver"], &config)
}

fn run_verctl_subcommand(
    repo_root: &Path,
    rule_id: &str,
    args: &[&str],
    rel_path: &str,
) -> Result<Vec<Diagnostic>, KibanError> {
    let output = Command::new("verctl")
        .current_dir(repo_root)
        .args(args)
        .output()
        .map_err(|err| KibanError::Eval(format!("failed to execute verctl: {err}")))?;
    if output.status.success() {
        return Ok(Vec::new());
    }
    let detail = String::from_utf8_lossy(&output.stderr);
    let msg = detail.lines().find(|l| !l.trim().is_empty()).map_or_else(
        || format!("verctl {} failed", args.join(" ")),
        str::to_owned,
    );
    Ok(vec![file_diag(
        rule_id,
        rel_path,
        Severity::Error,
        msg,
        None,
    )])
}

fn read_mise_rust_version(repo_root: &Path) -> Result<Option<String>, KibanError> {
    let path = repo_root.join("mise.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|err| KibanError::io(&path, err))?;
    let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
        return Ok(None);
    };
    let Some(val) = doc.get("tools").and_then(|t| t.get("rust")) else {
        return Ok(None);
    };
    if let Some(s) = val.as_str() {
        return Ok(Some(s.to_owned()));
    }
    Ok(val
        .get("version")
        .and_then(toml::Value::as_str)
        .map(str::to_owned))
}

fn read_rust_toolchain_channel(repo_root: &Path) -> Result<Option<String>, KibanError> {
    let path = repo_root.join("rust-toolchain.toml");
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|err| KibanError::io(&path, err))?;
    let Ok(doc) = toml::from_str::<toml::Value>(&raw) else {
        return Ok(None);
    };
    Ok(doc
        .get("toolchain")
        .and_then(|t| t.get("channel"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned))
}

fn resolve_rust_version(
    pkg: &TomlMap<String, TomlValue>,
    workspace_ver: Option<&str>,
) -> Option<String> {
    let val = pkg.get("rust-version")?;
    if let Some(s) = val.as_str() {
        return Some(s.to_owned());
    }
    if val
        .as_table()
        .and_then(|t| t.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
    {
        return workspace_ver.map(str::to_owned);
    }
    None
}

fn is_unpublished(pkg: &TomlMap<String, TomlValue>) -> bool {
    match pkg.get("publish") {
        Some(toml::Value::Boolean(false)) => true,
        Some(toml::Value::Array(arr)) => arr.is_empty(),
        _ => false,
    }
}

fn resolve_lib_root(repo_root: &Path, crate_dir: &str, doc: &toml::Value) -> Option<String> {
    if let Some(lib_tbl) = doc.get("lib").and_then(toml::Value::as_table) {
        let rel = lib_tbl
            .get("path")
            .and_then(toml::Value::as_str)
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

fn is_fixture_manifest(rel_path: &str) -> bool {
    rel_path.contains("/tests/fixtures/")
        || rel_path.starts_with("tests/fixtures/")
        || rel_path.starts_with("testdata/")
        || rel_path.contains("/testdata/")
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
        let map_err = |err: regex::Error| KibanError::Eval(format!("docs regex error: {err}"));
        Ok(Self {
            missing_doc_attr: Regex::new(
                r"clippy\s*::\s*missing[-_](?:errors|panics)[-_]doc",
            )
            .map_err(map_err)?,
            missing_doc_key: Regex::new(
                r#"(?:^|[^A-Za-z0-9_-])["']?missing[-_](?:errors|panics)[-_]doc["']?\s*[\]=.]"#,
            )
            .map_err(map_err)?,
            pedantic_attr: Regex::new(r"clippy\s*::\s*pedanti[c]\b").map_err(map_err)?,
            pedantic_allow: Regex::new(
                r#"(?:^|[^A-Za-z0-9_-])["']?pedanti[c]["']?(?:\s*\.\s*level)?\s*=\s*(?:["']allow|\{[^}]*level\s*=\s*["']allow)"#,
            )
            .map_err(map_err)?,
            pedantic_table: Regex::new(r"\[(?:workspace\.)?lints\.clippy\.pedanti[c]\]")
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
            });
        }
    }
}
