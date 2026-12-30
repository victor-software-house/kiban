use std::process::ExitCode;

use indoc::{formatdoc, indoc};
use insta::assert_snapshot;
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{
    Fixture, ReportExt as _, Suite, check_dir, fixture_dir, render_diagnostics, run_kiban_bin,
};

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

    let dir_str = repo.path().display().to_string();
    let (code, stdout, stderr) =
        run_kiban_bin(&["check", "--dir", &dir_str, "--fix", "--no-cache"]);

    assert_eq!(
        code,
        ExitCode::SUCCESS,
        "kiban check --fix must exit 0 after resolving all fixable diagnostics (stdout={stdout}, stderr={stderr})"
    );
    assert!(stderr.is_empty(), "stderr must stay empty on --fix");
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

#[test]
fn std_rust_declarative_test_rules_flag_imperative_fs_and_contains_chains() {
    let report = check_dir(&fixture_dir("rules/rust/declarative-tests"))
        .expect("rules/rust/declarative-tests check must succeed");
    let hits: Vec<(&str, usize, &str)> = report
        .diagnostics
        .iter()
        .map(|diag| (diag.path.as_str(), diag.span.line, diag.rule_id.as_str()))
        .collect();
    assert_eq!(
        hits,
        vec![
            ("src/lib.rs", 15, "rust/no-imperative-test-fs"),
            ("src/lib.rs", 16, "rust/no-imperative-test-fs"),
            ("src/lib.rs", 17, "rust/no-imperative-test-fs"),
            ("src/lib.rs", 18, "rust/no-imperative-test-fs"),
            ("src/lib.rs", 19, "rust/no-imperative-test-fs"),
            ("tests/it/assertions.rs", 2, "rust/no-contains-chain-assert"),
            (
                "tests/it/assertions.rs",
                10,
                "rust/no-contains-chain-assert"
            ),
            ("tests/it/assertions.rs", 26, "rust/no-imperative-test-fs"),
        ],
        "expected exact hits for imperative test fs calls and >=3 contains-assert test functions"
    );
}

