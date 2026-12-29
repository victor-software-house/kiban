use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use serde_json::json;

use super::{decode_prepared_rename, decode_workspace_edits, extract_type_from_hover};
use crate::transport::file_uri_to_rel_path;

#[rstest]
#[case::bare_fenced(indoc! {"
    ```ts
    string
    ```
"}, "string")]
#[case::rust_let_mut(indoc! {"
    ```rust
    let mut subtotal: i64
    ```
"}, "i64")]
#[case::rust_scoped_type(indoc! {"
    ```rust
    let items: std::vec::Vec<u32>
    ```
"}, "std::vec::Vec<u32>")]
#[case::rust_associated_type_binding(indoc! {"
    ```rust
    let it: Box<dyn Iterator<Item = u32>> = make_iter();
    ```
"}, "Box<dyn Iterator<Item = u32>>")]
#[case::rust_module_path_before_const_decl(indoc! {"
    ```rust
    mycrate::config
    ```

    ```rust
    pub const LIMIT: usize = 10
    ```
"}, "usize")]
#[case::rust_pub_crate_const(indoc! {"
    ```rust
    mycrate::config
    ```

    ```rust
    pub(crate) const LIMIT: usize = 10
    ```
"}, "usize")]
#[case::rust_pub_field(indoc! {"
    ```rust
    mycrate::Order
    ```

    ```rust
    pub total: i64
    ```
"}, "i64")]
#[case::rust_multiline_fn_not_param_type(indoc! {"
    ```rust
    mycrate::parser
    ```

    ```rust
    pub fn parse(
        raw: &str,
    ) -> i64
    ```
"}, "")]
#[case::rust_bare_scoped("std::path::PathBuf", "std::path::PathBuf")]
#[case::ts_local_var(indoc! {"
    ```typescript
    (local var) count: number
    ```
"}, "number")]
#[case::ts_arrow_fn_type(indoc! {"
    ```typescript
    const handler: (x: number) => void = fnImpl
    ```
"}, "(x: number) => void")]
#[case::go_var(indoc! {"
    ```go
    var total int64
    ```
"}, "int64")]
#[case::go_untyped_const(indoc! {"
    ```go
    const limit untyped int = 5
    ```
"}, "")]
#[case::py_variable(indoc! {"
    ```python
    (variable) amount: float
    ```
"}, "float")]
fn hover_type_extraction_normalizes_server_formats(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(extract_type_from_hover(raw), expected);
}

#[test]
fn decode_workspace_edits_prefers_document_changes_and_falls_back_to_changes() {
    let root = Path::new("/repo");
    let both = json!({
        "changes": {
            "file:///repo/src/a.rs": [{
                "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 7 } },
                "newText": "renamed"
            }]
        },
        "documentChanges": [{
            "textDocument": { "uri": "file:///repo/src/b.rs", "version": 1 },
            "edits": [{
                "range": { "start": { "line": 3, "character": 0 }, "end": { "line": 3, "character": 3 } },
                "newText": "renamed"
            }]
        }]
    });
    let from_doc_changes = decode_workspace_edits(&both, root);
    assert_eq!(from_doc_changes.len(), 1);
    assert_eq!(from_doc_changes[0].path, "src/b.rs");
    assert_eq!(from_doc_changes[0].start_line, 3);

    let changes_only = json!({
        "changes": {
            "file:///repo/src/a.rs": [{
                "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 7 } },
                "newText": "renamed"
            }]
        }
    });
    let from_changes = decode_workspace_edits(&changes_only, root);
    assert_eq!(from_changes.len(), 1);
    assert_eq!(from_changes[0].path, "src/a.rs");
    assert_eq!(from_changes[0].new_text, "renamed");
}

#[test]
fn decode_prepared_rename_handles_range_and_default_behavior() {
    let with_placeholder = json!({
        "range": { "start": { "line": 2, "character": 5 }, "end": { "line": 2, "character": 9 } },
        "placeholder": "calc"
    });
    let prep = decode_prepared_rename(&with_placeholder, 0, 0).expect("prepared");
    assert_eq!(prep.placeholder, "calc");
    assert_eq!((prep.start_line, prep.start_char, prep.end_char), (2, 5, 9));

    let default_beh = json!({ "defaultBehavior": true });
    let prep2 = decode_prepared_rename(&default_beh, 4, 8).expect("default");
    assert_eq!((prep2.start_line, prep2.start_char), (4, 8));
}

#[test]
fn file_uri_to_rel_path_decodes_utf8_and_reserved_percent_escapes() {
    let root = Path::new("/repo");
    assert_eq!(
        file_uri_to_rel_path("file:///repo/src/caf%C3%A9/%5Bid%5D.tsx", root),
        "src/café/[id].tsx"
    );
    assert_eq!(
        file_uri_to_rel_path("file:///repo/src/100%2520ok.rs", root),
        "src/100%20ok.rs"
    );
}
