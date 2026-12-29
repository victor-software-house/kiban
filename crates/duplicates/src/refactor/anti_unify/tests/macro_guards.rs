//! Rust macro guard tests.

use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::edge_guards::span_inclusive;
use crate::refactor::{
    RefactorConfig,
    mutation::{MutationShape, classify_var_mutation},
    plan_extract_refactor,
};

#[rstest]
#[case::dbg_plain_assign(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            dbg!(total = 5);
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            dbg!(total = 5);
            emit_tag("b");
            total
        }
    "#},
    "dbg!(total = 5);",
    true
)]
#[case::nested_println_assign(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            println!("v", (total = 5));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            println!("v", (total = 5));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("v", (total = 5));"#,
    true
)]
#[case::println_named_format_arg(
    indoc! {r#"
        pub fn f_a(total: i32) -> i32 {
            println!("{total}", total = 5);
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(total: i32) -> i32 {
            println!("{total}", total = 5);
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{total}", total = 5);"#,
    false
)]
#[case::println_nested_format_named_arg(
    indoc! {r#"
        pub fn f_a(total: i32) -> i32 {
            println!("{}", format!("{total}", total = 5));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(total: i32) -> i32 {
            println!("{}", format!("{total}", total = 5));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{}", format!("{total}", total = 5));"#,
    false
)]
#[case::println_nested_scoped_format_named_arg(
    indoc! {r#"
        pub fn f_a(total: i32) -> i32 {
            println!("{}", std::format!("{total}", total = 5));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(total: i32) -> i32 {
            println!("{}", std::format!("{total}", total = 5));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{}", std::format!("{total}", total = 5));"#,
    false
)]
#[case::println_nested_dbg_assign_still_rejected(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            println!("{}", dbg!(total = 5));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            println!("{}", dbg!(total = 5));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{}", dbg!(total = 5));"#,
    true
)]
#[case::println_nested_format_parenthesized_assign_still_rejected(
    indoc! {r#"
        pub fn f_a(mut total: i32) -> i32 {
            println!("{}", format!("v", (total = 5)));
            emit_tag("a");
            total
        }
    "#},
    indoc! {r#"
        pub fn f_b(mut total: i32) -> i32 {
            println!("{}", format!("v", (total = 5)));
            emit_tag("b");
            total
        }
    "#},
    r#"println!("{}", format!("v", (total = 5)));"#,
    true
)]
fn rust_macro_plain_named_args_distinguish_format_from_assignments(
    #[case] src_a: &str,
    #[case] src_b: &str,
    #[case] start_pat: &str,
    #[case] expects_rejected: bool,
) {
    let sites = vec![
        span_inclusive(
            Language::Rust,
            "src/a.rs",
            src_a,
            start_pat,
            r#"emit_tag("a");"#,
        ),
        span_inclusive(
            Language::Rust,
            "src/b.rs",
            src_b,
            start_pat,
            r#"emit_tag("b");"#,
        ),
    ];
    let outcome = plan_extract_refactor("run_macro", &sites, &[], &RefactorConfig::default())
        .expect("plan macro");
    assert_eq!(
        !outcome.applicable, expects_rejected,
        "msg={}",
        outcome.message
    );
}

#[rstest]
#[case::nested_format_named_arg(
    r#"println!("{}", format!("{total}", total = 5));"#,
    MutationShape::ReadOnly
)]
#[case::nested_tracing_dotted_field(
    r#"assert!({ tracing::info!(total.count = 5); true });"#,
    MutationShape::ReadOnly
)]
#[case::nested_write_first_arg(
    r#"assert!(write!(total, "ok").is_ok());"#,
    MutationShape::MethodOrIndex
)]
#[case::nested_dbg_assign(r#"println!("{}", dbg!(total = 5));"#, MutationShape::DirectAssign)]
fn nested_rust_macros_classify_mutation_shape(#[case] code: &str, #[case] expected: MutationShape) {
    assert_eq!(
        classify_var_mutation(Language::Rust, "total", code),
        expected
    );
}
