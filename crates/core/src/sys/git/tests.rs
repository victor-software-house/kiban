use std::collections::BTreeSet;

use rstest::rstest;

use super::{parse_nul_paths, validate_ref_arg};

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
