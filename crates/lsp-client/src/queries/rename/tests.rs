use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use serde_json::json;

use super::{decode_prepared_rename, decode_workspace_edits, extract_type_from_hover};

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
#[case::rust_bare_scoped("std::path::PathBuf", "std::path::PathBuf")]
#[case::ts_local_var(indoc! {"
    ```typescript
    (local var) count: number
    ```
"}, "number")]
#[case::go_var(indoc! {"
    ```go
    var total int64
    ```
"}, "int64")]
#[case::py_variable(indoc! {"
    ```python
    (variable) amount: float
    ```
"}, "float")]
fn hover_type_extraction_normalizes_server_formats(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(extract_type_from_hover(raw), expected);
}

#[test]
fn decode_workspace_edits_reads_changes_and_document_changes() {
    let root = Path::new("/repo");
    let payload = json!({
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
    let edits = decode_workspace_edits(&payload, root);
    assert_eq!(edits.len(), 2);
    assert_eq!(edits[0].path, "src/a.rs");
    assert_eq!(edits[0].new_text, "renamed");
    assert_eq!(edits[1].path, "src/b.rs");
    assert_eq!(edits[1].start_line, 3);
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
