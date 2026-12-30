//! Parity tests for `rust/no-format-in-text-dsl` and
//! `rust/no-imperative-text-builder`.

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
#[case::format_in_text_dsl_clean_splice_and_custom_qualifiers(
    "src/lib.rs",
    indoc! {r#"
        pub fn msg(x: u32) {
            let _ = text! { "Avoid format!(...) here " code("format!(...)") #(x) };
            let _ = text! { #(my::format!("{x}")) #(my::std::format!("{x}")) };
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
#[case::imperative_parenthesized_commented_zero_arg_chain(
    "src/lib.rs",
    indoc! {r#"
        pub fn build() {
            let mut buf = (Text::new(/* empty */)).push("a");
            let _ = buf;
        }
    "#},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_turbofish_method_chain(
    "src/lib.rs",
    indoc! {"
        pub fn build(items: Vec<&str>) {
            let mut buf = Text::new().extend::<Vec<_>>(items);
            let _ = buf;
        }
    "},
    "rust/no-imperative-text-builder",
    Some(Severity::Warn)
)]
#[case::imperative_text_builder_clean_cases(
    "src/lib.rs",
    indoc! {r#"
        pub fn build(source: &str, style: u8) -> Result<(), ()> {
            let buf = Text::new();
            let mut other = MyText::new();
            let mut plain = Text::plain("hi");
            let mut cap = Text::new_with_cap(4);
            let mut vec = Vec::new();
            let mut doc = crate::document::Document::new(source, style)?;
            let mut custom_text = Text::new(source);
            let mut num = 1usize;
            let _ = (buf, other, plain, cap, vec, doc, custom_text, num);
            Ok(())
        }
    "#},
    "rust/no-imperative-text-builder",
    None
)]
fn rust_text_dsl_rules_match_positive_and_negative_cases(
    #[case] rel_path: &str,
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: Option<Severity>,
) {
    let report = Fixture::with_luau(
        "rust-text-dsl-parity",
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
fn rust_text_dsl_rules_honor_disable_severity_allow_and_overrides() {
    let report = Fixture::with_luau(
        "rust-text-dsl-config",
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
        "#},
    )
    .check();

    let mut actual: Vec<(usize, Severity, &str)> = report
        .diagnostics
        .iter()
        .map(|d| (d.span.line, d.severity, d.rule_id.as_str()))
        .collect();
    actual.sort_unstable_by_key(|&(line, _, rule)| (line, rule));
    assert_eq!(
        actual,
        vec![
            (3, Severity::Warn, "rust/no-format-in-text-dsl"),
            (5, Severity::Warn, "rust/no-format-in-text-dsl"),
            (7, Severity::Error, "rust/no-imperative-text-builder"),
        ]
    );
}

#[test]
fn rust_text_dsl_rules_honor_disable_and_severity_off() {
    let report = Fixture::with_luau(
        "rust-text-dsl-disable",
        indoc! {r#"
            use { "@std/rust" }
            disable {
                "duplicates",
                "rust/structure",
                "rust/no-format-in-text-dsl",
            }
            configure "rust/no-imperative-text-builder" { severity = "off" }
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
        "#},
    )
    .check();

    assert!(
        report.diagnostics.is_empty(),
        "diags={:?}",
        report.diagnostics
    );
}

#[rstest]
#[case::format_unknown(r#"configure "rust/no-format-in-text-dsl" { unknown_flag = true }"#)]
#[case::builder_unknown(r#"configure "rust/no-imperative-text-builder" { unknown_flag = true }"#)]
#[case::format_bad_severity(r#"configure "rust/no-format-in-text-dsl" { severity = "bogus" }"#)]
#[case::builder_bad_severity(
    r#"configure "rust/no-imperative-text-builder" { severity = "bogus" }"#
)]
fn rust_text_dsl_rules_reject_invalid_overrides(#[case] config_line: &str) {
    let err = Fixture::with_luau(
        "rust-text-dsl-invalid",
        &formatdoc! {r#"
            use {{ "@std/rust" }}
            {config_line}
        "#},
    )
    .file("src/lib.rs", "pub fn ok() {}\n")
    .expect_plan_err();
    assert!(!err.is_empty(), "invalid override must fail");
}
