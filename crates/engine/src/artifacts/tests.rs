mod fixture;

use std::collections::BTreeMap;

use indoc::indoc;
use kiban_core::{
    diagnostic::{OutputFormat, write_diagnostics},
    plan::{
        ArtifactsConfig, AuditLevel, CompilerJsonFormat, CompilerJsonMapping, CompilerJsonSpec,
        DisableConfig, IgnoreConfig, IgnoreEntry, Severity,
    },
};
use rstest::rstest;
use serde_json::{Value, json};

use self::fixture::TestDir;
use super::{
    ARTIFACT_EVIDENCE_RULE, EvidenceRequirement, MISSING_ARTIFACT_RULE, expand_artifact_patterns,
    load_all_artifacts, parse_compiler_json_str,
};

#[test]
fn cargo_json_obeys_ignore_inline_disable_baseline_and_sarif_output() {
    let dir = TestDir::new();
    dir.write_str(
        "src/lib.rs",
        indoc! {"
            // kiban-disable-next-line compiler/cargo/unused_variables -- fixture
            pub fn muted() { let x = 1; }
            pub fn baselined() {}
            pub fn new_warn() {}
        "},
    );
    dir.write_str("gen/auto.rs", "pub fn gen_fn() {}\n");
    dir.write_str(
        ".kiban/baseline.toml",
        indoc! {r#"
            [diagnostics]
            "src/lib.rs::compiler/cargo/dead_code" = 1
        "#},
    );

    let cargo_ndjson = [
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "unused variable: `x`",
                "code": { "code": "unused_variables" },
                "spans": [{
                    "file_name": "src/lib.rs",
                    "line_start": 2, "column_start": 22,
                    "line_end": 2, "column_end": 23,
                    "byte_start": 0, "byte_end": 1,
                    "is_primary": true
                }]
            }
        }),
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "function `baselined` is never used",
                "code": { "code": "dead_code" },
                "spans": [{
                    "file_name": "src/lib.rs",
                    "line_start": 3, "column_start": 8,
                    "line_end": 3, "column_end": 17,
                    "byte_start": 0, "byte_end": 1,
                    "is_primary": true
                }]
            }
        }),
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "function `new_warn` is never used",
                "code": { "code": "dead_code" },
                "spans": [{
                    "file_name": "src/lib.rs",
                    "line_start": 4, "column_start": 8,
                    "line_end": 4, "column_end": 16,
                    "byte_start": 0, "byte_end": 1,
                    "is_primary": true
                }]
            }
        }),
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "ignored file warning",
                "code": { "code": "dead_code" },
                "spans": [{
                    "file_name": "gen/auto.rs",
                    "line_start": 1, "column_start": 1,
                    "line_end": 1, "column_end": 5,
                    "byte_start": 0, "byte_end": 1,
                    "is_primary": true
                }]
            }
        }),
    ]
    .into_iter()
    .map(|v| serde_json::to_string(&v).expect("json line"))
    .collect::<Vec<_>>()
    .join("\n");
    dir.write_str("target/check.json", &cargo_ndjson);

    let cfg = ArtifactsConfig {
        compiler_json: vec![CompilerJsonSpec {
            path: "target/check.json".to_owned(),
            format: CompilerJsonFormat::Cargo,
            mapping: None,
            severity_map: BTreeMap::new(),
        }],
        ..ArtifactsConfig::default()
    };
    let ignore_cfg = IgnoreConfig {
        entries: vec![IgnoreEntry {
            paths: vec!["gen/**".to_owned()],
            reason: Some("generated".to_owned()),
            task: None,
            on_unused: None,
        }],
        ..IgnoreConfig::default()
    };

    let outcome = load_all_artifacts(
        dir.path(),
        &cfg,
        &ignore_cfg,
        &DisableConfig::default(),
        EvidenceRequirement::FromPolicy,
    )
    .expect("load compiler json");

    assert_eq!(
        outcome.diagnostics.len(),
        1,
        "only the second non-baselined warning survives: {:?}",
        outcome.diagnostics
    );
    assert_eq!(
        outcome.diagnostics[0].message, "function `new_warn` is never used",
        "remaining warning message"
    );

    let mut sarif_buf = Vec::new();
    write_diagnostics(&outcome.diagnostics, OutputFormat::Sarif, &mut sarif_buf)
        .expect("write sarif");
    let sarif: Value = serde_json::from_slice(&sarif_buf).expect("valid sarif json");
    assert_eq!(sarif["version"], "2.1.0", "SARIF version");
    assert_eq!(
        sarif["runs"][0]["results"][0]["ruleId"], "compiler/cargo/dead_code",
        "SARIF ruleId"
    );
    assert_eq!(
        sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "src/lib.rs",
        "SARIF uri"
    );
}

