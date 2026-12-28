use serde_json::json;

use super::{parent_dir, percent_decode, read_json_string_list};

#[test]
fn parent_dir_splits_posix_paths() {
    assert_eq!(parent_dir("Cargo.toml"), "", "root file has empty parent");
    assert_eq!(
        parent_dir("crates/core/src/lib.rs"),
        "crates/core/src",
        "nested file returns parent directory"
    );
}

#[test]
fn percent_decode_handles_valid_and_invalid_escapes() {
    assert_eq!(
        percent_decode("/tmp/hello%20world%2Ftest"),
        Some("/tmp/hello world/test".to_owned()),
        "valid escapes must decode"
    );
    assert_eq!(
        percent_decode("/tmp/%2"),
        None,
        "truncated escape must return None"
    );
    assert_eq!(
        percent_decode("/tmp/%ZZ"),
        None,
        "non-hex escape must return None"
    );
    assert_eq!(
        percent_decode("/tmp/%FF"),
        None,
        "invalid UTF-8 bytes must return None"
    );
}

#[test]
fn read_json_string_list_extracts_strings_and_ignores_missing() {
    let doc = json!({ "rules": { "allow": ["a", 42, "b"] } });
    assert_eq!(
        read_json_string_list(&doc, "rules", "allow"),
        Some(vec!["a".to_owned(), "b".to_owned()]),
        "string entries must be extracted"
    );
    assert_eq!(
        read_json_string_list(&doc, "rules", "missing"),
        None,
        "missing key must return None"
    );
}
