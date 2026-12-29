use indoc::indoc;
use kiban_syntax::lang::Language;
use rstest::rstest;

use super::{
    OutputPresence, RecoveryMode, RustReturnShape, VarBindingPlan, VarFlowBits,
    classify_var_dataflow, prune_overridden_outputs, synthesize_exits,
};

#[rstest]
#[case::local_only(
    VarFlowBits::DECLARED | VarFlowBits::WRITTEN_INSIDE | VarFlowBits::READ_INSIDE,
    RecoveryMode::Strict,
    VarBindingPlan::LocalOnly
)]
#[case::read_only_input(
    VarFlowBits::DATA_FLOW_IN | VarFlowBits::READ_INSIDE,
    RecoveryMode::Strict,
    VarBindingPlan::PassShared
)]
#[case::mutated_live_out(
    VarFlowBits::DATA_FLOW_IN
        | VarFlowBits::DATA_FLOW_OUT
        | VarFlowBits::READ_INSIDE
        | VarFlowBits::WRITTEN_INSIDE
        | VarFlowBits::READ_OUTSIDE,
    RecoveryMode::Strict,
    VarBindingPlan::PassByMutRef
)]
#[case::declared_and_live_out(
    VarFlowBits::DECLARED
        | VarFlowBits::ALWAYS_ASSIGNED
        | VarFlowBits::WRITTEN_INSIDE
        | VarFlowBits::DATA_FLOW_OUT
        | VarFlowBits::READ_OUTSIDE,
    RecoveryMode::Strict,
    VarBindingPlan::ReturnOutput
)]
#[case::contradictory_strict_rejects(
    VarFlowBits::DECLARED | VarFlowBits::DATA_FLOW_IN,
    RecoveryMode::Strict,
    VarBindingPlan::Reject
)]
#[case::contradictory_best_effort_recovers(
    VarFlowBits::DECLARED | VarFlowBits::DATA_FLOW_IN,
    RecoveryMode::BestEffort,
    VarBindingPlan::LocalOnly
)]
fn dataflow_table_classifies_variable_roles(
    #[case] mask: u8,
    #[case] mode: RecoveryMode,
    #[case] expected: VarBindingPlan,
) {
    assert_eq!(
        classify_var_dataflow(VarFlowBits(mask), mode),
        expected,
        "mask={mask:#010b} mode={mode:?}"
    );
}

#[test]
fn dead_write_pruning_drops_unconditionally_overwritten_outputs() {
    let outputs = vec!["tmp".to_owned(), "kept".to_owned(), "inc".to_owned()];
    let post = indoc! {r"
        tmp = 42;
        inc = inc + 1;
        use_value(kept, tmp, inc);
    "};
    let pruned = prune_overridden_outputs(&outputs, post);
    assert_eq!(
        pruned,
        vec!["kept".to_owned(), "inc".to_owned()],
        "unconditionally overwritten tmp dropped while read-before-write kept"
    );
}

#[rstest]
#[case::try_operator_no_value(
    Language::Rust,
    indoc! {"
        check_token(raw)?;
        validate_len(raw)?;
    "},
    OutputPresence::None,
    Some(RustReturnShape::TryOperator)
)]
#[case::result_with_value(
    Language::Rust,
    "let out = parse(raw)?;\n",
    OutputPresence::Produced,
    Some(RustReturnShape::Result)
)]
#[case::bool_early_exit(
    Language::Rust,
    "if raw.is_empty() { return; }\n",
    OutputPresence::None,
    Some(RustReturnShape::Bool)
)]
#[case::option_control_flow(
    Language::Rust,
    indoc! {"
        if a { break; }
        if b { continue; }
    "},
    OutputPresence::None,
    Some(RustReturnShape::OptionControlFlow)
)]
#[case::plain_value(
    Language::Rust,
    "let sum = a + b;\n",
    OutputPresence::Produced,
    Some(RustReturnShape::Plain)
)]
#[case::option_output_early_exit(
    Language::Rust,
    indoc! {"
        if raw.is_empty() { return 0; }
        let sum = a + b;
    "},
    OutputPresence::Produced,
    Some(RustReturnShape::OptionOutput)
)]
#[case::non_rust_returns_none(
    Language::TypeScript,
    "if (!raw) { return; }\n",
    OutputPresence::None,
    None
)]
fn exit_synthesis_selects_six_way_rust_return_shape(
    #[case] lang: Language,
    #[case] body: &str,
    #[case] output_presence: OutputPresence,
    #[case] expected: Option<RustReturnShape>,
) {
    let plan = synthesize_exits(lang, body, output_presence);
    assert_eq!(plan.rust_return, expected, "exit plan: {plan:?}");
}

