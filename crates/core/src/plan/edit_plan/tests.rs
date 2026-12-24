use std::path::PathBuf;

use super::{ByteEdit, FileEditPlan};

#[test]
fn file_edit_plan_rejects_overlapping_or_out_of_bounds_edits() {
    let overlap = FileEditPlan::new(
        PathBuf::from("src/lib.rs"),
        "let x = 1 + 2;",
        vec![
            ByteEdit {
                start: 4,
                end: 10,
                replacement: "y".to_owned(),
            },
            ByteEdit {
                start: 8,
                end: 12,
                replacement: "z".to_owned(),
            },
        ],
    );
    assert!(overlap.is_err(), "overlapping byte edits must fail");

    let oob = FileEditPlan::new(
        PathBuf::from("src/lib.rs"),
        "short",
        vec![ByteEdit {
            start: 0,
            end: 99,
            replacement: "x".to_owned(),
        }],
    );
    assert!(oob.is_err(), "out-of-bounds edit must fail");
}

#[test]
fn file_edit_plan_renders_unified_diff_and_applies_in_memory() {
    let original = "fn demo() { let a = 1; }";
    let start = original.find("let a = 1;").expect("find target");
    let end = start + "let a = 1;".len();
    let fep = FileEditPlan::new(
        PathBuf::from("demo.rs"),
        original,
        vec![ByteEdit {
            start,
            end,
            replacement: "let a = 10;".to_owned(),
        }],
    )
    .expect("build file edit plan");
    assert!(
        fep.unified_diff.starts_with("--- a/demo.rs"),
        "unified diff renders header: {}",
        fep.unified_diff
    );
    let updated = fep.apply_to_str(original).expect("apply in memory");
    assert_eq!(
        updated, "fn demo() { let a = 10; }",
        "in-memory apply updates exact span"
    );
}
