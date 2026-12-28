mod fixture;

use indoc::indoc;
use kiban_core::plan::{AuditLevel, CompilerJsonFormat, DEFAULT_MAX_ARTIFACT_BYTES, Severity};
use rstest::rstest;

use self::fixture::eval_luau;

#[test]
fn artifacts_block_parses_all_fields_and_custom_mapping() {
    let luau = indoc! {r#"
        artifacts {
          scip = { "index.scip", "sub/*.scip" },
          lookup_tables = "target/symbols.lookup.json",
          compiler_json = {
            { path = "target/cargo.json", format = "cargo", severity_map = { warning = "error", note = "off" } },
            { path = "target/custom.json", format = "custom", mapping = { path = "/location/file", line = "/location/line", col = "/location/col", code = "/rule", severity = "/level", message = "/text" }, severity_map = { fatal = "error" } },
          },
          on_stale = "error",
          on_missing = "ignore",
          max_artifact_bytes = 65536,
          trust_unverified_hashes = true,
        }
    "#};
    let plan = eval_luau("full", luau).expect("valid artifacts block");

    let cfg = plan.resolve_artifacts().expect("resolved artifacts");
    assert_eq!(cfg.scip, vec!["index.scip", "sub/*.scip"], "scip globs");
    assert_eq!(
        cfg.lookup_tables,
        vec!["target/symbols.lookup.json"],
        "lookup_tables"
    );
    assert_eq!(cfg.compiler_json.len(), 2, "two compiler_json specs");
    assert_eq!(
        cfg.compiler_json[0].format,
        CompilerJsonFormat::Cargo,
        "first preset"
    );
    assert_eq!(
        cfg.compiler_json[0].severity_map.get("warning"),
        Some(&Severity::Error),
        "severity map override"
    );
    assert_eq!(
        cfg.compiler_json[1].format,
        CompilerJsonFormat::Custom,
        "second custom"
    );
    assert_eq!(
        cfg.compiler_json[1]
            .mapping
            .as_ref()
            .map(|m| m.path.as_str()),
        Some("/location/file"),
        "custom mapping path pointer"
    );
    assert_eq!(cfg.on_stale, AuditLevel::Error, "on_stale");
    assert_eq!(cfg.on_missing, AuditLevel::Ignore, "on_missing");
    assert_eq!(cfg.max_artifact_bytes, 65_536, "max_artifact_bytes");
    assert!(cfg.trust_unverified_hashes, "trust_unverified_hashes");
}

#[test]
fn empty_repo_keeps_default_artifacts_config() {
    let plan = eval_luau("defaults", r#"repo { default_branch = "main" }"#).expect("plan");
    let cfg = plan.resolve_artifacts().expect("resolved defaults");
    assert!(cfg.is_empty(), "no artifacts by default");
    assert_eq!(cfg.on_stale, AuditLevel::Warn, "default on_stale");
    assert_eq!(cfg.on_missing, AuditLevel::Warn, "default on_missing");
    assert_eq!(
        cfg.max_artifact_bytes, DEFAULT_MAX_ARTIFACT_BYTES,
        "default byte cap"
    );
    assert!(!cfg.trust_unverified_hashes, "default trust false");
}

#[test]
fn later_artifacts_block_resets_scalars_to_defaults_while_appending_lists() {
    assert_eq!(DEFAULT_MAX_ARTIFACT_BYTES, 134_217_728);
    let luau = indoc! {r#"
        artifacts {
          scip = "a.scip",
          on_stale = "error",
          on_missing = "ignore",
          max_artifact_bytes = 1024,
          trust_unverified_hashes = true,
        }
        artifacts {
          scip = "b.scip",
          on_stale = "warn",
          on_missing = "warn",
          max_artifact_bytes = 134217728,
          trust_unverified_hashes = false,
        }
    "#};
    let plan = eval_luau("reset", luau).expect("valid multi-block artifacts");
    let cfg = plan.resolve_artifacts().expect("resolved artifacts");
    assert_eq!(cfg.scip, vec!["a.scip", "b.scip"], "lists append");
    assert_eq!(cfg.on_stale, AuditLevel::Warn, "on_stale reset to warn");
    assert_eq!(cfg.on_missing, AuditLevel::Warn, "on_missing reset to warn");
    assert_eq!(
        cfg.max_artifact_bytes, DEFAULT_MAX_ARTIFACT_BYTES,
        "byte cap reset to default"
    );
    assert!(
        !cfg.trust_unverified_hashes,
        "trust_unverified_hashes reset to false"
    );
}

#[rstest]
#[case::custom_without_mapping(
    "missing_map",
    r#"artifacts { compiler_json = { { path = "a.json", format = "custom" } } }"#
)]
#[case::bad_pointer(
    "bad_ptr",
    r#"artifacts { compiler_json = { { path = "a.json", format = "custom", mapping = { path = "no_slash", message = "/msg" } } } }"#
)]
#[case::unknown_format(
    "bad_fmt",
    r#"artifacts { compiler_json = { { path = "a.json", format = "gcc" } } }"#
)]
#[case::bad_severity_map(
    "bad_sev",
    r#"artifacts { compiler_json = { { path = "a.json", format = "cargo", severity_map = { warning = "panic" } } } }"#
)]
#[case::zero_max_bytes("zero_cap", "artifacts { max_artifact_bytes = 0 }")]
#[case::unknown_option("unknown_key", "artifacts { nope = true }")]
fn artifacts_block_rejects_invalid_configs(#[case] name: &str, #[case] luau: &str) {
    assert!(
        eval_luau(name, luau).is_err(),
        "invalid artifacts config `{name}` must fail"
    );
}
