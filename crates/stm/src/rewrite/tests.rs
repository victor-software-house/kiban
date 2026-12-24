use std::path::PathBuf;

use indoc::indoc;
use kiban_syntax::Parser;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::{RewriteRequest, build_edit_plan_for_file, render_rewrite};
use crate::config::StmConfig;
use crate::matcher::find_matches;
use crate::template::compile_template;

fn parse(lang: Language, src: &str) -> kiban_syntax::Tree {
    let mut parser = Parser::new();
    parser.set_language(&lang.grammar()).expect("grammar");
    parser.parse(src, None).expect("parse")
}

#[rstest]
#[case::rust(
    Language::Rust,
    "fn f(a: i32, b: i32) -> i32 { double(a + b) }",
    "fn f(count: i32) -> i32 { double(count) }"
)]
#[case::typescript(
    Language::TypeScript,
    "function f(a: number, b: number) { return double(a + b); }",
    "function f(count: number) { return double(count); }"
)]
#[case::go(
    Language::Go,
    indoc! {"
        package p
        func f(a int, b int) int { return double(a + b) }
    "},
    indoc! {"
        package p
        func f(count int) int { return double(count) }
    "}
)]
#[case::swift(
    Language::Swift,
    "func f(_ a: Int, _ b: Int) -> Int { return double(a + b) }",
    "func f(_ count: Int) -> Int { return double(count) }"
)]
#[case::luau(
    Language::Luau,
    "local function f(a, b) return double(a + b) end",
    "local function f(count) return double(count) end"
)]
fn auto_parens_adds_parens_on_precedence_shift_and_skips_safe_captures(
    #[case] lang: Language,
    #[case] src_shift: &str,
    #[case] src_safe: &str,
) {
    let cfg = StmConfig::default();
    let tpl = compile_template(lang, "double($X)", &cfg, &[]).expect("compile");

    let shift_matches = find_matches(&tpl, &parse(lang, src_shift), src_shift, &cfg);
    let shift_first = shift_matches.matches.first().expect("shift match");
    let shift_out =
        render_rewrite(lang, "$X * 2", &shift_first.captures, &cfg, None).expect("render");
    assert_eq!(
        shift_out.text, "(a + b) * 2",
        "precedence shift in {lang:?} must wrap capture in parens"
    );

    let safe_matches = find_matches(&tpl, &parse(lang, src_safe), src_safe, &cfg);
    let safe_first = safe_matches.matches.first().expect("safe match");
    let safe_out =
        render_rewrite(lang, "$X * 2", &safe_first.captures, &cfg, None).expect("render");
    assert_eq!(
        safe_out.text, "count * 2",
        "safe capture in {lang:?} must skip extra parens"
    );
}

#[test]
fn build_edit_plan_creates_verified_diff_and_supports_luau_transform() {
    let cfg = StmConfig::default();
    let tpl = compile_template(Language::Rust, "double($X)", &cfg, &[]).expect("compile");
    let src = "fn calc(a: i32, b: i32) -> i32 { double(a + b) }";
    let report = find_matches(&tpl, &parse(Language::Rust, src), src, &cfg);

    let req = RewriteRequest {
        id: "demo/double",
        summary: "inline double call",
        lang: Language::Rust,
        file_path: PathBuf::from("src/calc.rs"),
        replacement_template: "$X * 2",
        transform_luau: None,
    };
    let plan = build_edit_plan_for_file(&req, src, &report.matches, &cfg).expect("edit plan");
    assert_eq!(plan.files.len(), 1, "one file planned");
    let file_plan = plan.files.first().expect("file plan");
    let updated = file_plan.apply_to_str(src).expect("apply in memory");
    assert_eq!(
        updated, "fn calc(a: i32, b: i32) -> i32 { (a + b) * 2 }",
        "edit plan rewrites cleanly with safe parens"
    );

    let luau_out = render_rewrite(
        Language::Rust,
        "$X",
        &report.matches.first().expect("match").captures,
        &cfg,
        Some(r#"return "(" .. captures.X .. ") * 2""#),
    )
    .expect("luau transform");
    assert_eq!(luau_out.text, "(a + b) * 2", "luau transform renders text");
}
