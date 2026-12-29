use std::collections::BTreeMap;

use rstest::rstest;
use serde_json::json;

use super::{
    ArtifactsCliOverrides, ArtifactsConfig, ArtifactsLayer, CompilerJsonFormat,
    CompilerJsonMapping, CompilerJsonSpec, DEFAULT_MAX_ARTIFACT_BYTES,
};
use crate::{
    error::KibanError,
    plan::{AuditLevel, Plan, Severity},
};

#[test]
fn defaults_match_design_contract() {
    let cfg = ArtifactsConfig::default();
    assert!(cfg.is_empty(), "default config has no artifact inputs");
    assert!(cfg.is_default(), "default config matches is_default");
    assert_eq!(cfg.on_stale, AuditLevel::Warn, "default on_stale is warn");
    assert_eq!(
        cfg.on_missing,
        AuditLevel::Warn,
        "default on_missing is warn"
    );
    assert_eq!(
        cfg.max_artifact_bytes, DEFAULT_MAX_ARTIFACT_BYTES,
        "default cap is 128 MiB"
    );
    assert!(
        !cfg.trust_unverified_hashes,
        "trust_unverified_hashes defaults to false"
    );
    assert!(cfg.validate().is_ok(), "default config is valid");
}

#[rstest]
#[case::cargo("cargo", CompilerJsonFormat::Cargo)]
#[case::tsc("tsc", CompilerJsonFormat::Tsc)]
#[case::go("go", CompilerJsonFormat::Go)]
#[case::pyright("pyright", CompilerJsonFormat::Pyright)]
#[case::ruff("ruff", CompilerJsonFormat::Ruff)]
#[case::swiftc("swiftc", CompilerJsonFormat::Swiftc)]
#[case::custom("custom", CompilerJsonFormat::Custom)]
fn compiler_json_format_parses_known_literals(
    #[case] raw: &str,
    #[case] expected: CompilerJsonFormat,
) {
    assert_eq!(
        CompilerJsonFormat::parse(raw).expect("valid format"),
        expected,
        "parsed format"
    );
    assert_eq!(expected.as_str(), raw, "canonical string matches");
}

#[rstest]
#[case::unknown_format("gcc:out.json")]
#[case::missing_colon("cargo_out.json")]
#[case::empty_path("cargo:")]
#[case::custom_cli("custom:out.json")]
fn cli_compiler_json_arg_rejects_invalid_inputs(#[case] raw: &str) {
    assert!(
        CompilerJsonSpec::parse_cli_arg(raw).is_err(),
        "invalid --compiler-json {raw:?} must fail"
    );
}

#[rstest]
#[case::cargo(
    "cargo:target/check.json",
    CompilerJsonFormat::Cargo,
    "target/check.json"
)]
#[case::tsc("tsc:dist/tsc.json", CompilerJsonFormat::Tsc, "dist/tsc.json")]
#[case::go("go:build/vet.json", CompilerJsonFormat::Go, "build/vet.json")]
#[case::pyright(
    "pyright:reports/pyright.json",
    CompilerJsonFormat::Pyright,
    "reports/pyright.json"
)]
#[case::ruff(
    "ruff:reports/ruff.json",
    CompilerJsonFormat::Ruff,
    "reports/ruff.json"
)]
#[case::swiftc(
    "swiftc:build/swiftc.json",
    CompilerJsonFormat::Swiftc,
    "build/swiftc.json"
)]
fn cli_compiler_json_arg_parses_presets(
    #[case] raw: &str,
    #[case] expected_fmt: CompilerJsonFormat,
    #[case] expected_path: &str,
) {
    let spec = CompilerJsonSpec::parse_cli_arg(raw).expect("valid preset arg");
    assert_eq!(spec.format, expected_fmt, "format");
    assert_eq!(spec.path, expected_path, "path");
    assert!(spec.mapping.is_none(), "preset omits custom mapping");
}

#[rstest]
#[case::missing_path("", "/msg")]
#[case::missing_message("/file", "")]
#[case::no_leading_slash("file", "/msg")]
#[case::bad_tilde_escape("/file~2name", "/msg")]
#[case::dangling_tilde("/file~", "/msg")]
fn custom_mapping_rejects_invalid_pointers(#[case] path: &str, #[case] message: &str) {
    let spec = CompilerJsonSpec {
        path: "custom.json".to_owned(),
        format: CompilerJsonFormat::Custom,
        mapping: Some(CompilerJsonMapping {
            path: path.to_owned(),
            line: Some("/line".to_owned()),
            col: Some("/col".to_owned()),
            code: Some("/code".to_owned()),
            severity: Some("/level".to_owned()),
            message: message.to_owned(),
        }),
        severity_map: BTreeMap::new(),
    };
    assert!(
        spec.validate().is_err(),
        "invalid mapping ({path:?}, {message:?}) must fail"
    );
}

