use std::{
    error::Error,
    io::{Error as IoError, ErrorKind},
    path::PathBuf,
};

use rstest::rstest;

use super::KibanError;

#[test]
fn io_error_exposes_source_and_formats_path() {
    let err = KibanError::io(
        "src/lib.rs",
        IoError::new(ErrorKind::NotFound, "no such file"),
    );
    assert_eq!(
        err.to_string(),
        "src/lib.rs: no such file",
        "io display message"
    );
    let source = err.source().expect("io variant must expose Error::source");
    assert_eq!(source.to_string(), "no such file", "io source display");
}

#[rstest]
#[case::config(KibanError::config(".luaurc", "invalid json"), ".luaurc: invalid json")]
#[case::unsafe_require(
    KibanError::UnsafeRequire {
        specifier: "../secret".to_owned(),
        reason: "parent traversal".to_owned(),
    },
    r#"require("../secret") rejected: parent traversal"#
)]
#[case::luau_with_path(
    KibanError::luau(Some(PathBuf::from(".kiban/init.luau")), "runtime limit"),
    ".kiban/init.luau: runtime limit"
)]
#[case::luau_without_path(KibanError::luau(None, "syntax error"), "luau: syntax error")]
#[case::plan(KibanError::Plan("bad plan".to_owned()), "bad plan")]
#[case::eval(KibanError::Eval("eval failure".to_owned()), "eval failure")]
#[case::invalid_option(
    KibanError::invalid_option("map", "damping", "must be finite"),
    "map.damping: must be finite"
)]
#[case::unknown_option(
    KibanError::unknown_option("map", "extra"),
    "unknown map option `extra`"
)]
#[case::invalid_setting(
    KibanError::invalid_setting("severity", "fatal", r#""error" or "warn""#),
    r#"invalid severity `fatal`: expected "error" or "warn""#
)]
#[case::out_of_range(
    KibanError::out_of_range("map.max_iters", 0usize, "must be positive"),
    "map.max_iters `0` out of range: must be positive"
)]
#[case::duplicate_id(
    KibanError::duplicate_id("rule", "rust/unwrap"),
    "duplicate rule `rust/unwrap`"
)]
#[case::unknown_reference(KibanError::unknown_reference("profile", "ci"), "unknown profile `ci`")]
#[case::invalid_pattern(
    KibanError::invalid_pattern("glob", "[unclosed", "unclosed class"),
    "invalid glob `[unclosed`: unclosed class"
)]
#[case::parse(
    KibanError::parse("TOML", "unexpected eof"),
    "invalid TOML: unexpected eof"
)]
#[case::serialization(
    KibanError::serialization("JSON", "non-string key"),
    "failed to serialize JSON: non-string key"
)]
#[case::grammar(
    KibanError::grammar("rust", "missing feature"),
    "grammar error for `rust`: missing feature"
)]
#[case::subprocess(
    KibanError::subprocess("git", "exited with 128"),
    "command `git` failed: exited with 128"
)]
#[case::lsp(
    KibanError::lsp("rust-analyzer", "timed out"),
    "LSP `rust-analyzer`: timed out"
)]
#[case::operation(
    KibanError::operation("cache write", "disk full"),
    "cache write: disk full"
)]
fn structured_error_constructors_format_and_have_no_source(
    #[case] err: KibanError,
    #[case] expected_display: &str,
) {
    assert_eq!(err.to_string(), expected_display, "formatted display text");
    assert!(
        err.source().is_none(),
        "non-Io error variants should not report a nested source"
    );
}
