//! Subprocess-backed Rust checks (`rust/features`, `rust/versions`,
//! `rust/semver`).

use std::path::Path;
use std::process::Command;
use std::{env, fmt};

use kiban_core::diagnostic::Diagnostic;
use kiban_core::error::KibanError;
use kiban_core::plan::{Plan, Severity};
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::super::{file_diag, parse_rule_config};
use super::{RUST_FEATURES_RULE, RUST_SEMVER_RULE, RUST_VERSIONS_RULE};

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
