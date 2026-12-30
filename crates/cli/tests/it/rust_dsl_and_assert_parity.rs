//! Parity tests for Rust text macros, test asserts, and `bok` defaults.

use indoc::{formatdoc, indoc};
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Fixture, ReportExt as _};

#[rstest]
#[case::format_in_text_macro(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = text! { "count: " #(format!("{x}")) };
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_qualified_doc_macro(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = ctl_core::document::doc! { p { #(std::format!("{x}")) } };
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_skill_macro(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = skill! { section("S") { p { #(alloc::format!("{x}")) } } };
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_topic_macro(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = topic! { p { #(format!("{x}")) } };
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_text_plain_call(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = Text::plain(format!("{x}"));
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_qualified_text_plain_alloc(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = ctl_core::document::Text::plain(::alloc::format!("{x}"));
        }
    "#},
    "rust/no-format-in-text-dsl",
    Some(Severity::Error)
)]
#[case::format_in_text_dsl_clean_splice_and_prose(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = text! { "Avoid format!(...) here " code("format!(...)") #(x) };
            let _ = Text::plain("literal");
            let _ = MyText::plain(format!("{x}"));
            let _ = Text::plain(&format!("{x}"));
            let _ = Text::plain(my::format!("{x}"));
        }
    "#},
    "rust/no-format-in-text-dsl",
    None
)]
#[case::imperative_text_new(
    "src/lib.rs",
    indoc! {"
        pub fn build() {
            let mut buf = Text::new();
            let _ = buf;
        }
    "},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_typed_text_chain(
    "src/lib.rs",
    indoc! {r#"
        pub fn build() {
            let mut buf: Text = Text::new().push("a");
            let _ = buf;
        }
    "#},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_qualified_document_new(
    "src/lib.rs",
    indoc! {"
        pub fn build() {
            let mut doc = ctl_core::document::Document::new();
            let _ = doc;
        }
    "},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_list_bullets(
    "src/lib.rs",
    indoc! {"
        pub fn build() {
            let mut items = List::bullets();
            let _ = items;
        }
    "},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_list_numbered_spaced(
    "src/lib.rs",
    indoc! {"
        pub fn build() {
            let mut items = List::numbered ();
            let _ = items;
        }
    "},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_text_builder_clean_cases(
    "src/lib.rs",
    indoc! {r#"
        pub fn build() {
            let buf = Text::new();
            let mut other = MyText::new();
            let mut plain = Text::plain("hi");
            let mut cap = Text::new_with_cap(4);
            let mut vec = Vec::new();
            let _ = (buf, other, plain, cap, vec);
        }
    "#},
    "rust/no-imperative-text-builder",
    None
)]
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
#[case::indoc_assert_eq_clean_nested_and_assert_ne(
    "src/lib.rs",
    indoc! {r#"
        #[test]
        fn clean_cases() {
            assert_eq!(parse(indoc! { "input" }), 1);
            assert_eq!(got, Some(indoc! { "nested" }));
            assert_eq!(got, "indoc! {}");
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
fn rust_dsl_and_assert_rules_match_positive_and_negative_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: Option<Severity>,
) {
    let report = Fixture::with_luau(
        "rust-dsl-assert-parity",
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
fn rust_dsl_and_assert_rules_honor_disable_severity_allow_and_overrides() {
    let report = Fixture::with_luau(
        "rust-dsl-assert-config",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
            configure "rust/no-format-in-text-dsl" {
                severity = "warn",
                macros = { "custom_text" },
                plain_fns = { "CustomText::plain" },
                allow = { "allowed_fmt" },
            }
            configure "rust/no-imperative-text-builder" {
                severity = "error",
                constructors = { "CustomBuf::new" },
                allow = { "allowed_buf" },
            }
            configure "rust/no-indoc-assert-eq" { severity = "error", fixture_support_globs = { "**/custom_support/**" } }
            configure "rust/no-redundant-bok-default-option" { severity = "warn", allow = { "exempt_opt" } }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {r#"
            pub fn run(x: u32) {
                let _ = text! { #(format!("{x}")) };
                let _ = custom_text! { #(format!("{x}")) };
                let _ = custom_text! { #(format!("{allowed_fmt}")) };
                let _ = CustomText::plain(format!("{x}"));
                let mut ignored_text = Text::new();
                let mut hit_buf = CustomBuf::new();
                let mut allowed_buf = CustomBuf::new();
                let _ = (ignored_text, hit_buf, allowed_buf);
            }

            #[derive(bok::Builder)]
            pub struct Opts {
                #[bok(default)]
                pub exempt_opt: Option<u32>,
                #[bok(default)]
                pub flagged_opt: Option<u32>,
            }
        "#},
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
                3,
                Severity::Warn,
                "rust/no-format-in-text-dsl"
            ),
            (
                "src/lib.rs",
                5,
                Severity::Warn,
                "rust/no-format-in-text-dsl"
            ),
            (
                "src/lib.rs",
                7,
                Severity::Error,
                "rust/no-imperative-text-builder",
            ),
            (
                "src/lib.rs",
                17,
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
fn rust_dsl_and_assert_rules_honor_disable_and_severity_off() {
    let report = Fixture::with_luau(
        "rust-dsl-assert-disable",
        indoc! {r#"
            use { "@std/rust" }
            disable {
                "duplicates",
                "rust/structure",
                "rust/no-format-in-text-dsl",
                "rust:no-indoc-assert-eq",
            }
            configure "rust/no-imperative-text-builder" { severity = "off" }
            configure "rust/no-redundant-bok-default-option" { severity = "off" }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {r#"
            pub fn run(x: u32) {
                let _ = text! { #(format!("{x}")) };
                let mut buf = Text::new();
                let _ = buf;
            }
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
#[case::format_unknown(r#"configure "rust/no-format-in-text-dsl" { unknown_flag = true }"#)]
#[case::builder_unknown(r#"configure "rust/no-imperative-text-builder" { unknown_flag = true }"#)]
#[case::indoc_unknown(r#"configure "rust/no-indoc-assert-eq" { unknown_flag = true }"#)]
#[case::bok_default_unknown(
    r#"configure "rust/no-redundant-bok-default-option" { unknown_flag = true }"#
)]
#[case::format_bad_severity(r#"configure "rust/no-format-in-text-dsl" { severity = "bogus" }"#)]
#[case::builder_bad_severity(
    r#"configure "rust/no-imperative-text-builder" { severity = "bogus" }"#
)]
#[case::indoc_bad_severity(r#"configure "rust/no-indoc-assert-eq" { severity = "bogus" }"#)]
#[case::bok_default_bad_severity(
    r#"configure "rust/no-redundant-bok-default-option" { severity = "bogus" }"#
)]
fn rust_dsl_and_assert_rules_reject_invalid_overrides(#[case] config_line: &str) {
    let err = Fixture::with_luau(
        "rust-dsl-assert-invalid",
        &formatdoc! {r#"
            use {{ "@std/rust" }}
            {config_line}
        "#},
    )
    .file("src/lib.rs", "pub fn ok() {}\n")
    .expect_plan_err();
    assert!(!err.is_empty(), "invalid override must fail");
}