#[test]
fn custom_format_requires_mapping_and_zero_byte_cap_fails() {
    let missing_mapping = CompilerJsonSpec {
        path: "custom.json".to_owned(),
        format: CompilerJsonFormat::Custom,
        mapping: None,
        severity_map: BTreeMap::new(),
    };
    let err = missing_mapping
        .validate()
        .expect_err("custom format without mapping must fail");
    assert!(
        matches!(
            err,
            KibanError::InvalidOption {
                section: _,
                key: _,
                reason: _,
            }
        ),
        "expected InvalidOption, got {err:?}"
    );

    let zero_cap = ArtifactsConfig {
        max_artifact_bytes: 0,
        ..ArtifactsConfig::default()
    };
    let cap_err = zero_cap
        .validate()
        .expect_err("zero max_artifact_bytes must fail");
    assert!(
        matches!(
            cap_err,
            KibanError::OutOfRange {
                name: _,
                actual: _,
                constraint: _,
            }
        ),
        "expected OutOfRange, got {cap_err:?}"
    );
}

#[test]
fn plan_resolve_artifacts_merges_override_and_cli_wins() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "artifacts".to_owned(),
        json!({
            "scip": ["from-override.scip"],
            "on_stale": "warn",
            "max_artifact_bytes": 1024,
            "compiler_json": [{
                "path": "custom.json",
                "format": "custom",
                "mapping": {
                    "path": "/loc/file",
                    "line": "/loc/line",
                    "message": "/msg"
                },
                "severity_map": { "fatal": "error" }
            }]
        }),
    );
    plan.artifacts.scip.push("from-block.scip".to_owned());

    let resolved = plan.resolve_artifacts().expect("valid resolved artifacts");
    assert_eq!(
        resolved.scip,
        vec!["from-override.scip", "from-block.scip"],
        "scip entries merge in order"
    );
    assert_eq!(
        resolved.max_artifact_bytes, 1024,
        "override byte cap preserved"
    );
    assert_eq!(
        resolved.compiler_json[0].severity_map.get("fatal"),
        Some(&Severity::Error),
        "severity map parsed"
    );

    let with_cli = resolved.with_cli_overrides(ArtifactsCliOverrides {
        scip: vec!["from-cli.scip".to_owned()],
        lookup_tables: vec!["symbols.json".to_owned()],
        compiler_json: vec![
            CompilerJsonSpec::parse_cli_arg("cargo:target/check.json").expect("cargo arg"),
        ],
        on_stale: Some(AuditLevel::Error),
        on_missing: Some(AuditLevel::Ignore),
    });
    assert_eq!(with_cli.scip.len(), 3, "CLI appends scip path");
    assert_eq!(
        with_cli.lookup_tables,
        vec!["symbols.json"],
        "CLI lookup table applied"
    );
    assert_eq!(with_cli.compiler_json.len(), 2, "CLI appends compiler_json");
    assert_eq!(
        with_cli.on_stale,
        AuditLevel::Error,
        "CLI on_stale overrides config"
    );
    assert_eq!(
        with_cli.on_missing,
        AuditLevel::Ignore,
        "CLI on_missing overrides config"
    );
}

#[test]
fn later_artifacts_layer_can_explicitly_reset_scalars_back_to_defaults() {
    let mut plan = Plan::default();
    plan.overrides.insert(
        "artifacts".to_owned(),
        json!({
            "scip": ["first.scip"],
            "on_stale": "error",
            "on_missing": "ignore",
            "max_artifact_bytes": 1024,
            "trust_unverified_hashes": true
        }),
    );
    let reset_layer = ArtifactsLayer::from_json(&json!({
        "scip": ["second.scip"],
        "on_stale": "warn",
        "on_missing": "warn",
        "max_artifact_bytes": DEFAULT_MAX_ARTIFACT_BYTES,
        "trust_unverified_hashes": false
    }))
    .expect("parse reset layer");
    plan.artifacts.merge_from(&reset_layer);

    let resolved = plan.resolve_artifacts().expect("resolve reset artifacts");
    assert_eq!(
        resolved.scip,
        vec!["first.scip", "second.scip"],
        "lists append across layers"
    );
    assert_eq!(
        resolved.on_stale,
        AuditLevel::Warn,
        "explicit warn resets earlier error"
    );
    assert_eq!(
        resolved.on_missing,
        AuditLevel::Warn,
        "explicit warn resets earlier ignore"
    );
    assert_eq!(
        resolved.max_artifact_bytes, DEFAULT_MAX_ARTIFACT_BYTES,
        "explicit default cap resets earlier 1024"
    );
    assert!(
        !resolved.trust_unverified_hashes,
        "explicit false resets earlier true"
    );
}