#[test]
fn std_rust_declarative_test_rules_respect_configure_and_disable() {
    let report = Fixture::with_luau(
        "declarative-test-config",
        indoc! {r#"
            use { "@std/rust" }
            disable { "rust/no-imperative-test-fs" }
            configure "rust/no-contains-chain-assert" {
                min_asserts = 2,
                fixture_support_globs = { "**/custom_support/**" },
            }
        "#},
    )
    .file(
        "tests/it/spec.rs",
        indoc! {r#"
            #[test]
            fn two_contains() {
                let _ = std::fs::write("a", "b");
                assert!(out.contains("a"));
                assert!(out.contains("b"));
            }
        "#},
    )
    .file(
        "tests/custom_support/helper.rs",
        indoc! {r#"
            #[test]
            fn ignored_support() {
                assert!(out.contains("a"));
                assert!(out.contains("b"));
            }
        "#},
    )
    .check();

    report.assert_no_rule("rust/no-imperative-test-fs");
    report.assert_single_rule(
        "rust/no-contains-chain-assert",
        Severity::Error,
        "2 assert!(...contains(...))",
    );
}

#[derive(Clone, Copy)]
enum ContainsOutcome {
    Clean,
    Flagged,
}

#[rstest]
#[case::ansi_escape_checks_exempt(
    indoc! {r#"
        #[test]
        fn ansi_only_checks() {
            assert!(!out.contains('\x1b'), "plain output must omit ANSI");
            assert!(ansi.contains('\u{1B}'), "styled output must keep ANSI");
            assert!(!bytes.contains(&0x1B));
            assert!(!bytes.contains(&b'\x1b'));
            assert!(!raw.contains("\x1b["));
            assert!(!raw.contains("\u{1b}[31m"));
            assert!(!bytes.contains(&ESC));
            assert!(!md.contains(ESC));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::compound_contains_flagged(
    indoc! {r#"
        #[test]
        fn compound_contains() {
            assert!(out.contains("alpha") && out.contains("beta"));
        }
    "#},
    ContainsOutcome::Flagged
)]
#[case::parenthesized_compound_contains_flagged(
    indoc! {r#"
        #[test]
        fn parenthesized_compound_contains() {
            assert!(ready && (out.contains("alpha") && out.contains("beta")));
        }
    "#},
    ContainsOutcome::Flagged
)]
#[case::or_alternative_not_compound_bypass(
    indoc! {r#"
        #[test]
        fn or_alternative() {
            assert!(ready && (out.contains("alpha") || out.contains("beta")));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::unparenthesized_or_not_compound_bypass(
    indoc! {r#"
        #[test]
        fn unparenthesized_or() {
            assert!(ready && out.contains("alpha") || out.contains("beta"));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::multi_way_or_counted_as_one_assert(
    indoc! {r#"
        #[test]
        fn multi_way_or() {
            assert!(out.contains("alpha") || out.contains("beta") || out.contains("gamma"));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::negated_and_group_not_compound_bypass(
    indoc! {r#"
        #[test]
        fn negated_and_group() {
            assert!(!(out.contains("alpha") && out.contains("beta")));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::bitwise_or_after_primitive_or_self_keeps_comma_boundary(
    indoc! {r#"
        #[test]
        fn bitwise_or_boundary() {
            assert!(x as u8 | y == 1, "msg {}", a.contains("one"));
            assert!(self | mask == 1, "msg {}", b.contains("two"));
            assert!(out.contains("alpha"));
            assert!(out.contains("beta"));
        }
    "#},
    ContainsOutcome::Clean
)]
#[case::turbofish_generic_comma_does_not_truncate(
    indoc! {r#"
        #[test]
        fn turbofish_contains_chain() {
            assert!(items.collect::<HashMap<_, _>>().contains("alpha"));
            assert!(items.collect::<HashMap<_, _>>().contains("beta"));
            assert!(items.collect::<HashMap<_, _>>().contains("gamma"));
        }
    "#},
    ContainsOutcome::Flagged
)]
#[case::format_message_contains_not_counted(
    indoc! {r#"
        #[test]
        fn message_args_not_counted() {
            assert!(out.contains("alpha"), "check {}", other.contains("x"));
            assert!(out.contains("beta"), "check {}", other.contains("y"));
        }
    "#},
    ContainsOutcome::Clean
)]
fn std_rust_contains_chain_handles_ansi_and_compound_asserts(
    #[case] src: &str,
    #[case] expected: ContainsOutcome,
) {
    let report = Fixture::rust("contains-chain-parity")
        .file("tests/it/spec.rs", src)
        .check();
    match expected {
        ContainsOutcome::Flagged => report.assert_single_rule(
            "rust/no-contains-chain-assert",
            Severity::Error,
            "assert!(...contains(...))",
        ),
        ContainsOutcome::Clean => report.assert_no_rule("rust/no-contains-chain-assert"),
    }
}

#[rstest]
#[case::above_floor_stays_clean(5, ContainsOutcome::Clean)]
#[case::at_floor_flags_compound_and(2, ContainsOutcome::Flagged)]
fn std_rust_contains_chain_explicit_min_asserts_counts_conjunctive_operands(
    #[case] min_asserts: usize,
    #[case] expected: ContainsOutcome,
) {
    let report = Fixture::with_luau(
        "contains-chain-explicit-min",
        &formatdoc! {r#"
            use {{ "@std/rust" }}
            configure "rust/no-contains-chain-assert" {{ min_asserts = {min_asserts} }}
        "#},
    )
    .file(
        "tests/it/spec.rs",
        indoc! {r#"
            #[test]
            fn explicit_floor_case() {
                assert!(out.contains("alpha") && out.contains("beta"));
            }
        "#},
    )
    .check();
    match expected {
        ContainsOutcome::Flagged => report.assert_single_rule(
            "rust/no-contains-chain-assert",
            Severity::Error,
            "2 assert!(...contains(...))",
        ),
        ContainsOutcome::Clean => report.assert_no_rule("rust/no-contains-chain-assert"),
    }
}