#[rstest]
#[case::tsc(
    CompilerJsonFormat::Tsc,
    r#"[{"file":"src/app.ts","line":10,"column":3,"code":2322,"category":"error","message":"type mismatch"}]"#,
    "compiler/tsc/TS2322",
    Severity::Error,
    "src/app.ts",
    10
)]
#[case::go_vet(
    CompilerJsonFormat::Go,
    r#"{"example.com/app":{"printf":[{"posn":"pkg/main.go:14:9","message":"wrong verb"}]}}"#,
    "compiler/go/printf",
    Severity::Warn,
    "pkg/main.go",
    14
)]
#[case::go_build(
    CompilerJsonFormat::Go,
    r#"{"Action":"build-output","Output":"pkg/main.go:8:2: undefined: foo\n"}"#,
    "compiler/go/build",
    Severity::Error,
    "pkg/main.go",
    8
)]
#[case::pyright(
    CompilerJsonFormat::Pyright,
    r#"{"generalDiagnostics":[{"file":"app/main.py","severity":"error","message":"Cannot assign str to int","rule":"reportAssignmentType","range":{"start":{"line":4,"character":2},"end":{"line":4,"character":10}}}]}"#,
    "compiler/pyright/reportAssignmentType",
    Severity::Error,
    "app/main.py",
    5
)]
#[case::ruff(
    CompilerJsonFormat::Ruff,
    r#"[{"code":"F401","message":"`os` imported but unused","filename":"app/util.py","location":{"row":2,"column":8},"end_location":{"row":2,"column":10}}]"#,
    "compiler/ruff/F401",
    Severity::Error,
    "app/util.py",
    2
)]
#[case::swiftc(
    CompilerJsonFormat::Swiftc,
    r#"[{"file":"Sources/App/Main.swift","line":19,"column":5,"severity":"warning","code":"unused_value","message":"immutable value was never used"}]"#,
    "compiler/swiftc/unused_value",
    Severity::Warn,
    "Sources/App/Main.swift",
    19
)]
fn presets_parse_compiler_diagnostics(
    #[case] format: CompilerJsonFormat,
    #[case] payload: &str,
    #[case] expected_rule: &str,
    #[case] expected_severity: Severity,
    #[case] expected_path: &str,
    #[case] expected_line: usize,
) {
    let dir = TestDir::new();
    let spec = CompilerJsonSpec {
        path: "diag.json".to_owned(),
        format,
        mapping: None,
        severity_map: BTreeMap::new(),
    };
    let diags = parse_compiler_json_str(dir.path(), payload, &spec).expect("parse preset");
    assert_eq!(diags.len(), 1, "one diagnostic parsed");
    assert_eq!(diags[0].rule_id, expected_rule, "rule id");
    assert_eq!(diags[0].severity, expected_severity, "severity");
    assert_eq!(diags[0].path, expected_path, "path");
    assert_eq!(diags[0].span.line, expected_line, "line");
}

