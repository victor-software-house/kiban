use std::fmt::Write as _;

use indoc::indoc;
use kiban::core::plan::Severity;

use crate::common::{Suite, check_dir};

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

#[test]
fn cargo_comments_warn_and_fail_on_block_length() {
    let suite = Suite::new("cargo-comments-block").expect("create suite");

    let clean = suite.scenario("clean").expect("create clean scenario");
    clean
        .file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");
    clean
        .file("Cargo.toml", cargo_manifest_with_comments(6, 20))
        .expect("write Cargo.toml");
    let clean_report = check_dir(clean.path()).expect("check clean");
    assert!(
        clean_report
            .diagnostics
            .iter()
            .all(|d| d.rule_id != "rust/cargo-comments"),
        "6-line comment block must pass: {:?}",
        clean_report.diagnostics
    );

    let warn_repo = suite.scenario("warn").expect("create warn scenario");
    warn_repo
        .file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");
    warn_repo
        .file("Cargo.toml", cargo_manifest_with_comments(8, 25))
        .expect("write Cargo.toml");
    let warn_report = check_dir(warn_repo.path()).expect("check warn");
    assert!(!warn_report.has_errors(), "8-line block must warn only");
    let warns: Vec<_> = warn_report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "rust/cargo-comments")
        .collect();
    assert_eq!(warns.len(), 1, "expected 1 warning: {warns:?}");
    assert_eq!(warns[0].severity, Severity::Warn);
    assert!(warns[0].message.contains("8 lines"));

    let fail_repo = suite.scenario("fail").expect("create fail scenario");
    fail_repo
        .file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");
    fail_repo
        .file("Cargo.toml", cargo_manifest_with_comments(11, 30))
        .expect("write Cargo.toml");
    let fail_report = check_dir(fail_repo.path()).expect("check fail");
    assert!(fail_report.has_errors(), "11-line block must fail");
    let errs: Vec<_> = fail_report
        .diagnostics
        .iter()
        .filter(|d| d.rule_id == "rust/cargo-comments" && d.severity == Severity::Error)
        .collect();
    assert_eq!(errs.len(), 1, "expected 1 error: {errs:?}");
    assert!(errs[0].message.contains("11 lines"));
}

#[test]
fn cargo_comments_warn_and_fail_on_comment_percent_and_skip_tiny_manifests() {
    let suite = Suite::new("cargo-comments-percent").expect("create suite");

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

    let fail_repo = suite.scenario("heavy").expect("create heavy scenario");
    fail_repo
        .file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");
    fail_repo
        .file("Cargo.toml", heavy)
        .expect("write Cargo.toml");
    let report = check_dir(fail_repo.path()).expect("check heavy");
    assert!(report.has_errors(), ">50% comments must fail");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.rule_id == "rust/cargo-comments"
                && d.severity == Severity::Error
                && d.message.contains("comment lines")),
        "expected percent error: {:?}",
        report.diagnostics
    );

    let tiny = suite.scenario("tiny").expect("create tiny scenario");
    tiny.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");
    tiny.file(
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
    .expect("write tiny Cargo.toml");
    let tiny_report = check_dir(tiny.path()).expect("check tiny");
    assert!(
        tiny_report
            .diagnostics
            .iter()
            .all(|d| d.rule_id != "rust/cargo-comments"),
        "tiny manifest under min_lines must not trigger percent check: {:?}",
        tiny_report.diagnostics
    );
}

