use std::fmt::Write as _;

use indoc::indoc;
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Fixture, ReportExt};

const RULE: &str = "rust/cargo-comments";

fn cargo_manifest_with_comments(block_lines: usize, extra_keys: usize) -> String {
    let mut out = String::from(indoc! {r#"
        [package]
        name = "demo"
        version = "0.1.0"
        edition = "2024"

    "#});
    for idx in 1..=block_lines {
        let _ = writeln!(out, "# Note line {idx}.");
    }
    out.push_str("[dependencies]\n");
    for idx in 1..=extra_keys {
        let _ = writeln!(out, r#"dep{idx} = "1.0.{idx}""#);
    }
    out
}

#[rstest]
#[case::within_limit(6, 20, None)]
#[case::warn_block(8, 25, Some((Severity::Warn, "8 lines")))]
#[case::fail_block(11, 30, Some((Severity::Error, "11 lines")))]
fn cargo_comments_block_thresholds(
    #[case] block_lines: usize,
    #[case] extra_keys: usize,
    #[case] expected: Option<(Severity, &str)>,
) {
    let report = Fixture::rust("cargo-comments-block")
        .file(
            "Cargo.toml",
            cargo_manifest_with_comments(block_lines, extra_keys),
        )
        .check();

    match expected {
        None => report.assert_no_rule(RULE),
        Some((severity, needle)) => {
            assert_eq!(report.has_errors(), severity == Severity::Error);
            report.assert_single_rule(RULE, severity, needle);
        }
    }
}

#[test]
fn cargo_comments_percent_check_and_min_lines_gate() {
    let mut heavy = String::from(indoc! {r#"
        [package]
        name = "demo"
        version = "0.1.0"
        edition = "2024"

        [dependencies]
    "#});
    for idx in 1..=10 {
        let _ = writeln!(heavy, "# Reason {idx}a.");
        let _ = writeln!(heavy, "# Reason {idx}b.");
        let _ = writeln!(heavy, r#"dep{idx} = "1.0.{idx}""#);
    }

    let report = Fixture::rust("cargo-comments-heavy")
        .file("Cargo.toml", heavy)
        .check();
    assert!(report.has_errors(), ">50% comments must fail");
    report.assert_has_rule(RULE, Severity::Error, "comment lines");

    let tiny = Fixture::rust("cargo-comments-tiny")
        .file(
            "Cargo.toml",
            indoc! {r#"
                # Short note 1.
                # Short note 2.
                # Short note 3.
                # Short note 4.
                [package]
                name = "tiny"
                version = "0.1.0"
            "#},
        )
        .check();
    tiny.assert_no_rule(RULE);
}

#[test]
fn cargo_comments_exempts_document_features_multiline_strings_and_non_cargo_toml() {
    let mut manifest = String::from(indoc! {r#"
        [package]
        name = "demo"
        version = "0.1.0"
        edition = "2024"
        description = """
    "#});
    for idx in 1..=11 {
        let _ = writeln!(manifest, "# Not a comment {idx}");
    }
    manifest.push_str(indoc! {r#"
        """

        [features]
        #! Module-level document-features header.
    "#});
    for idx in 1..=12 {
        let _ = writeln!(manifest, "## Feature doc line {idx}.");
    }
    manifest.push_str("alpha = []\n");

    let mut other_toml = String::new();
    for idx in 1..=20 {
        let _ = writeln!(other_toml, "# Long comment {idx}.");
    }
    other_toml.push_str(r#"key = "value""#);
    other_toml.push('\n');

    Fixture::rust("cargo-comments-exempt")
        .file("Cargo.toml", manifest)
        .file("mise.toml", other_toml)
        .check()
        .assert_no_rule(RULE);
}

#[test]
fn cargo_comments_honors_custom_thresholds_clamping_and_kiban_ignore() {
    let custom_cfg = indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          warn_block_lines = 3,
          max_block_lines = 4,
          warn_comment_percent = 0,
          max_comment_percent = 0,
        }
    "#};
    let report = Fixture::with_luau("cargo-comments-custom", custom_cfg)
        .file("Cargo.toml", cargo_manifest_with_comments(5, 5))
        .check();
    assert!(report.has_errors(), "5-line block must fail under max=4");

    let lowered_max_only = indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          max_block_lines = 4,
          warn_comment_percent = 0,
          max_comment_percent = 0,
        }
    "#};
    Fixture::with_luau("cargo-comments-clamped", lowered_max_only)
        .file("Cargo.toml", cargo_manifest_with_comments(4, 5))
        .check()
        .assert_no_rule(RULE);

    let ignored_cfg = indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          warn_block_lines = 2,
          max_block_lines = 3,
          warn_comment_percent = 0,
          max_comment_percent = 0,
        }
    "#};
    let ignored_manifest = indoc! {r#"
        [package]
        name = "demo"
        version = "0.1.0"

        # kiban-ignore: rust/cargo-comments
        # Line 1
        # Line 2
        # Line 3
        # Line 4
        [dependencies]
    "#};
    let ignored = Fixture::with_luau("cargo-comments-ignore", ignored_cfg)
        .file("Cargo.toml", ignored_manifest)
        .check();
    assert!(
        !ignored.has_errors(),
        "kiban-ignore must suppress block error"
    );
}

#[rstest]
#[case::unknown_key(
    indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          warn_block_line = 3,
        }
    "#},
    "unknown field",
)]
#[case::inverted_block_bounds(
    indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          warn_block_lines = 12,
          max_block_lines = 8,
        }
    "#},
    "max_block_lines",
)]
#[case::percent_above_100(
    indoc! {r#"
        use { "@std/rust" }
        configure "rust/cargo-comments" {
          max_comment_percent = 120,
        }
    "#},
    "100",
)]
fn cargo_comments_rejects_invalid_config(#[case] luau: &str, #[case] expected_err: &str) {
    let err = Fixture::with_luau("cargo-comments-invalid", luau).expect_plan_err();
    assert!(
        err.contains(expected_err),
        "expected {expected_err:?} in error, got: {err}"
    );
}
