use rstest::rstest;

use super::advance_rust_attr_depth;

#[rstest]
#[case::plain_open("#![allow(", 0, 2)]
#[case::balanced_line(r#"#![allow(clippy::all, reason = "ok")]"#, 0, 0)]
#[case::brackets_in_string(r#"reason = "ignore [({ and escaped \"["]"#, 1, 0)]
#[case::brackets_in_char_literal("x = '['; y = '\\''; z = ']'", 1, 1)]
#[case::brackets_in_line_comment("foo // ignore [[[ here", 2, 2)]
#[case::close_nested(")]", 2, 0)]
fn advance_rust_attr_depth_skips_literals_and_comments(
    #[case] line: &str,
    #[case] start_depth: usize,
    #[case] expected_depth: usize,
) {
    assert_eq!(advance_rust_attr_depth(line, start_depth), expected_depth);
}
