use std::process::ExitCode;

use indoc::indoc;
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

    // 1. Default caps (3.5 MB compressed, 9 MB unpacked) pass cleanly.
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

    // 2. Luau `size_budget { ... }` triggers warn-ratio headroom warning while
    //    exiting 0.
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

    // 3. CLI flag beats Luau cap and fails non-zero when cap is exceeded.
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

    // 4. Invalid configure "size-budget" override fails instead of falling
    //    back.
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
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "invalid configure size-budget override must fail loudly"
    );
    assert!(
        stderr.contains("invalid size-budget override"),
        "error must mention invalid size-budget override, got: {stderr}"
    );
}
