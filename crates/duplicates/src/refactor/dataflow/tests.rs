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