#[rstest]
#[case::loop_local_continue(
    Language::Rust,
    indoc! {"
        let mut subtotal = 0;
        for &(price, qty) in items {
            if qty <= 0 {
                continue;
            }
            subtotal += price * qty;
        }
    "},
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::loop_local_labeled_break(
    Language::Rust,
    indoc! {"
        'inner: for &val in items {
            if val == 0 {
                break 'inner;
            }
        }
    "},
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::outer_labeled_break_preserved(
    Language::Rust,
    indoc! {"
        for &val in items {
            if val == 0 {
                break 'outer;
            }
        }
    "},
    OutputPresence::None,
    "bool",
    Some(RustReturnShape::Bool),
    vec!["break".to_owned()]
)]
#[case::nested_closure_return_and_try_ignored(
    Language::Rust,
    indoc! {"
        let mapped: Vec<Result<i64, i64>> = items
            .iter()
            .map(|&val| {
                if val <= 0 {
                    return Ok(0);
                }
                let parsed = parse(val)?;
                Ok(parsed)
            })
            .collect();
    "},
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::rust_macro_try_op_detected(
    Language::Rust,
    "let v = vec![parse(x)?];\n",
    OutputPresence::None,
    "value",
    Some(RustReturnShape::TryOperator),
    Vec::new()
)]
#[case::rust_macro_nested_try_op_detected(
    Language::Rust,
    "let v = vec![wrap(parse(x)?)];\n",
    OutputPresence::None,
    "value",
    Some(RustReturnShape::TryOperator),
    Vec::new()
)]
#[case::rust_macro_return_val_detected(
    Language::Rust,
    "let v = vec![return 1];\n",
    OutputPresence::Produced,
    "value",
    Some(RustReturnShape::OptionOutput),
    vec!["return_value".to_owned()]
)]
#[case::rust_macro_bare_return_detected(
    Language::Rust,
    "tokio::select! { _ = rx => return, }\n",
    OutputPresence::Produced,
    "bool",
    Some(RustReturnShape::Bool),
    vec!["return".to_owned()]
)]
#[case::rust_macro_break_detected(
    Language::Rust,
    "tokio::select! { _ = rx => break, }\n",
    OutputPresence::None,
    "bool",
    Some(RustReturnShape::Bool),
    vec!["break".to_owned()]
)]
#[case::rust_macro_continue_detected(
    Language::Rust,
    "tokio::select! { _ = rx => continue, }\n",
    OutputPresence::None,
    "bool",
    Some(RustReturnShape::Bool),
    vec!["continue".to_owned()]
)]
#[case::rust_macro_loop_local_break_ignored(
    Language::Rust,
    indoc! {"
        for x in xs {
            tokio::select! { _ = rx => break, }
        }
    "},
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::rust_macro_outer_labeled_break_preserved(
    Language::Rust,
    indoc! {"
        for x in xs {
            tokio::select! { _ = rx => break 'outer, }
        }
    "},
    OutputPresence::None,
    "bool",
    Some(RustReturnShape::Bool),
    vec!["break".to_owned()]
)]
#[case::rust_macro_inner_labeled_break_ignored(
    Language::Rust,
    indoc! {"
        'inner: for x in xs {
            tokio::select! { _ = rx => break 'inner, }
        }
    "},
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::rust_macro_string_question_not_try_op(
    Language::Rust,
    r#"println!("ready? done");"#,
    OutputPresence::None,
    "void",
    Some(RustReturnShape::Plain),
    Vec::new()
)]
#[case::ts_switch_local_break_ignored(
    Language::TypeScript,
    indoc! {"
        switch (kind) {
          case 1:
            total += 10;
            break;
          default:
            total += 1;
            break;
        }
    "},
    OutputPresence::None,
    "void",
    None,
    Vec::new()
)]
#[case::ts_switch_escaping_continue_preserved(
    Language::TypeScript,
    indoc! {"
        switch (kind) {
          case 1:
            continue;
          default:
            break;
        }
    "},
    OutputPresence::None,
    "bool",
    None,
    vec!["continue".to_owned()]
)]
#[case::go_switch_local_break_ignored(
    Language::Go,
    indoc! {"
        switch kind {
        case 1:
            total += 10
            break
        default:
            total += 1
        }
    "},
    OutputPresence::None,
    "void",
    None,
    Vec::new()
)]
fn exit_synthesis_ignores_loop_local_jumps_and_nested_fn_exits(
    #[case] lang: Language,
    #[case] body: &str,
    #[case] output_presence: OutputPresence,
    #[case] expected_discriminator: &str,
    #[case] expected_rust_return: Option<RustReturnShape>,
    #[case] expected_jumps: Vec<String>,
) {
    let plan = synthesize_exits(lang, body, output_presence);
    assert_eq!(plan.jump_targets, expected_jumps, "jump targets: {plan:?}");
    assert_eq!(
        plan.discriminator, expected_discriminator,
        "discriminator: {plan:?}"
    );
    assert_eq!(
        plan.rust_return, expected_rust_return,
        "rust_return: {plan:?}"
    );
}

#[test]
fn dataflow_classifies_all_256_masks_without_panicking() {
    for raw in 0u8..=u8::MAX {
        let strict = classify_var_dataflow(VarFlowBits(raw), RecoveryMode::Strict);
        let best = classify_var_dataflow(VarFlowBits(raw), RecoveryMode::BestEffort);
        if strict != VarBindingPlan::Reject {
            assert_eq!(strict, best);
        }
    }
}
