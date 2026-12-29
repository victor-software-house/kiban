use super::{
    BaselineMatchTier, BaselineRow, ShapeTraits, StructuralBaseline, TiebreakConfig,
    weighted_dice_lcs,
};
use crate::{
    diagnostic::{Diagnostic, Span},
    plan::Severity,
};

fn diag(path: &str, line: usize, col: usize) -> Diagnostic {
    Diagnostic {
        rule_id: "duplicates".to_owned(),
        path: path.to_owned(),
        span: Span {
            line,
            column: col,
            end_line: line,
            end_column: col + 10,
            byte_start: 0,
            byte_end: 0,
        },
        severity: Severity::Error,
        message: "clone".to_owned(),
        note: None,
        fix: None,
        related: Vec::new(),
        rich_message: None,
        rich_note: None,
    }
}

#[test]
fn matches_exact_shift_structural_and_extract_tiers() {
    let shape = ShapeTraits::depth2_hash(
        ShapeTraits::from_bits(ShapeTraits::FUNC_DECL | ShapeTraits::CODE_BLOCK),
        &[ShapeTraits::from_bits(ShapeTraits::CASE_BRANCH)],
    );

    let src_old = "fn alpha() { let total = price + tax; }";
    let base_row = BaselineRow::from_diagnostic(
        &diag("src/a.rs", 1, 1),
        src_old,
        Some("alpha".to_owned()),
        shape,
    );
    let baseline = StructuralBaseline::from_rows(vec![base_row]);

    // Line shift down by 15 lines matches Tier 2 (ShiftTolerant).
    let mut src_shifted = String::new();
    for _ in 0..15 {
        src_shifted.push(' ');
        src_shifted.push('\n');
    }
    src_shifted.push_str("fn alpha() { let total = price + tax; }");
    let shifted_row = BaselineRow::from_diagnostic(
        &diag("src/a.rs", 16, 1),
        &src_shifted,
        Some("alpha".to_owned()),
        shape,
    );
    let res_shift = baseline.match_rows(&[shifted_row], TiebreakConfig::default());
    assert_eq!(
        res_shift,
        vec![Some((0, BaselineMatchTier::ShiftTolerant))],
        "shifted finding must match at Tier 2"
    );

    // Moved to another file with renamed snippet matches Tier 3 Extract.
    let src_moved = "fn alpha() { let sum = cost + fee; }";
    let moved_row = BaselineRow::from_diagnostic(
        &diag("src/b.rs", 4, 1),
        src_moved,
        Some("alpha".to_owned()),
        shape,
    );
    let res_moved = baseline.match_rows(&[moved_row], TiebreakConfig::default());
    assert_eq!(
        res_moved,
        vec![Some((0, BaselineMatchTier::Extract))],
        "moved finding with same scope and AST shape must match Extract tier"
    );
}

#[test]
fn five_signal_dice_lcs_tiebreak_picks_closer_context_row() {
    let shape = ShapeTraits::depth2_hash(ShapeTraits::default(), &[]);
    let mut src_a = String::from("fn init_billing() { let rate = 1; }");
    src_a.push('\n');
    src_a.push_str("let x = compute(a);");
    src_a.push('\n');
    src_a.push_str("let billing_done = true;");

    let mut src_b = String::from("fn init_auth() { let salt = 2; }");
    src_b.push('\n');
    src_b.push_str("let x = compute(a);");
    src_b.push('\n');
    src_b.push_str("let auth_done = true;");

    let row_a = BaselineRow::from_diagnostic(&diag("src/m.rs", 2, 1), &src_a, None, shape);
    let row_b = BaselineRow::from_diagnostic(&diag("src/m.rs", 2, 1), &src_b, None, shape);
    let baseline = StructuralBaseline::from_rows(vec![row_a.clone(), row_b.clone()]);

    let mut live_src = String::from("fn init_auth() { let salt = 2; }");
    live_src.push('\n');
    live_src.push_str("let _ = 0;");
    live_src.push('\n');
    live_src.push_str("let x = compute(a);");
    live_src.push('\n');
    live_src.push_str("let auth_done = true;");
    let live = BaselineRow::from_diagnostic(&diag("src/m.rs", 3, 1), &live_src, None, shape);

    let cfg = TiebreakConfig::default();
    assert!(
        weighted_dice_lcs(&live, &row_b, cfg) > weighted_dice_lcs(&live, &row_a, cfg),
        "auth context must score higher than billing context"
    );
    let matched = baseline.match_rows(&[live], cfg);
    assert_eq!(
        matched,
        vec![Some((1, BaselineMatchTier::ShiftTolerant))],
        "Dice-LCS tiebreak must pick row_b (index 1)"
    );
}
