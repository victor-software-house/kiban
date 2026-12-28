use indoc::{formatdoc, indoc};
use insta::assert_snapshot;
use kiban::core::plan::Severity;
use rstest::rstest;

use crate::common::{Fixture, ReportExt as _, render_diagnostics};

#[rstest]
#[case::max_path_segments_three_segments(
    indoc! {r#"
        pub fn run() {
            let _ = std::fs::read_to_string("a");
        }
    "#},
    "rust/max-path-segments",
    Some(Severity::Error)
)]
#[case::max_path_segments_generic_prefix(
    indoc! {"
        pub fn run() {
            let _ = alloc::vec::Vec::<u8>::new();
        }
    "},
    "rust/max-path-segments",
    Some(Severity::Error)
)]
#[case::max_path_segments_two_segments_clean(
    indoc! {"
        use std::io;
        pub fn run() -> io::Result<()> {
            let _ = env::args();
            Ok(())
        }
    "},
    "rust/max-path-segments",
    None
)]
#[case::max_path_segments_self_and_type_param_clean(
    indoc! {"
        pub fn assoc<T: Iterator>() {
            let _: Option<T::Item> = None;
        }
        impl Foo {
            fn make() -> Self::Inner::Value { todo!() }
        }
    "},
    "rust/max-path-segments",
    None
)]
#[case::max_path_segments_use_attr_vis_clean(
    indoc! {r#"
        use std::collections::BTreeMap;
        #[cfg(feature = "std")]
        pub(in crate::a::b) fn ok() -> BTreeMap<u8, u8> {
            BTreeMap::new()
        }
    "#},
    "rust/max-path-segments",
    None
)]
#[case::if_else_literal_chain_strings(
    indoc! {r#"
        pub fn pick(x: &str) -> u8 {
            if x == "a" {
                1
            } else if "b" == x {
                2
            } else {
                3
            }
        }
    "#},
    "rust/if-else-literal-chain",
    Some(Severity::Error)
)]
#[case::if_else_literal_chain_chars_and_ints(
    indoc! {"
        pub fn digit(n: u8) -> u8 {
            if n == 1 { 10 } else if n == 2 { 20 } else { 0 }
        }
    "},
    "rust/if-else-literal-chain",
    Some(Severity::Error)
)]
#[case::if_else_literal_chain_different_vars_clean(
    indoc! {r#"
        pub fn pick(a: &str, b: &str) -> u8 {
            if a == "x" { 1 } else if b == "y" { 2 } else { 3 }
        }
    "#},
    "rust/if-else-literal-chain",
    None
)]
#[case::no_long_if_else_chain_three_branches(
    indoc! {"
        pub fn grade(a: bool, b: bool, c: bool) -> u8 {
            if a { 1 } else if b { 2 } else if c { 3 } else { 4 }
        }
    "},
    "rust/no-long-if-else-chain",
    Some(Severity::Warn)
)]
#[case::no_long_if_else_chain_two_branches_clean(
    indoc! {"
        pub fn grade(a: bool, b: bool) -> u8 {
            if a { 1 } else if b { 2 } else { 3 }
        }
    "},
    "rust/no-long-if-else-chain",
    None
)]
#[case::no_collection_push_ladder_four_pushes(
    indoc! {"
        pub fn build() -> Vec<i32> {
            let mut items = Vec::new();
            items.push(1);
            items.push(2);
            items.push(3);
            items.push(4);
            items
        }
    "},
    "rust/no-collection-push-ladder",
    Some(Severity::Warn)
)]
#[case::no_collection_push_ladder_three_pushes_clean(
    indoc! {"
        pub fn build() -> Vec<i32> {
            let mut items = Vec::new();
            items.push(1);
            items.push(2);
            items.push(3);
            items
        }
    "},
    "rust/no-collection-push-ladder",
    None
)]
#[case::no_collection_push_ladder_different_receivers_clean(
    indoc! {"
        pub fn build() {
            let mut a = Vec::new();
            let mut b = Vec::new();
            a.push(1);
            a.push(2);
            b.push(3);
            b.push(4);
        }
    "},
    "rust/no-collection-push-ladder",
    None
)]
#[case::no_early_return_ladder_three_guards_error(
    indoc! {"
        pub fn parse(a: Option<i32>, b: Option<i32>, c: Option<i32>) -> i32 {
            let Some(x) = a else { return 0; };
            if x < 0 { return 1; }
            let Some(y) = b else { return 2; };
            y + c.unwrap_or(0)
        }
    "},
    "rust/no-early-return-ladder",
    Some(Severity::Error)
)]
#[case::no_early_return_ladder_two_guards_warn(
    indoc! {"
        pub fn parse(a: Option<i32>, b: Option<i32>) -> i32 {
            let Some(x) = a else { return 0; };
            if x < 0 { return 1; }
            b.unwrap_or(x)
        }
    "},
    "rust/no-early-return-ladder",
    Some(Severity::Warn)
)]
#[case::no_early_return_ladder_one_guard_and_else_clean(
    indoc! {"
        pub fn parse(a: Option<i32>) -> i32 {
            let Some(x) = a else { return 0; };
            if x < 0 { return 1; } else { x }
        }
    "},
    "rust/no-early-return-ladder",
    None
)]
#[case::no_early_return_ladder_non_consecutive_guards_clean(
    indoc! {"
        pub fn parse(a: Option<i32>, b: Option<i32>) -> i32 {
            let Some(x) = a else { return 0; };
            let doubled = x * 2;
            let Some(y) = b else { return doubled; };
            let summed = doubled + y;
            if summed < 0 { return 0; }
            summed
        }
    "},
    "rust/no-early-return-ladder",
    None
)]
#[case::no_manual_field_projection_struct_three_error(
    indoc! {"
        pub fn project(src: &Src) -> Dst {
            Dst {
                a: src.a,
                b: src.b.clone(),
                c: src.c().to_owned(),
            }
        }
    "},
    "rust/no-manual-field-projection",
    Some(Severity::Error)
)]
#[case::no_manual_field_projection_struct_two_warn(
    indoc! {"
        pub fn project(src: &Src) -> Dst {
            Dst {
                a: src.a,
                b: src.b.into(),
                extra: 1,
            }
        }
    "},
    "rust/no-manual-field-projection",
    Some(Severity::Warn)
)]
#[case::no_manual_field_projection_destructure_three_error(
    indoc! {"
        pub fn project(Src { a, b, c: renamed }: Src) -> Dst {
            Dst {
                a,
                b: b.clone(),
                z: renamed.into(),
            }
        }
    "},
    "rust/no-manual-field-projection",
    Some(Severity::Error)
)]
#[case::no_manual_field_projection_destructure_two_warn(
    indoc! {"
        pub fn project(src: Src) -> Dst {
            let Src { a, b } = src;
            Dst { a, b, c: 9 }
        }
    "},
    "rust/no-manual-field-projection",
    Some(Severity::Warn)
)]
#[case::no_manual_field_projection_excluded_getters_clean(
    indoc! {"
        pub fn stats(items: &[u8]) -> Stats {
            Stats {
                len: items.len(),
                is_empty: items.is_empty(),
                as_ptr: items.as_slice().len(),
            }
        }
    "},
    "rust/no-manual-field-projection",
    None
)]
#[case::no_passthrough_wrapper_sync(
    indoc! {"
        pub fn run(a: i32, b: u32) -> i32 {
            inner::run(a, b)
        }
    "},
    "rust/no-passthrough-wrapper",
    Some(Severity::Error)
)]
#[case::no_passthrough_wrapper_module_named_like_primitive(
    indoc! {"
        pub fn from_utf8(v: &[u8]) -> Result<&str, std::str::Utf8Error> {
            std::str::from_utf8(v)
        }
    "},
    "rust/no-passthrough-wrapper",
    Some(Severity::Error)
)]
#[case::no_passthrough_wrapper_async_return(
    indoc! {"
        pub(crate) async fn load(id: u64) -> u64 {
            return inner::load(id).await;
        }
    "},
    "rust/no-passthrough-wrapper",
    Some(Severity::Error)
)]
#[case::no_passthrough_wrapper_exempt_cases_clean(
    indoc! {r#"
        fn private_wrap(x: i32) -> i32 { inner::private_wrap(x) }
        pub fn generic<T>(x: T) -> T { inner::generic(x) }
        pub extern "C" fn abi(x: i32) -> i32 { inner::abi(x) }
        #[cfg(unix)]
        pub fn platform(x: i32) -> i32 { inner::platform(x) }
        pub fn renamed(x: i32) -> i32 { inner::other(x) }
        pub fn transformed(x: i32) -> i32 { inner::transformed(x + 1) }
        pub fn now() -> Instant { Instant::now() }
        pub fn default() -> Thing { Thing::default() }
        pub fn new() -> Vec<u8> { Vec::<u8>::new() }
        pub fn max(a: u32, b: u32) -> u32 { u32::max(a, b) }
        pub fn min(a: u32, b: u32) -> u32 { core::primitive::u32::min(a, b) }
        impl S {
            pub fn method(x: i32) -> i32 { inner::method(x) }
        }
    "#},
    "rust/no-passthrough-wrapper",
    None
)]
#[case::no_repeated_use_prefix_adjacent_decls(
    indoc! {"
        use std::fs;
        use std::io;
    "},
    "rust/no-repeated-use-prefix",
    Some(Severity::Error)
)]
#[case::no_repeated_use_prefix_use_list(
    indoc! {"
        use std::{io::Read, io::Write};
    "},
    "rust/no-repeated-use-prefix",
    Some(Severity::Error)
)]
#[case::no_repeated_use_prefix_use_list_with_plain_ident(
    indoc! {"
        use std::{io::Read, io};
    "},
    "rust/no-repeated-use-prefix",
    Some(Severity::Error)
)]
#[case::no_repeated_use_prefix_clean_nested_and_vis(
    indoc! {"
        use std::{fs, io::{self, Read}};
        pub use std::path::Path;
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;
    "},
    "rust/no-repeated-use-prefix",
    None
)]
#[case::no_stringly_error_format_variant(
    indoc! {r#"
        pub fn fail(name: &str) -> ParseError {
            ParseError::InvalidSchema(format!("bad {name}"))
        }
    "#},
    "rust/no-stringly-error-format",
    Some(Severity::Error)
)]
#[case::no_stringly_error_format_method_and_non_error_clean(
    indoc! {r#"
        pub fn ok(name: &str) {
            let _ = ParseError::invalid(format!("bad {name}"));
            let _ = Notice::Message(format!("hi {name}"));
        }
    "#},
    "rust/no-stringly-error-format",
    None
)]
#[case::no_super_super_path(
    indoc! {"
        use super::super::core::Thing;
    "},
    "rust/no-super-super",
    Some(Severity::Error)
)]
#[case::no_super_super_use_list(
    indoc! {"
        use super::{sibling, super::ancestor};
    "},
    "rust/no-super-super",
    Some(Severity::Error)
)]
#[case::no_super_super_single_hop_clean(
    indoc! {"
        use super::sibling;
        use crate::root::item;
    "},
    "rust/no-super-super",
    None
)]
fn rust_hygiene_rules_match_positive_and_negative_cases(
    #[case] src: &str,
    #[case] rule_id: &str,
    #[case] expected: Option<Severity>,
) {
    let report = Fixture::with_luau(
        "rust-hygiene",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
        "#},
    )
    .file("src/lib.rs", src)
    .check();

    let hits = report.rule_diags(rule_id);
    match expected {
        Some(sev) => {
            assert_eq!(
                hits.len(),
                1,
                "expected 1 {rule_id} diagnostic, got: {:?}",
                report.diagnostics
            );
            assert_eq!(
                hits[0].severity, sev,
                "unexpected severity for {rule_id}: {hits:?}"
            );
        }
        None => report.assert_no_rule(rule_id),
    }
}

