//! Parity tests for `rust/no-indoc-assert-eq` and
//! `rust/no-redundant-bok-default-option`.

use indoc::{formatdoc, indoc};
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Fixture, ReportExt as _};

#[rstest]
#[case::indoc_assert_eq_in_test_fn(
    "src/lib.rs",
    indoc! {r#"
        #[test]
        fn renders_block() {
            assert_eq!(got, indoc! { "line1" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    Some(Severity::Warn)
)]
#[case::formatdoc_std_assert_eq_in_rstest(
    "src/lib.rs",
    indoc! {r#"
        #[rstest]
        fn renders_block() {
            std::assert_eq!(got, formatdoc! { "line {x}" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    Some(Severity::Warn)
)]
#[case::qualified_indoc_core_assert_eq_in_tokio_test(
    "src/lib.rs",
    indoc! {r#"
        #[tokio::test]
        async fn renders_block() {
            core::assert_eq!(indoc::indoc! { "line1" }, got);
        }
    "#},
    "rust/no-indoc-assert-eq",
    Some(Severity::Warn)
)]
#[case::indoc_assert_eq_in_cfg_test_helper(
    "src/lib.rs",
    indoc! {r#"
        #[cfg(test)]
        mod tests {
            fn check(got: &str) {
                assert_eq!(got, indoc! { "line1" });
            }
        }
    "#},
    "rust/no-indoc-assert-eq",
    Some(Severity::Warn)
)]
#[case::indoc_assert_eq_in_integration_test_helper(
    "tests/it/spec.rs",
    indoc! {r#"
        fn check(got: &str) {
            assert_eq!(got, indoc! { "line1" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    Some(Severity::Warn)
)]
#[case::indoc_assert_eq_clean_in_prod_code(
    "src/lib.rs",
    indoc! {r#"
        pub fn verify(got: &str) {
            assert_eq!(got, indoc! { "line1" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    None
)]
#[case::indoc_assert_eq_clean_nested_message_and_assert_ne(
    "src/lib.rs",
    indoc! {r#"
        #[test]
        fn clean_cases() {
            assert_eq!(parse(indoc! { "input" }), 1);
            assert_eq!(got, Some(indoc! { "nested" }));
            assert_eq!(got, "indoc! {}");
            assert_eq!(a, b, "{}", formatdoc! { "context {x}" });
            assert_ne!(got, indoc! { "other" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    None
)]
#[case::indoc_assert_eq_clean_in_fixture_support(
    "tests/it/common.rs",
    indoc! {r#"
        pub fn check(got: &str) {
            assert_eq!(got, indoc! { "line1" });
        }
    "#},
    "rust/no-indoc-assert-eq",
    None
)]
#[case::redundant_bok_default_plain_option(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(default)]
            pub name: Option<String>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    Some(Severity::Error)
)]
#[case::redundant_bok_default_combined_attr_core_option(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(into, default)]
            pub count: core::option::Option<u32>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    Some(Severity::Error)
)]
#[case::redundant_bok_default_across_doc_comment_std_option(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(default)]
            /// Optional flag.
            pub enabled: std::option::Option<bool>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    Some(Severity::Error)
)]
#[case::redundant_bok_default_explicit_some_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(default = Some(1))]
            pub count: Option<u32>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
#[case::redundant_bok_default_required_variants_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(default, required)]
            pub a: Option<String>,
            #[bok(required)]
            #[bok(default)]
            pub b: Option<String>,
            #[bok(builder(required))]
            #[bok(default)]
            pub c: Option<String>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
#[case::redundant_bok_default_struct_on_required_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        #[bok(on(_, required))]
        pub struct StrictOpts {
            #[bok(default)]
            pub d: Option<String>,
        }

        #[derive(bok::Builder)]
        #[bok(on(String, required))]
        pub struct StringRequiredOpts {
            #[bok(default)]
            pub e: Option<String>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
#[case::redundant_bok_default_struct_on_generic_required_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        #[bok(on(HashMap<String, u32>, required))]
        pub struct MapRequiredOpts {
            #[bok(default)]
            pub m: Option<HashMap<String, u32>>,
        }

        #[derive(bok::Builder)]
        #[bok(on(Vec<_>, required))]
        pub struct VecRequiredOpts {
            #[bok(default)]
            pub v: Option<Vec<u8>>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
#[case::redundant_bok_default_struct_on_non_generic_required_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        #[bok(on((_, _), required))]
        pub struct PairOpts {
            #[bok(default)]
            pub pair: Option<(u8, u16)>,
        }

        #[derive(bok::Builder)]
        #[bok(on([_; 4], required))]
        pub struct ArrayOpts {
            #[bok(default)]
            pub bytes: Option<[u8; 4]>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
#[case::redundant_bok_default_mismatched_struct_on_type_flagged(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        #[bok(on(String, required))]
        pub struct TypedOpts {
            #[bok(default)]
            pub count: Option<u32>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    Some(Severity::Error)
)]
#[case::redundant_bok_default_non_option_and_sibling_clean(
    "src/lib.rs",
    indoc! {"
        #[derive(bok::Builder)]
        pub struct Opts {
            #[bok(default)]
            pub a: bool,
            pub b: Option<u32>,
            #[bok(default)]
            pub c: Vec<Option<String>>,
            #[bok(default)]
            pub d: MyOption<String>,
        }
    "},
    "rust/no-redundant-bok-default-option",
    None
)]
fn rust_assert_and_bok_rules_match_positive_and_negative_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: Option<Severity>,
) {
    let report = Fixture::with_luau(
        "rust-assert-bok-parity",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
        "#},
    )
    .file(rel_path, src)
    .check();

    let hits: Vec<Severity> = report
        .rule_diags(rule_id)
        .into_iter()
        .map(|diag| diag.severity)
        .collect();
    match expected {
        Some(sev) => assert_eq!(
            hits,
            vec![sev],
            "expected {rule_id} at {sev:?}, got {:?}",
            report.diagnostics
        ),
        None => assert_eq!(hits, Vec::<Severity>::new(), "unexpected {rule_id}"),
    }
}

#[test]
fn rust_assert_and_bok_rules_honor_disable_severity_allow_and_overrides() {
    let report = Fixture::with_luau(
        "rust-assert-bok-config",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
            configure "rust/no-indoc-assert-eq" { severity = "error", fixture_support_globs = { "**/custom_support/**" } }
            configure "rust/no-redundant-bok-default-option" { severity = "warn", allow = { "exempt_opt" } }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {"
            #[derive(bok::Builder)]
            pub struct Opts {
                #[bok(default)]
                pub exempt_opt: Option<u32>,
                #[bok(default)]
                pub flagged_opt: Option<u32>,
            }
        "},
    )
    .file(
        "tests/it/common.rs",
        indoc! {r#"
            #[test]
            fn now_checked() {
                assert_eq!(got, indoc! { "line" });
            }
        "#},
    )
    .file(
        "tests/custom_support/helper.rs",
        indoc! {r#"
            #[test]
            fn skipped_by_custom_glob() {
                assert_eq!(got, indoc! { "line" });
            }
        "#},
    )
    .check();

    let mut actual: Vec<(&str, usize, Severity, &str)> = report
        .diagnostics
        .iter()
        .map(|d| (d.path.as_str(), d.span.line, d.severity, d.rule_id.as_str()))
        .collect();
    actual.sort_unstable_by_key(|&(path, line, _, rule)| (path, line, rule));
    assert_eq!(
        actual,
        vec![
            (
                "src/lib.rs",
                6,
                Severity::Warn,
                "rust/no-redundant-bok-default-option",
            ),
            (
                "tests/it/common.rs",
                3,
                Severity::Error,
                "rust/no-indoc-assert-eq",
            ),
        ]
    );
}

#[test]
fn rust_assert_and_bok_rules_honor_disable_and_severity_off() {
    let report = Fixture::with_luau(
        "rust-assert-bok-disable",
        indoc! {r#"
            use { "@std/rust" }
            disable {
                "duplicates",
                "rust/structure",
                "rust:no-indoc-assert-eq",
            }
            configure "rust/no-redundant-bok-default-option" { severity = "off" }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {r#"
            #[derive(bok::Builder)]
            pub struct Opts {
                #[bok(default)]
                pub flagged_opt: Option<u32>,
            }
            #[test]
            fn check_it() {
                assert_eq!(got, indoc! { "line" });
            }
        "#},
    )
    .check();

    assert!(
        report.diagnostics.is_empty(),
        "diags={:?}",
        report.diagnostics
    );
}

#[test]
fn redundant_bok_default_option_emits_rich_diagnostic_spans() {
    let report = Fixture::rust("bok-redundant-default-rich")
        .file(
            "src/lib.rs",
            indoc! {"
                #[derive(bok::Builder)]
                pub struct Opts {
                    #[bok(default)]
                    pub field: Option<String>,
                }
            "},
        )
        .check();

    let hits = report.rule_diags("rust/no-redundant-bok-default-option");
    assert_eq!(hits.len(), 1, "hits={hits:?}");
    assert!(hits[0].rich_message.is_some(), "rich_message expected");
    assert!(hits[0].rich_note.is_some(), "rich_note expected");
}

#[rstest]
#[case::indoc_unknown(r#"configure "rust/no-indoc-assert-eq" { unknown_flag = true }"#)]
#[case::bok_default_unknown(
    r#"configure "rust/no-redundant-bok-default-option" { unknown_flag = true }"#
)]
#[case::indoc_bad_severity(r#"configure "rust/no-indoc-assert-eq" { severity = "bogus" }"#)]
#[case::bok_default_bad_severity(
    r#"configure "rust/no-redundant-bok-default-option" { severity = "bogus" }"#
)]
fn rust_assert_and_bok_rules_reject_invalid_overrides(#[case] config_line: &str) {
    let err = Fixture::with_luau(
        "rust-assert-bok-invalid",
        &formatdoc! {r#"
            use {{ "@std/rust" }}
            {config_line}
        "#},
    )
    .file("src/lib.rs", "pub fn ok() {}\n")
    .expect_plan_err();
    assert!(!err.is_empty(), "invalid override must fail");
}
