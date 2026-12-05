use std::process::ExitCode;

use indoc::indoc;
use kiban::cli;
use rstest::rstest;
use serde_json::Value;

use crate::common::{Suite, fixture_dir};

fn run_cli(args: &[&str]) -> (ExitCode, String, String) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(args.iter().map(|s| (*s).to_owned()), &mut out, &mut err);
    (
        code,
        String::from_utf8_lossy(&out).into_owned(),
        String::from_utf8_lossy(&err).into_owned(),
    )
}

#[rstest]
#[case::root_help(&["kiban", "--help"], "Usage: kiban")]
#[case::version(&["kiban", "--version"], "kiban ")]
#[case::check_help(&["kiban", "check", "--help"], "Usage: kiban check")]
#[case::fix_help(&["kiban", "fix", "--help"], "Usage: kiban fix")]
#[case::plan_help(&["kiban", "plan", "--help"], "Usage: kiban plan")]
#[case::hooks_help(&["kiban", "hooks", "--help"], "Usage: kiban hooks")]
#[case::ide_help(&["kiban", "ide", "--help"], "Usage: kiban ide")]
#[case::trust_help(&["kiban", "trust", "--help"], "Usage: kiban trust")]
#[case::lsp_help(&["kiban", "lsp", "--help"], "Usage: kiban lsp")]
fn cli_help_and_version_commands_succeed(#[case] args: &[&str], #[case] expected: &str) {
    let (code, stdout, stderr) = run_cli(args);
    assert_eq!(code, ExitCode::SUCCESS, "stderr={stderr}");
    assert!(
        stdout.starts_with(expected),
        "expected stdout starting with {expected:?}, got: {stdout:?}"
    );
}

#[rstest]
#[case::unknown_subcommand(&["kiban", "nope"])]
#[case::check_unknown_flag(&["kiban", "check", "--bogus"])]
#[case::check_bad_format(&["kiban", "check", "--format", "xml"])]
#[case::plan_unknown_flag(&["kiban", "plan", "--bogus"])]
#[case::fix_unknown_flag(&["kiban", "fix", "--bogus"])]
#[case::trust_unknown_flag(&["kiban", "trust", "--bogus"])]
fn cli_rejects_invalid_arguments_with_usage_exit_code(#[case] args: &[&str]) {
    let (code, _stdout, stderr) = run_cli(args);
    assert_eq!(code, ExitCode::from(2), "expected exit 2, stderr={stderr}");
    assert!(!stderr.trim().is_empty(), "usage error must explain itself");
}

#[rstest]
#[case::terminal("terminal")]
#[case::github("github")]
#[case::json("json")]
fn cli_check_renders_all_output_formats(#[case] format: &str) {
    let dir = fixture_dir("rules/rust/core");
    let dir_str = dir.display().to_string();
    let (code, stdout, stderr) = run_cli(&[
        "kiban",
        "check",
        "--dir",
        &dir_str,
        "--format",
        format,
        "--no-cache",
    ]);
    assert_eq!(
        code,
        ExitCode::FAILURE,
        "violations must fail; stderr={stderr}"
    );
    match format {
        "json" => {
            let parsed: Value = serde_json::from_str(&stdout).expect("valid JSON output");
            assert!(
                parsed["diagnostics"]
                    .as_array()
                    .is_some_and(|arr| !arr.is_empty())
            );
        }
        "github" => assert!(
            stdout
                .lines()
                .any(|line| line.starts_with("::error ") || line.starts_with("::warning ")),
            "expected GitHub annotation line, got: {stdout}"
        ),
        _ => assert!(
            stdout.lines().any(|line| line.contains("rust/")),
            "expected terminal diagnostic with rule id, got: {stdout}"
        ),
    }
}

#[test]
fn cli_plan_json_and_clean_check_succeed() {
    let suite = Suite::new("cli-surface").expect("suite");
    let repo = suite.scenario("clean").expect("scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            repo { default_branch = "main" }
        "#},
    )
    .expect("kiban.luau");
    repo.file("src/lib.rs", "pub fn ok() -> u32 { 7 }\n")
        .expect("src/lib.rs");

    let dir_str = repo.path().display().to_string();
    let (plan_code, plan_out, plan_err) = run_cli(&["kiban", "plan", "--dir", &dir_str, "--json"]);
    assert_eq!(plan_code, ExitCode::SUCCESS, "stderr={plan_err}");
    let plan: Value = serde_json::from_str(&plan_out).expect("plan json");
    assert_eq!(plan["repo"]["default_branch"].as_str(), Some("main"));

    let (check_code, check_out, check_err) = run_cli(&[
        "kiban",
        "check",
        "--dir",
        &dir_str,
        "--format",
        "json",
        "--no-cache",
    ]);
    assert_eq!(check_code, ExitCode::SUCCESS, "stderr={check_err}");
    let report: Value = serde_json::from_str(&check_out).expect("check json");
    assert_eq!(
        report["diagnostics"].as_array().map(Vec::len),
        Some(0),
        "clean repo must emit zero diagnostics"
    );
}