#[test]
fn custom_json_pointer_mapping_and_severity_map_apply() {
    let dir = TestDir::new();
    let payload = indoc! {r#"
        [
          {"loc":{"file":"src/db.rs","line":12,"col":4},"id":"SQL01","lvl":"critical","msg":"raw query"},
          {"loc":{"file":"src/db.rs","line":20,"col":1},"id":"SQL02","lvl":"muted","msg":"skip me"}
        ]
    "#};
    let mut severity_map = BTreeMap::new();
    severity_map.insert("critical".to_owned(), Severity::Error);
    severity_map.insert("muted".to_owned(), Severity::Off);

    let spec = CompilerJsonSpec {
        path: "custom.json".to_owned(),
        format: CompilerJsonFormat::Custom,
        mapping: Some(CompilerJsonMapping {
            path: "/loc/file".to_owned(),
            line: Some("/loc/line".to_owned()),
            col: Some("/loc/col".to_owned()),
            code: Some("/id".to_owned()),
            severity: Some("/lvl".to_owned()),
            message: "/msg".to_owned(),
        }),
        severity_map,
    };

    let diags = parse_compiler_json_str(dir.path(), payload, &spec).expect("parse custom");
    assert_eq!(diags.len(), 1, "severity_map off skips second entry");
    assert_eq!(diags[0].rule_id, "compiler/custom/SQL01", "custom rule_id");
    assert_eq!(diags[0].severity, Severity::Error, "custom severity");
    assert_eq!(diags[0].path, "src/db.rs", "custom path");
    assert_eq!(diags[0].span.line, 12, "custom line");
    assert_eq!(diags[0].span.column, 4, "custom col");
}

#[test]
fn missing_artifact_emits_notice_and_fails_require_evidence() {
    let dir = TestDir::new();
    let cfg = ArtifactsConfig {
        scip: vec!["index.scip".to_owned()],
        on_missing: AuditLevel::Warn,
        ..ArtifactsConfig::default()
    };
    let outcome = load_all_artifacts(
        dir.path(),
        &cfg,
        &IgnoreConfig::default(),
        &DisableConfig::default(),
        EvidenceRequirement::RequireEvidence,
    )
    .expect("load missing artifact");

    assert!(
        outcome
            .diagnostics
            .iter()
            .any(|d| d.rule_id == MISSING_ARTIFACT_RULE && d.severity == Severity::Warn),
        "missing artifact warning emitted"
    );
    assert!(
        outcome.diagnostics.iter().any(|d| {
            d.rule_id == ARTIFACT_EVIDENCE_RULE
                && d.severity == Severity::Error
                && d.path == "index.scip"
        }),
        "require_evidence emits coverage-gap error naming index.scip"
    );
}

#[test]
fn expand_artifact_patterns_roots_globs_at_literal_prefix_and_skips_heavy_dirs() {
    let dir = TestDir::new();
    dir.write_str("target/scip/app.scip", "scip");
    dir.write_str("target/debug/ignored.scip", "ignored");
    dir.write_str("node_modules/pkg/ignored.scip", "ignored");
    dir.write_str("reports/a.scip", "a");
    dir.write_str("reports/b.json", "[]");

    let patterns = vec![
        "target/scip/*.scip".to_owned(),
        "**/*.scip".to_owned(),
        "reports/*.json".to_owned(),
        "reports/*.missing".to_owned(),
    ];
    let expanded = expand_artifact_patterns(dir.path(), &patterns).expect("expand globs");
    let rels: Vec<&str> = expanded
        .matched
        .iter()
        .map(|(_, rel)| rel.as_str())
        .collect();

    assert_eq!(
        rels,
        vec!["target/scip/app.scip", "reports/a.scip", "reports/b.json"],
        "literal prefix finds target/scip/*.scip while repo-wide glob skips target/debug and node_modules"
    );
    assert_eq!(
        expanded.missing,
        vec!["reports/*.missing".to_owned()],
        "unmatched sibling glob in shared walk root reported missing"
    );
}

#[test]
fn expand_artifact_patterns_keeps_heavy_dir_when_pattern_names_it() {
    let dir = TestDir::new();
    dir.write_str("target/out/index.scip", "scip");
    dir.write_str("build/out/index.scip", "scip");
    dir.write_str("sub/target/index.scip", "scip");
    dir.write_str("node_modules/pkg/ignored.scip", "ignored");

    let patterns = vec![
        "{target,build}/**/*.scip".to_owned(),
        "**/target/index.scip".to_owned(),
    ];
    let expanded = expand_artifact_patterns(dir.path(), &patterns).expect("expand globs");
    let rels: Vec<&str> = expanded
        .matched
        .iter()
        .map(|(_, rel)| rel.as_str())
        .collect();

    assert_eq!(
        rels,
        vec![
            "build/out/index.scip",
            "target/out/index.scip",
            "sub/target/index.scip",
        ],
        "patterns mentioning target traverse target while still pruning unmentioned heavy dirs"
    );
    assert!(expanded.missing.is_empty(), "all patterns matched");
}
