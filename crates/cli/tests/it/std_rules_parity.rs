use std::process::ExitCode;

use indoc::indoc;
use insta::assert_snapshot;
use kiban::cli;

use crate::common::{Suite, check_dir, fixture_dir, render_diagnostics};

#[test]
fn std_rust_remaining_five_rules_match_parity_fixtures() {
    let report =
        check_dir(&fixture_dir("rules/rust/parity")).expect("rules/rust/parity check must succeed");
    assert_snapshot!("std_rust_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn std_rust_enum_and_match_idioms_match_template_cases() {
    let report =
        check_dir(&fixture_dir("rules/rust/idioms")).expect("rules/rust/idioms check must succeed");
    let invalid_hits: Vec<(&str, usize, &str)> = report
        .diagnostics
        .iter()
        .map(|diag| (diag.path.as_str(), diag.span.line, diag.rule_id.as_str()))
        .collect();
    assert_eq!(
        invalid_hits,
        vec![
            ("src/invalid.rs", 2, "rust/if-else-enum-chain"),
            ("src/invalid.rs", 12, "rust/if-else-enum-chain"),
            ("src/invalid.rs", 22, "rust/if-else-enum-chain"),
            ("src/invalid.rs", 34, "rust/if-else-enum-chain"),
            ("src/invalid.rs", 45, "rust/match-arm-if-else"),
            ("src/invalid.rs", 57, "rust/match-arm-if-else"),
        ],
        "expected exact parity with template enum-chain and match-arm-if-else cases"
    );
}

#[test]
fn std_shell_rules_match_parity_fixtures() {
    let report = check_dir(&fixture_dir("rules/shell/parity"))
        .expect("rules/shell/parity check must succeed");
    assert_snapshot!("std_shell_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn std_nix_rules_match_parity_fixtures() {
    let report =
        check_dir(&fixture_dir("rules/nix/parity")).expect("rules/nix/parity check must succeed");
    assert_snapshot!("std_nix_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn nix_escaped_quote_preserves_interpolations_and_skips_leading_whitespace_fix() {
    let suite = Suite::new("nix-fix-edges").expect("must create temp suite");
    let repo = suite.scenario("edges").expect("must create temp scenario");
    repo.file("kiban.luau", r#"use { "@std/nix" }"#)
        .expect("must write kiban.luau");
    repo.file(
        "edges.nix",
        indoc! {r#"
            { g }:
            {
              leading = "  \"indented\"";
              nested = "outer ${g "inner\"quote"} \"tail\"";
            }
        "#},
    )
    .expect("must write edges.nix");

    let report = check_dir(repo.path()).expect("nix edge check must succeed");
    assert_snapshot!(
        "nix_escaped_quote_edges",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn cli_check_fix_rewrites_rust_and_nix_escaped_quotes_atomically() {
    let suite = Suite::new("autofix").expect("must create temp suite");
    let repo = suite
        .scenario("rust-and-nix")
        .expect("must create temp scenario");
    repo.copy_fixture_dir("autofix/rust-and-nix")
        .expect("must copy autofix fixture");

    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = cli::run(
        [
            "kiban".into(),
            "check".into(),
            "--dir".into(),
            repo.path().display().to_string(),
            "--fix".into(),
            "--no-cache".into(),
        ],
        &mut out,
        &mut err,
    );

    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "kiban check --fix must exit 0 after resolving all fixable diagnostics (stdout={}, stderr={})",
        String::from_utf8_lossy(&out),
        String::from_utf8_lossy(&err)
    );
    assert!(err.is_empty(), "stderr must stay empty on --fix");
    assert_snapshot!(
        "autofix_rust",
        repo.read("src/fixable.rs")
            .expect("fixed Rust file must be readable")
    );
    assert_snapshot!(
        "autofix_nix",
        repo.read("default.nix")
            .expect("fixed Nix file must be readable")
    );
}
