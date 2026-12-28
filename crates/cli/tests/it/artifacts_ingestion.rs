use std::{fs, io, path::Path, process::ExitCode};

use indoc::indoc;
use kiban_index::scip::symbol_role;
use serde_json::{Value, json};

use crate::common::{Suite, run_kiban_bin};

fn write_binary_fixture(root: &Path, rel: &str, bytes: &[u8]) -> io::Result<()> {
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&full, bytes)
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
}

fn push_tag(out: &mut Vec<u8>, field: u32, wire: u32) {
    push_varint(out, u64::from((field << 3) | wire));
}

fn push_bytes(out: &mut Vec<u8>, field: u32, payload: &[u8]) {
    push_tag(out, field, 2);
    push_varint(out, u64::try_from(payload.len()).unwrap_or(0));
    out.extend_from_slice(payload);
}

fn build_scip_fixture(rel_path: &str, text: &str, def_sym: &str, supertype: &str) -> Vec<u8> {
    let mut rel = Vec::new();
    push_bytes(&mut rel, 1, supertype.as_bytes());
    push_tag(&mut rel, 3, 0);
    push_varint(&mut rel, 1);

    let mut sym = Vec::new();
    push_bytes(&mut sym, 1, def_sym.as_bytes());
    push_bytes(&mut sym, 4, &rel);

    let mut range = Vec::new();
    push_varint(&mut range, 0);
    push_varint(&mut range, 0);
    push_varint(&mut range, 6);

    let mut occ = Vec::new();
    push_bytes(&mut occ, 1, &range);
    push_bytes(&mut occ, 2, def_sym.as_bytes());
    push_tag(&mut occ, 3, 0);
    push_varint(&mut occ, u64::from(symbol_role::DEFINITION));

    let mut doc = Vec::new();
    push_bytes(&mut doc, 1, rel_path.as_bytes());
    push_bytes(&mut doc, 2, &occ);
    push_bytes(&mut doc, 3, &sym);
    push_bytes(&mut doc, 5, text.as_bytes());

    let mut index = Vec::new();
    push_bytes(&mut index, 2, &doc);
    index
}

#[test]
fn fresh_scip_ingests_cleanly_and_stale_respects_cli_override() {
    let suite = Suite::new("scip-fresh-and-stale").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    let src = "pub struct Engine;\n";
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            artifacts {
                scip = { "index.scip" },
                on_stale = "warn",
            }
        "#},
    )
    .expect("init.luau");
    repo.file("src/lib.rs", src).expect("src/lib.rs");

    let scip_bytes = build_scip_fixture("src/lib.rs", src, "pkg/Engine#", "pkg/Runner#");
    write_binary_fixture(repo.path(), "index.scip", &scip_bytes).expect("write index.scip");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--json", "--no-cache"]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "fresh scip passes; stderr={stderr}"
    );
    let report: Value = serde_json::from_str(&stdout).expect("check json");
    assert_eq!(report["artifacts"]["scip_files"], 1, "one scip file loaded");
    assert_eq!(
        report["artifacts"]["fresh_documents"], 1,
        "one fresh document merged"
    );
    assert_eq!(
        report["artifacts"]["stale_documents"], 0,
        "zero stale documents"
    );

    // Mutate source on disk so embedded text hash becomes stale.
    repo.file("src/lib.rs", "pub struct EngineChanged;\n")
        .expect("mutate src/lib.rs");

    // Default Luau on_stale = "warn" exits 0 with warning.
    let (warn_code, warn_out, warn_err) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--json", "--no-cache"]);
    assert_eq!(
        warn_code,
        ExitCode::SUCCESS,
        "on_stale=warn exits 0; stderr={warn_err}"
    );
    let warn_json: Value = serde_json::from_str(&warn_out).expect("warn json");
    assert!(
        warn_json["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .any(|d| d["rule_id"] == "kiban/stale-artifact" && d["severity"] == "warn"),
        "stale artifact warning emitted: {warn_json}"
    );

    // CLI --on-stale-artifact error overrides Luau warn and exits non-zero.
    let (err_code, err_out, _err_stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--on-stale-artifact",
        "error",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(
        err_code,
        ExitCode::FAILURE,
        "CLI --on-stale-artifact error must fail"
    );
    let err_json: Value = serde_json::from_str(&err_out).expect("err json");
    assert!(
        err_json["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .any(|d| d["rule_id"] == "kiban/stale-artifact" && d["severity"] == "error"),
        "stale artifact promoted to error: {err_json}"
    );
}

#[test]
fn missing_configured_artifact_fails_under_require_evidence() {
    let suite = Suite::new("scip-missing-evidence").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            artifacts {
                scip = { "index.scip" },
                on_missing = "warn",
            }
        "#},
    )
    .expect("init.luau");
    repo.file("src/lib.rs", "pub fn ok() {}\n")
        .expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, _stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--require-evidence",
        "--json",
        "--no-cache",
    ]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "missing configured artifact must fail --require-evidence"
    );
    let report: Value = serde_json::from_str(&stdout).expect("json report");
    assert!(
        report["diagnostics"]
            .as_array()
            .expect("diags")
            .iter()
            .any(|d| {
                d["rule_id"] == "kiban/artifact-evidence"
                    && d["severity"] == "error"
                    && d["message"]
                        .as_str()
                        .is_some_and(|m| m.contains("index.scip"))
            }),
        "coverage-gap error must name index.scip: {report}"
    );
}

