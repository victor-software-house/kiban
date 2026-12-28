use std::{collections::BTreeSet, process::Command};

use rstest::rstest;

use super::{parse_nul_paths, run_command, validate_ref_arg};
use crate::error::KibanError;

#[rstest]
#[case::valid_head("HEAD", true)]
#[case::valid_branch("origin/main", true)]
#[case::empty("", false)]
#[case::flag_injection("--upload-pack=sh", false)]
#[case::short_flag("-n", false)]
fn validate_ref_arg_rejects_empty_and_option_like_refs(
    #[case] raw: &str,
    #[case] expected_ok: bool,
) {
    assert_eq!(validate_ref_arg(raw).is_ok(), expected_ok);
}

#[test]
fn parse_nul_paths_normalizes_separators_and_skips_empty_entries() {
    let parsed = parse_nul_paths(b"src/a.rs\0crates\\b\\lib.rs\0\0");
    assert_eq!(
        parsed,
        BTreeSet::from(["crates/b/lib.rs".to_owned(), "src/a.rs".to_owned()])
    );
}

#[test]
fn run_command_rejects_non_utf8_stdout_instead_of_lossy_decoding() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", r"printf '\377\376'"]);
    let err = run_command(&mut cmd, "binary-blob").expect_err("invalid UTF-8 must error");
    assert!(
        matches!(
            err,
            KibanError::Subprocess {
                program: _,
                detail: _
            }
        ),
        "expected Subprocess error, got {err:?}"
    );
}