#[test]
fn rust_hygiene_configure_paths_and_wrappers() {
    let report = Fixture::with_luau(
        "rust-hygiene-config-paths",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
            configure "rust/max-path-segments" {
                max_segments = 3,
                severity = "warn",
                allow = { "generated::" },
            }
            configure "rust:max-path-segments" {
                allow = { "compat::" },
            }
            configure "rust/no-super-super" { severity = "warn" }
            configure "rust/no-passthrough-wrapper" { severity = "off" }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {"
            use super::super::root;
            pub fn passthrough(x: i32) -> i32 { inner::passthrough(x) }
            pub fn paths() {
                let _ = a::b::c();
                let _ = generated::a::b::c();
                let _ = compat::a::b::c();
                let _ = a::b::c::d();
            }
        "},
    )
    .check();

    assert_snapshot!(
        render_diagnostics(&report.diagnostics),
        @"
        src/lib.rs:1:5 [warn] rust/no-super-super: Avoid `super::super::` relative climbs; import from `crate::` instead
        src/lib.rs:7:13 [warn] rust/max-path-segments: Rust path has 4 segments (max 3); import or alias the parent module or type with `use`
        "
    );
}

#[test]
fn custom_rule_allows_normalize_colon_and_slash_ids() {
    let report = Fixture::with_luau(
        "custom-rule-allow-norm",
        indoc! {r#"
            disable { "duplicates", "rust/structure" }
            rule "custom:ban-call" {
                lang = "rust",
                on = "call_expression",
                severity = "error",
                message = "banned call",
            }
            configure "custom/ban-call" {
                allow = { "allowed_call" },
            }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {"
            pub fn run() {
                allowed_call();
                blocked_call();
            }
        "},
    )
    .check();

    let hits = report.rule_diags("custom:ban-call");
    assert_eq!(hits.len(), 1, "only blocked_call should fire: {hits:?}");
    assert_eq!(hits[0].span.line, 3);
}

#[test]
fn rust_hygiene_configure_ladders_and_projection() {
    let report = Fixture::with_luau(
        "rust-hygiene-config-ladders",
        indoc! {r#"
            use { "@std/rust" }
            disable { "duplicates", "rust/structure" }
            configure "rust/no-long-if-else-chain" { min_branches = 4, severity = "error" }
            configure "rust/no-collection-push-ladder" { min_calls = 3, severity = "error" }
            configure "rust/no-early-return-ladder" { warn_guards = 0, min_guards = 3 }
            configure "rust/no-manual-field-projection" { warn_fields = 0, min_fields = 4 }
        "#},
    )
    .file(
        "src/lib.rs",
        indoc! {"
            pub fn branches(a: bool, b: bool, c: bool, d: bool) -> u8 {
                let x = if a { 1 } else if b { 2 } else if c { 3 } else { 4 };
                if a { x } else if b { 2 } else if c { 3 } else if d { 4 } else { 5 }
            }
            pub fn pushes() {
                let mut v = Vec::new();
                v.push(1);
                v.push(2);
                v.push(3);
            }
            pub fn two_guards(a: Option<i32>, b: Option<i32>) -> i32 {
                let Some(x) = a else { return 0; };
                if x < 0 { return 1; }
                b.unwrap_or(x)
            }
            pub fn three_fields(s: &Src) -> Dst {
                Dst { a: s.a, b: s.b, c: s.c }
            }
        "},
    )
    .check();

    assert_snapshot!(
        render_diagnostics(&report.diagnostics),
        @"
        src/lib.rs:3:5 [error] rust/no-long-if-else-chain: If/else-if chain has 4 branches (limit 4); prefer match or helper dispatch
        src/lib.rs:7:5 [error] rust/no-collection-push-ladder: 3 consecutive push/insert calls on one collection (limit 3); build declaratively with from([...]), vec![...], or extend([...])
        "
    );
}

#[rstest]
#[case::max_segments_zero(r#"configure "rust/max-path-segments" { max_segments = 0 }"#)]
#[case::min_branches_one(r#"configure "rust/no-long-if-else-chain" { min_branches = 1 }"#)]
#[case::min_calls_one(r#"configure "rust/no-collection-push-ladder" { min_calls = 1 }"#)]
#[case::early_return_warn_gt_fail(
    r#"configure "rust/no-early-return-ladder" { warn_guards = 4, min_guards = 2 }"#
)]
#[case::projection_warn_gt_fail(
    r#"configure "rust/no-manual-field-projection" { warn_fields = 4, min_fields = 2 }"#
)]
#[case::invalid_severity(r#"configure "rust/no-super-super" { severity = "bogus" }"#)]
#[case::unknown_key(r#"configure "rust/no-super-super" { unknown_flag = true }"#)]
fn rust_hygiene_config_rejects_invalid_overrides(#[case] override_line: &str) {
    let err = Fixture::with_luau(
        "rust-hygiene-invalid-cfg",
        &formatdoc! {r#"
            use {{ "@std/rust" }}
            {override_line}
        "#},
    )
    .file("src/lib.rs", "pub fn ok() {}\n")
    .expect_plan_err();
    assert!(!err.is_empty(), "invalid override must return an error");
}