#[test]
fn oversized_artifact_triggers_clear_size_cap_error() {
    let suite = Suite::new("scip-size-cap").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    let src = "pub struct Big;\n";
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            artifacts {
                scip = { "index.scip" },
                max_artifact_bytes = 16,
            }
        "#},
    )
    .expect("init.luau");
    repo.file("src/lib.rs", src).expect("src/lib.rs");
    let scip_bytes = build_scip_fixture("src/lib.rs", src, "pkg/Big#", "pkg/T#");
    write_binary_fixture(repo.path(), "index.scip", &scip_bytes).expect("write oversized scip");

    let dir_str = repo.path().display().to_string();
    let (code, _stdout, stderr) = run_kiban_bin(&["check", "--dir", &dir_str, "--no-cache"]);
    assert_eq!(code, ExitCode::FAILURE, "oversized artifact must fail");
    assert!(
        stderr.contains("max_artifact_bytes"),
        "size-cap error must mention max_artifact_bytes, got stderr={stderr}"
    );
}

fn sample_cargo_ndjson() -> String {
    let items = [
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "baselined dead code",
                "code": { "code": "dead_code" },
                "spans": [{
                    "file_name": "src/lib.rs",
                    "line_start": 1, "column_start": 1,
                    "line_end": 1, "column_end": 10,
                    "byte_start": 0, "byte_end": 9,
                    "is_primary": true
                }]
            }
        }),
        json!({
            "reason": "compiler-message",
            "message": {
                "level": "warning",
                "message": "new dead code",
                "code": { "code": "dead_code" },
                "spans": [{
                    "file_name": "src/lib.rs",
                    "line_start": 2, "column_start": 1,
                    "line_end": 2, "column_end": 10,
                    "byte_start": 14, "byte_end": 23,
                    "is_primary": true
                }]
            }
        }),
    ];
    items
        .iter()
        .filter_map(|v| serde_json::to_string(v).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn cargo_json_filters_baseline_and_custom_json_maps_to_sarif() {
    let suite = Suite::new("compiler-json-e2e").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            artifacts {
                compiler_json = {
                    {
                        path = "target/custom.json",
                        format = "custom",
                        mapping = {
                            path = "/loc/file",
                            line = "/loc/line",
                            col = "/loc/col",
                            code = "/rule",
                            severity = "/sev",
                            message = "/msg",
                        },
                        severity_map = {
                            severe = "error",
                        },
                    },
                },
            }
        "#},
    )
    .expect("init.luau");
    repo.file(
        "src/lib.rs",
        indoc! {"
            pub fn a() {}
            pub fn b() {}
        "},
    )
    .expect("src/lib.rs");
    repo.file(
        ".kiban/baseline.toml",
        indoc! {r#"
            [diagnostics]
            "src/lib.rs::compiler/cargo/dead_code" = 1
        "#},
    )
    .expect("baseline.toml");
    repo.file("target/check.json", sample_cargo_ndjson())
        .expect("target/check.json");

    let custom_json = json!([
        {
            "loc": { "file": "src/lib.rs", "line": 2, "col": 5 },
            "rule": "CUSTOM_01",
            "sev": "severe",
            "msg": "custom mapped error"
        }
    ]);
    repo.file(
        "target/custom.json",
        serde_json::to_string_pretty(&custom_json).expect("custom json"),
    )
    .expect("target/custom.json");

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) = run_kiban_bin(&[
        "check",
        "--dir",
        &dir_str,
        "--compiler-json",
        "cargo:target/check.json",
        "--format",
        "sarif",
        "--no-cache",
    ]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "custom error must exit non-zero; stderr={stderr}"
    );
    let sarif: Value = serde_json::from_str(&stdout).expect("valid sarif");
    assert_eq!(sarif["version"].as_str(), Some("2.1.0"), "SARIF 2.1.0");
    let results = sarif["runs"][0]["results"].as_array().expect("results");
    assert_eq!(
        results.len(),
        2,
        "one baselined cargo warning skipped, one new cargo warning + one custom error remain: {sarif}"
    );
    assert!(
        results
            .iter()
            .any(|r| r["ruleId"] == "compiler/cargo/dead_code"
                && r["message"]["text"] == "new dead code"),
        "remaining new cargo warning present"
    );
    assert!(
        results
            .iter()
            .any(|r| r["ruleId"] == "compiler/custom/CUSTOM_01" && r["level"] == "error"),
        "custom mapped diagnostic present"
    );
}

#[test]
fn arch_scip_raises_reachability_confidence_and_stale_fails_require_evidence() {
    let suite = Suite::new("arch-scip-reachability").expect("suite");
    let repo = suite.scenario("repo").expect("scenario");
    let main_src = "fn main() {}\n";
    let orphan_src = "pub fn orphan_fn() {}\n";
    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            repo { default_branch = "main" }
            configure "reachability" {
                min_confidence = 75,
            }
        "#},
    )
    .expect("init.luau");
    repo.file("src/main.rs", main_src).expect("src/main.rs");
    repo.file("src/orphan.rs", orphan_src)
        .expect("src/orphan.rs");

    let dir_str = repo.path().display().to_string();
    // Without an index file, orphaned module scores 70 (< 75), so zero
    // findings.
    let (base_code, base_out, base_err) = run_kiban_bin(&["arch", "--dir", &dir_str, "--json"]);
    assert_eq!(base_code, ExitCode::SUCCESS, "stderr={base_err}");
    let base_json: Value = serde_json::from_str(&base_out).expect("base arch json");
    assert_eq!(
        base_json["report"]["reachability"]["findings"]
            .as_array()
            .map(Vec::len),
        Some(0),
        "structural confidence 70 stays below threshold 75"
    );

    // With a fresh verified index, orphaned module lifts 70 -> 90 (>= 75).
    let scip_bytes = build_scip_fixture("src/orphan.rs", orphan_src, "pkg/orphan_fn().", "pkg/T#");
    write_binary_fixture(repo.path(), "index.scip", &scip_bytes).expect("write index.scip");

    let (scip_code, scip_out, scip_err) = run_kiban_bin(&[
        "arch",
        "--dir",
        &dir_str,
        "--scip",
        "index.scip",
        "--explain",
        "--json",
    ]);
    assert_eq!(scip_code, ExitCode::SUCCESS, "stderr={scip_err}");
    let scip_json: Value = serde_json::from_str(&scip_out).expect("scip arch json");
    let findings = scip_json["report"]["reachability"]["findings"]
        .as_array()
        .expect("reachability findings");
    assert_eq!(
        findings.len(),
        1,
        "fresh verified SCIP lifts orphan finding above threshold: {scip_json}"
    );
    assert_eq!(findings[0]["confidence"], 90, "confidence lifted 70 -> 90");

    // Mutate file on disk -> stale index fails --require-evidence.
    repo.file("src/orphan.rs", "pub fn orphan_fn_changed() {}\n")
        .expect("mutate orphan.rs");
    let (stale_code, stale_out, _stale_err) = run_kiban_bin(&[
        "arch",
        "--dir",
        &dir_str,
        "--scip",
        "index.scip",
        "--require-evidence",
        "--json",
    ]);
    assert_eq!(
        stale_code,
        ExitCode::FAILURE,
        "stale SCIP must fail arch --require-evidence: {stale_out}"
    );
    let stale_json: Value = serde_json::from_str(&stale_out).expect("stale arch json");
    assert_eq!(
        stale_json["report"]["evidence_failed"],
        Value::Bool(true),
        "evidence_failed set on stale artifact"
    );
}
