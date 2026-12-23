use std::process::ExitCode;

use indoc::indoc;
use rstest::rstest;
use serde_json::Value;

use crate::common::{Suite, run_kiban_bin};

#[test]
fn check_size_enforces_defaults_luau_overrides_warn_ratio_and_cli_precedence() {
    let suite = Suite::new("check-size").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");

    // Write a 10_000-byte test file to check pass, warn, and fail caps.
    let payload = "kiban-release-size-budget-fixture-line-0123456789\n".repeat(200);
    repo.file("dist/app.bin", &payload)
        .expect("write dummy binary");
    let bin_path = repo.path().join("dist/app.bin").display().to_string();
    let dir_str = repo.path().display().to_string();

    let (code, stdout, stderr) = run_kiban_bin(&[
        "check-size",
        "--dir",
        &dir_str,
        "--format",
        "json",
        &bin_path,
    ]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "default caps must pass small binary (stderr={stderr})"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("valid check-size json");
    assert_eq!(parsed["passed"], Value::Bool(true));
    assert_eq!(parsed["compressed"]["max_bytes"], Value::from(3_500_000u64));
    assert_eq!(parsed["unpacked"]["max_bytes"], Value::from(9_000_000u64));
    assert_eq!(parsed["unpacked"]["actual_bytes"], Value::from(10_000u64));
    assert_eq!(parsed["unpacked"]["status"], Value::from("pass"));

    repo.file(
        ".kiban/init.luau",
        indoc! {"
            size_budget {
                compressed_max_bytes = 50000,
                unpacked_max_bytes = 10200,
                compression_level = 9,
                warn_ratio = 0.95,
            }
        "},
    )
    .expect("write .kiban/init.luau");
    let (code, stdout, stderr) = run_kiban_bin(&[
        "check-size",
        "--dir",
        &dir_str,
        "--format",
        "json",
        &bin_path,
    ]);
    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "warn_ratio hit must exit 0 (stderr={stderr})"
    );
    let warn_json: Value = serde_json::from_str(&stdout).expect("valid warn json");
    assert_eq!(warn_json["passed"], Value::Bool(true));
    assert_eq!(warn_json["unpacked"]["status"], Value::from("warn"));
    assert_eq!(
        warn_json["warnings"].as_array().map(Vec::len),
        Some(1),
        "warn status must emit one warning"
    );

    let (code, stdout, _stderr) = run_kiban_bin(&[
        "check-size",
        "--dir",
        &dir_str,
        "--unpacked-max-bytes",
        "5000",
        "--format",
        "json",
        &bin_path,
    ]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "CLI cap below binary size must fail"
    );
    let fail_json: Value = serde_json::from_str(&stdout).expect("valid fail json");
    assert_eq!(fail_json["passed"], Value::Bool(false));
    assert_eq!(fail_json["unpacked"]["status"], Value::from("fail"));
    assert_eq!(fail_json["unpacked"]["max_bytes"], Value::from(5_000u64));
    assert_eq!(fail_json["unpacked"]["delta_bytes"], Value::from(5_000i64));
}

#[test]
fn check_size_terminal_format_and_error_paths() {
    let suite = Suite::new("check-size-term").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    let payload = "kiban-release-size-budget-fixture-line-0123456789\n".repeat(200);
    repo.file("dist/app.bin", &payload)
        .expect("write dummy binary");
    let bin_path = repo.path().join("dist/app.bin").display().to_string();
    let dir_str = repo.path().display().to_string();

    repo.file(
        ".kiban/init.luau",
        indoc! {r#"
            configure "size-budget" {
                compression_level = 300,
            }
        "#},
    )
    .expect("write invalid configure override");
    let (code, _stdout, stderr) = run_kiban_bin(&["check-size", "--dir", &dir_str, &bin_path]);
    assert_eq!(code, ExitCode::FAILURE, "invalid configure must fail");
    assert!(
        stderr.contains("invalid size-budget override"),
        "error must mention invalid size-budget override, got: {stderr}"
    );

    repo.file(".kiban/init.luau", r#"repo { default_branch = "main" }"#)
        .expect("write init.luau");
    let (code, term_out, _stderr) = run_kiban_bin(&[
        "check-size",
        "--dir",
        &dir_str,
        "--compressed-max-bytes",
        "100000",
        "--unpacked-max-bytes",
        "10200",
        "--compression-level",
        "6",
        "--warn-ratio",
        "0.95",
        &bin_path,
    ]);
    assert_eq!(code, ExitCode::SUCCESS, "terminal warn run must exit 0");
    assert!(
        term_out
            .lines()
            .any(|line| line.starts_with("unpacked: [WARN] 10000 / 10200 bytes")),
        "terminal output must render unpacked warn status: {term_out}"
    );

    assert_eq!(
        run_kiban_bin(&["check-size", "--dir", &dir_str, "missing.bin"]).0,
        ExitCode::FAILURE,
        "missing binary must fail"
    );
    assert_eq!(
        run_kiban_bin(&["check-size", "--dir", &dir_str, &dir_str]).0,
        ExitCode::from(2),
        "directory target must return usage error"
    );
    assert_eq!(
        run_kiban_bin(&[
            "check-size",
            "--dir",
            &dir_str,
            "--compression-level",
            "0",
            &bin_path,
        ])
        .0,
        ExitCode::from(2),
        "invalid level must return usage error"
    );
}

#[rstest]
#[case::neg_compressed("size_budget { compressed_max_bytes = -1 }")]
#[case::neg_unpacked("size_budget { unpacked_max_bytes = -1 }")]
#[case::bad_level("size_budget { compression_level = 10 }")]
#[case::bad_ratio("size_budget { warn_ratio = 2.0 }")]
fn check_size_rejects_invalid_luau_inputs(#[case] cfg: &str) {
    let suite = Suite::new("check-size-bad-luau").expect("create suite");
    let repo = suite.scenario("repo").expect("create scenario");
    repo.file("dist/app.bin", "payload")
        .expect("write dummy binary");
    repo.file(".kiban/init.luau", cfg)
        .expect("write bad size_budget");
    let bin_path = repo.path().join("dist/app.bin").display().to_string();
    let dir_str = repo.path().display().to_string();
    assert_eq!(
        run_kiban_bin(&["check-size", "--dir", &dir_str, &bin_path]).0,
        ExitCode::FAILURE,
        "invalid size_budget `{cfg}` must fail"
    );
}