#[test]
fn cargo_comments_exempts_document_features_multiline_strings_and_non_cargo_toml() {
    let suite = Suite::new("cargo-comments-exempt").expect("create suite");
    let repo = suite.scenario("exempt").expect("create scenario");
    repo.file("kiban.luau", r#"use { "@std/rust" }"#)
        .expect("write kiban.luau");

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
    repo.file("Cargo.toml", manifest).expect("write Cargo.toml");

    let mut other_toml = String::new();
    for idx in 1..=20 {
        let _ = writeln!(other_toml, "# Long comment {idx}.");
    }
    other_toml.push_str(r#"key = "value""#);
    other_toml.push('\n');
    repo.file("mise.toml", other_toml).expect("write mise.toml");

    let report = check_dir(repo.path()).expect("check exempt");
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| d.rule_id != "rust/cargo-comments"),
        "document-features, multiline strings, and non-Cargo TOML must pass: {:?}",
        report.diagnostics
    );
}

#[test]
fn cargo_comments_honors_custom_thresholds_and_kiban_ignore() {
    let suite = Suite::new("cargo-comments-config").expect("create suite");
    let repo = suite.scenario("configured").expect("create scenario");
    repo.file(
        "kiban.luau",
        indoc! {r#"
            use { "@std/rust" }
            configure "rust/cargo-comments" {
              warn_block_lines = 3,
              max_block_lines = 4,
              warn_comment_percent = 0,
              max_comment_percent = 0,
            }
        "#},
    )
    .expect("write kiban.luau");
    repo.file("Cargo.toml", cargo_manifest_with_comments(5, 5))
        .expect("write Cargo.toml");

    let report = check_dir(repo.path()).expect("check configured");
    assert!(report.has_errors(), "5-line block must fail under max=4");

    let ignored = suite.scenario("ignored").expect("create ignored scenario");
    ignored
        .file(
            "kiban.luau",
            indoc! {r#"
                use { "@std/rust" }
                configure "rust/cargo-comments" {
                  warn_block_lines = 2,
                  max_block_lines = 3,
                  warn_comment_percent = 0,
                  max_comment_percent = 0,
                }
            "#},
        )
        .expect("write kiban.luau");
    ignored
        .file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.1.0"

                # kiban-ignore: rust/cargo-comments
                # Line 1
                # Line 2
                # Line 3
                # Line 4
                [dependencies]
            "#},
        )
        .expect("write Cargo.toml");

    let ignored_report = check_dir(ignored.path()).expect("check ignored");
    assert!(
        !ignored_report.has_errors(),
        "kiban-ignore must suppress block error: {:?}",
        ignored_report.diagnostics
    );
}

#[test]
fn cargo_comments_rejects_unknown_keys_and_invalid_bounds() {
    let suite = Suite::new("cargo-comments-invalid").expect("create suite");

    let unknown = suite.scenario("unknown-key").expect("create scenario");
    unknown
        .file(
            "kiban.luau",
            indoc! {r#"
                use { "@std/rust" }
                configure "rust/cargo-comments" {
                  warn_block_line = 3,
                }
            "#},
        )
        .expect("write kiban.luau");
    let err = check_dir(unknown.path()).expect_err("unknown field must fail");
    assert!(
        err.to_string().contains("unknown field"),
        "expected unknown field error, got: {err}"
    );

    let inverted = suite.scenario("inverted").expect("create scenario");
    inverted
        .file(
            "kiban.luau",
            indoc! {r#"
                use { "@std/rust" }
                configure "rust/cargo-comments" {
                  warn_block_lines = 12,
                  max_block_lines = 8,
                }
            "#},
        )
        .expect("write kiban.luau");
    let err = check_dir(inverted.path()).expect_err("max < warn must fail");
    assert!(
        err.to_string().contains("max_block_lines"),
        "expected inverted bound error, got: {err}"
    );

    let bad_pct = suite.scenario("bad-percent").expect("create scenario");
    bad_pct
        .file(
            "kiban.luau",
            indoc! {r#"
                use { "@std/rust" }
                configure "rust/cargo-comments" {
                  max_comment_percent = 120,
                }
            "#},
        )
        .expect("write kiban.luau");
    let err = check_dir(bad_pct.path()).expect_err("percent > 100 must fail");
    assert!(
        err.to_string().contains("100"),
        "expected percentage upper bound error, got: {err}"
    );
}
