mod fixture;

use std::{fs, path::PathBuf};

use rstest::rstest;

use self::fixture::TestDir;
use super::{ByteEdit, EditPlan, FileEditPlan};
use crate::error::KibanError;

#[rstest]
#[case::past_eof("short", 0, 99, "0..99", "must lie within 0..=5 for src/lib.rs")]
#[case::inverted_span("short", 4, 2, "4..2", "must lie within 0..=5 for src/lib.rs")]
fn file_edit_plan_rejects_out_of_bounds_edits(
    #[case] original: &str,
    #[case] start: usize,
    #[case] end: usize,
    #[case] expected_actual: &str,
    #[case] expected_constraint: &str,
) {
    let err = FileEditPlan::new(
        PathBuf::from("src/lib.rs"),
        original,
        vec![ByteEdit {
            start,
            end,
            replacement: "x".to_owned(),
        }],
    )
    .expect_err("out-of-bounds edit must fail");
    let KibanError::OutOfRange {
        name,
        actual,
        constraint,
    } = err
    else {
        panic!("expected OutOfRange, got {err:?}");
    };
    assert_eq!(name, "edit span", "range name");
    assert_eq!(actual, expected_actual, "range actual");
    assert_eq!(constraint, expected_constraint, "range constraint");
}

#[test]
fn file_edit_plan_rejects_overlapping_and_mid_utf8_edits() {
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
    )
    .expect_err("overlapping byte edits must fail");
    let KibanError::Operation { context, detail } = overlap else {
        panic!("expected Operation error for overlap, got {overlap:?}");
    };
    assert_eq!(context, "src/lib.rs", "overlap context");
    assert_eq!(
        detail, "overlapping byte edit at 8..12 (previous ended at 10)",
        "overlap detail"
    );

    let utf8_err = FileEditPlan::new(
        PathBuf::from("src/lib.rs"),
        "café",
        vec![ByteEdit {
            start: 3,
            end: 4,
            replacement: "e".to_owned(),
        }],
    )
    .expect_err("mid-UTF8 edit must fail");
    let KibanError::Operation { context, detail } = utf8_err else {
        panic!("expected Operation error for UTF-8 split, got {utf8_err:?}");
    };
    assert_eq!(context, "src/lib.rs", "utf8 context");
    assert_eq!(
        detail, "edit span 3..4 splits a UTF-8 character",
        "utf8 detail"
    );
}

#[test]
fn file_edit_plan_renders_unified_diff_and_checks_hash() {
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

    let mismatch = fep
        .apply_to_str("fn demo() { let a = 99; }")
        .expect_err("hash mismatch must fail");
    let KibanError::Operation { context, detail } = mismatch else {
        panic!("expected Operation error on hash mismatch, got {mismatch:?}");
    };
    assert_eq!(context, "demo.rs", "mismatch context");
    assert_eq!(
        detail, "content hash mismatch: file changed before edit plan applied",
        "mismatch detail"
    );

    let noop = FileEditPlan::new(
        PathBuf::from("same.rs"),
        "unchanged",
        vec![ByteEdit {
            start: 0,
            end: 9,
            replacement: "unchanged".to_owned(),
        }],
    )
    .expect("build no-op file edit plan");
    assert!(
        noop.unified_diff.is_empty(),
        "identical replacement produces empty diff"
    );

    let plan = EditPlan {
        id: "demo".to_owned(),
        summary: "update value".to_owned(),
        confidence: 0.95,
        files: vec![noop, fep],
        evidence: None,
    };
    assert!(
        plan.combined_diff().starts_with("--- a/demo.rs"),
        "combined_diff concatenates non-empty file diffs"
    );
}

#[test]
fn edit_plan_apply_atomic_handles_confidence_escape_and_write() {
    let base = TestDir::new("edit-plan");
    let repo = base.mkdir("repo");
    let target = base.write("repo/a.rs", "let x = 1;\n");
    let _ = base.write("outside/secret.rs", "let s = 0;\n");

    let low_conf = EditPlan {
        id: "low".to_owned(),
        summary: "low confidence".to_owned(),
        confidence: 0.5,
        files: Vec::new(),
        evidence: None,
    };
    let skipped = low_conf
        .apply_atomic(&repo, 0.85)
        .expect("low confidence skips cleanly");
    assert!(
        skipped.skipped_low_confidence,
        "below-floor plan sets skipped_low_confidence"
    );

    let escape_plan = EditPlan {
        id: "escape".to_owned(),
        summary: "escape attempt".to_owned(),
        confidence: 1.0,
        files: vec![
            FileEditPlan::new(
                PathBuf::from("../outside/secret.rs"),
                "let s = 0;\n",
                vec![ByteEdit {
                    start: 8,
                    end: 9,
                    replacement: "1".to_owned(),
                }],
            )
            .expect("build escape file plan"),
        ],
        evidence: None,
    };
    let esc_err = escape_plan
        .apply_atomic(&repo, 0.85)
        .expect_err("path escape must fail");
    let KibanError::Operation { context, detail } = esc_err else {
        panic!("expected Operation error for escape, got {esc_err:?}");
    };
    assert_eq!(context, "../outside/secret.rs", "escape context");
    assert_eq!(
        detail, "edit target escapes repository root",
        "escape detail"
    );

    let valid_plan = EditPlan {
        id: "ok".to_owned(),
        summary: "bump value".to_owned(),
        confidence: 1.0,
        files: vec![
            FileEditPlan::new(
                PathBuf::from("a.rs"),
                "let x = 1;\n",
                vec![ByteEdit {
                    start: 8,
                    end: 9,
                    replacement: "2".to_owned(),
                }],
            )
            .expect("build valid file plan"),
        ],
        evidence: None,
    };
    let outcome = valid_plan
        .apply_atomic(&repo, 0.85)
        .expect("apply atomic plan");
    assert_eq!(outcome.files_modified, 1, "one file modified");
    assert_eq!(outcome.edits_applied, 1, "one edit applied");
    assert!(!outcome.skipped_low_confidence, "not skipped");
    assert_eq!(
        fs::read_to_string(&target).expect("read updated file"),
        "let x = 2;\n",
        "file updated atomically"
    );
}

#[test]
fn edit_plan_apply_atomic_creates_new_files_and_refuses_overwrite() {
    let base = TestDir::new("edit-plan-new");
    let repo = base.mkdir("repo");
    let new_file_plan = EditPlan {
        id: "create".to_owned(),
        summary: "create sibling file".to_owned(),
        confidence: 0.95,
        files: vec![FileEditPlan::new_file(
            PathBuf::from("sub/helper.rs"),
            "pub fn helper() -> i32 { 1 }\n".to_owned(),
        )],
        evidence: Some("tree-sitter".to_owned()),
    };
    assert!(
        new_file_plan.combined_diff().starts_with("--- /dev/null"),
        "new file diff header"
    );
    let create_out = new_file_plan
        .apply_atomic(&repo, 0.85)
        .expect("create new file atomically");
    assert_eq!(create_out.files_modified, 1, "one new file created");
    assert_eq!(
        fs::read_to_string(repo.join("sub/helper.rs")).expect("read created file"),
        "pub fn helper() -> i32 { 1 }\n",
        "created file content matches"
    );
    assert!(
        new_file_plan.apply_atomic(&repo, 0.85).is_err(),
        "re-creating existing file must fail"
    );
}
