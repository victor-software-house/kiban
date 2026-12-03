use std::process::ExitCode;

use indoc::indoc;
use insta::assert_snapshot;
use kiban::cli;

use crate::common::{Suite, check_dir, fixture_dir, render_diagnostics};

#[test]
fn std_rust_remaining_five_rules_match_parity_fixtures() {
    let report = check_dir(&fixture_dir("rules/rust/parity"));
    assert_snapshot!("std_rust_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn std_shell_rules_match_parity_fixtures() {
    let report = check_dir(&fixture_dir("rules/shell/parity"));
    assert_snapshot!("std_shell_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn std_nix_rules_match_parity_fixtures() {
    let report = check_dir(&fixture_dir("rules/nix/parity"));
    assert_snapshot!("std_nix_parity", render_diagnostics(&report.diagnostics));
}

#[test]
fn nix_escaped_quote_preserves_interpolations_and_skips_leading_whitespace_fix() {
    let suite = Suite::new("nix-fix-edges");
    let repo = suite.scenario("edges");
    repo.file("kiban.luau", r#"use("@std/nix")"#);
    repo.file(
        "edges.nix",
        indoc! {r#"
            { g }:
            {
              leading = "  \"indented\"";
              nested = "outer ${g "inner\"quote"} \"tail\"";
            }
        "#},
    );

    let report = check_dir(repo.path());
    assert_snapshot!(
        "nix_escaped_quote_edges",
        render_diagnostics(&report.diagnostics)
    );
}

#[test]
fn cli_check_fix_rewrites_rust_and_nix_escaped_quotes_atomically() {
    let suite = Suite::new("autofix");
    let repo = suite.scenario("rust-and-nix");
    repo.copy_fixture_dir("autofix/rust-and-nix");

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
    assert_snapshot!("autofix_rust", repo.read("src/fixable.rs"));
    assert_snapshot!("autofix_nix", repo.read("default.nix"));
}
